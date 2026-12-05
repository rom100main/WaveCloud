//! Bounded HLS and progressive audio streaming.
//!
//! HLS streams use a segment-indexed 16 MB cache, 2 MB read-ahead queue,
//! transient segment retries, and instant `#EXTINF` repositioning. Progressive
//! downloads write to an unlinked temp file with HTTP `Range` seek support.
use std::collections::{HashMap, VecDeque};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use bytes::Bytes;
use futures::StreamExt as _;
use http::header::{HeaderValue, RANGE};
use url::Url;

use super::PlayerError;
use super::m3u8::{ByteRange, MediaPlaylist, PlaylistDoc, parse_m3u8, select_best_variant};
use super::output::BoxedAudioSource;
use crate::soundcloud::{
    ApiError, AudioStream, ByteStream, HttpRequest, HttpResponse, HttpTransport, StreamProtocol,
    validate_media_url,
};

const DEFAULT_PREBUFFER_BYTES: usize = 64 * 1024;
const DEFAULT_HLS_CACHE_CAP_BYTES: usize = 16 * 1024 * 1024;
const DEFAULT_HLS_READAHEAD_BYTES: usize = 2 * 1024 * 1024;
const PLAYLIST_FETCH_TIMEOUT: Duration = Duration::from_secs(30);
const SEGMENT_FETCH_TIMEOUT: Duration = Duration::from_secs(30);
const RANGE_SEEK_THRESHOLD_BYTES: u64 = 256 * 1024;
const RANGE_WINDOW_BYTES: u64 = 256 * 1024;

/// Tunable bounds and retry delays for audio streaming.
#[derive(Clone, Copy, Debug)]
pub struct StreamConfig {
    pub prebuffer_bytes: usize,
    pub hls_cache_cap_bytes: usize,
    pub hls_readahead_bytes: usize,
    pub segment_retry_delays: [Duration; 3],
}

impl Default for StreamConfig {
    fn default() -> Self {
        Self {
            prebuffer_bytes: DEFAULT_PREBUFFER_BYTES,
            hls_cache_cap_bytes: DEFAULT_HLS_CACHE_CAP_BYTES,
            hls_readahead_bytes: DEFAULT_HLS_READAHEAD_BYTES,
            segment_retry_delays: [
                Duration::from_millis(250),
                Duration::from_millis(750),
                Duration::from_secs(2),
            ],
        }
    }
}

impl StreamConfig {
    /// Configuration with zero retry sleep delays for fast deterministic tests.
    #[must_use]
    pub const fn fast_for_tests() -> Self {
        Self {
            prebuffer_bytes: DEFAULT_PREBUFFER_BYTES,
            hls_cache_cap_bytes: DEFAULT_HLS_CACHE_CAP_BYTES,
            hls_readahead_bytes: DEFAULT_HLS_READAHEAD_BYTES,
            segment_retry_delays: [Duration::ZERO, Duration::ZERO, Duration::ZERO],
        }
    }
}

/// Lifecycle state of an active audio download.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamState {
    Active,
    Eof,
    Failed(PlayerError),
    Cancelled,
}

/// Bounded FIFO/LRU cache for downloaded HLS segments.
#[derive(Debug)]
pub struct SegmentCache {
    entries: HashMap<usize, Bytes>,
    order: VecDeque<usize>,
    total_bytes: usize,
    cap_bytes: usize,
}

impl SegmentCache {
    #[must_use]
    pub fn new(cap_bytes: usize) -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            total_bytes: 0,
            cap_bytes,
        }
    }

    pub fn get(&mut self, index: usize) -> Option<Bytes> {
        let bytes = self.entries.get(&index)?.clone();
        if let Some(pos) = self.order.iter().position(|&item| item == index) {
            let _ = self.order.remove(pos);
            self.order.push_back(index);
        }
        Some(bytes)
    }

    pub fn insert(&mut self, index: usize, bytes: Bytes) {
        if bytes.len() > self.cap_bytes {
            return;
        }
        if let Some(existing) = self.entries.remove(&index) {
            self.total_bytes = self.total_bytes.saturating_sub(existing.len());
            if let Some(pos) = self.order.iter().position(|&item| item == index) {
                let _ = self.order.remove(pos);
            }
        }
        while self.total_bytes.saturating_add(bytes.len()) > self.cap_bytes {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(removed) = self.entries.remove(&oldest) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.len());
            }
        }
        self.total_bytes = self.total_bytes.saturating_add(bytes.len());
        self.entries.insert(index, bytes);
        self.order.push_back(index);
    }

    #[must_use]
    pub const fn cached_bytes(&self) -> usize {
        self.total_bytes
    }
}

struct ChunkQueueState {
    chunks: VecDeque<Bytes>,
    front_offset: usize,
    buffered_bytes: usize,
    status: StreamState,
}

struct ChunkQueue {
    state: Mutex<ChunkQueueState>,
    changed: Condvar,
    cap_bytes: usize,
}

impl ChunkQueue {
    fn new(cap_bytes: usize) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(ChunkQueueState {
                chunks: VecDeque::new(),
                front_offset: 0,
                buffered_bytes: 0,
                status: StreamState::Active,
            }),
            changed: Condvar::new(),
            cap_bytes: cap_bytes.max(64 * 1024),
        })
    }

    fn push_blocking(&self, chunk: Bytes) -> bool {
        if chunk.is_empty() {
            return true;
        }
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        while state.status == StreamState::Active && state.buffered_bytes >= self.cap_bytes {
            let Ok(next) = self.changed.wait(state) else {
                return false;
            };
            state = next;
        }
        if state.status != StreamState::Active {
            return false;
        }
        state.buffered_bytes = state.buffered_bytes.saturating_add(chunk.len());
        state.chunks.push_back(chunk);
        self.changed.notify_all();
        true
    }

    fn push_immediate(&self, chunk: Bytes) -> bool {
        if chunk.is_empty() {
            return true;
        }
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if state.status != StreamState::Active {
            return false;
        }
        state.buffered_bytes = state.buffered_bytes.saturating_add(chunk.len());
        state.chunks.push_back(chunk);
        self.changed.notify_all();
        true
    }

    fn set_status(&self, status: StreamState) {
        if let Ok(mut state) = self.state.lock() {
            if state.status == StreamState::Cancelled {
                return;
            }
            state.status = status;
            self.changed.notify_all();
        }
    }

    fn status(&self) -> StreamState {
        self.state.lock().map_or(
            StreamState::Failed(PlayerError::StreamInterrupted),
            |state| state.status.clone(),
        )
    }

    fn read_into(&self, output: &mut [u8]) -> io::Result<usize> {
        if output.is_empty() {
            return Ok(0);
        }
        let mut state = self
            .state
            .lock()
            .map_err(|_| io::Error::other("audio chunk queue poisoned"))?;
        loop {
            if state.status == StreamState::Cancelled {
                return Ok(0);
            }
            if let Some(front) = state.chunks.front() {
                let front_len = front.len();
                let remaining = front.get(state.front_offset..).unwrap_or(&[]);
                let to_copy = remaining.len().min(output.len());
                if let (Some(dst), Some(src)) =
                    (output.get_mut(..to_copy), remaining.get(..to_copy))
                {
                    dst.copy_from_slice(src);
                }
                state.front_offset = state.front_offset.saturating_add(to_copy);
                state.buffered_bytes = state.buffered_bytes.saturating_sub(to_copy);
                if state.front_offset >= front_len {
                    let _ = state.chunks.pop_front();
                    state.front_offset = 0;
                }
                self.changed.notify_all();
                return Ok(to_copy);
            }
            match &state.status {
                StreamState::Failed(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "audio stream failed",
                    ));
                }
                StreamState::Eof | StreamState::Cancelled => return Ok(0),
                StreamState::Active => {
                    state = self
                        .changed
                        .wait(state)
                        .map_err(|_| io::Error::other("audio chunk queue poisoned"))?;
                }
            }
        }
    }
}

struct HlsChunkReader {
    queue: Arc<ChunkQueue>,
    pos: u64,
}

impl Read for HlsChunkReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let count = self.queue.read_into(buf)?;
        self.pos = self.pos.saturating_add(u64::try_from(count).unwrap_or(0));
        Ok(count)
    }
}

impl Seek for HlsChunkReader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        match pos {
            SeekFrom::Current(0) => Ok(self.pos),
            SeekFrom::Start(offset) if offset == self.pos => Ok(self.pos),
            _ => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "HLS segment stream seeks via playlist timestamps",
            )),
        }
    }
}

/// Handle to a bounded, segment-indexed HLS audio stream.
pub struct HlsStreamHandle {
    playlist: Arc<MediaPlaylist>,
    init_bytes: Option<Bytes>,
    cache: Arc<Mutex<SegmentCache>>,
    transport: Arc<dyn HttpTransport>,
    mime_type: String,
    config: StreamConfig,
    active_queue: Mutex<Arc<ChunkQueue>>,
}

impl HlsStreamHandle {
    #[must_use]
    pub fn playlist(&self) -> &MediaPlaylist {
        &self.playlist
    }

    #[must_use]
    pub fn cached_bytes(&self) -> usize {
        self.cache.lock().map_or(0, |cache| cache.cached_bytes())
    }

    fn current_queue(&self) -> Option<Arc<ChunkQueue>> {
        self.active_queue
            .lock()
            .ok()
            .map(|guard| Arc::clone(&guard))
    }

    #[must_use]
    pub fn status(&self) -> StreamState {
        self.current_queue()
            .map_or(StreamState::Cancelled, |queue| queue.status())
    }

    pub fn cancel(&self) {
        if let Some(queue) = self.current_queue() {
            queue.set_status(StreamState::Cancelled);
        }
    }

    fn load_segment_blocking(
        transport: &Arc<dyn HttpTransport>,
        cache: &Arc<Mutex<SegmentCache>>,
        segment: &super::m3u8::MediaSegment,
        index: usize,
        retry_delays: [Duration; 3],
    ) -> Result<Bytes, PlayerError> {
        if let Some(hit) = cache.lock().ok().and_then(|mut c| c.get(index)) {
            return Ok(hit);
        }
        let data = futures::executor::block_on(fetch_segment_with_retries(
            transport,
            &segment.url,
            segment.byte_range,
            retry_delays,
        ))?;
        if let Ok(mut c) = cache.lock() {
            c.insert(index, data.clone());
        }
        Ok(data)
    }

    fn spawn_segment_worker(
        &self,
        queue: Arc<ChunkQueue>,
        start_index: usize,
    ) -> Result<(), PlayerError> {
        let playlist = Arc::clone(&self.playlist);
        let cache = Arc::clone(&self.cache);
        let transport = Arc::clone(&self.transport);
        let retry_delays = self.config.segment_retry_delays;

        std::thread::Builder::new()
            .name("soundcumulus-hls".into())
            .spawn(move || {
                for index in start_index..playlist.segments.len() {
                    if queue.status() != StreamState::Active {
                        return;
                    }
                    let Some(segment) = playlist.segments.get(index) else {
                        break;
                    };
                    match Self::load_segment_blocking(
                        &transport,
                        &cache,
                        segment,
                        index,
                        retry_delays,
                    ) {
                        Ok(bytes) => {
                            if !queue.push_blocking(bytes) {
                                return;
                            }
                        }
                        Err(err) => {
                            queue.set_status(StreamState::Failed(err));
                            return;
                        }
                    }
                }
                queue.set_status(StreamState::Eof);
            })
            .map(|_| ())
            .map_err(|_| PlayerError::WorkerSpawnFailed)
    }

    fn open_from_segment(
        &self,
        start_segment: usize,
        initial_bytes: Option<Bytes>,
    ) -> Result<(Arc<ChunkQueue>, BoxedAudioSource), PlayerError> {
        let queue = ChunkQueue::new(self.config.hls_readahead_bytes);
        if let Some(init) = &self.init_bytes {
            let _ = queue.push_immediate(init.clone());
        }
        let mut next_index = start_segment;
        let mut prebuffered = 0_usize;

        if let Some(first_bytes) = initial_bytes {
            prebuffered = prebuffered.saturating_add(first_bytes.len());
            let _ = queue.push_immediate(first_bytes);
            next_index = next_index.saturating_add(1);
        }

        while prebuffered < self.config.prebuffer_bytes && next_index < self.playlist.segments.len()
        {
            let Some(segment) = self.playlist.segments.get(next_index) else {
                break;
            };
            let bytes = Self::load_segment_blocking(
                &self.transport,
                &self.cache,
                segment,
                next_index,
                self.config.segment_retry_delays,
            )?;
            prebuffered = prebuffered.saturating_add(bytes.len());
            let _ = queue.push_immediate(bytes);
            next_index = next_index.saturating_add(1);
        }

        if next_index >= self.playlist.segments.len() {
            queue.set_status(StreamState::Eof);
        } else {
            self.spawn_segment_worker(Arc::clone(&queue), next_index)?;
        }

        // Omit byte_len so Symphonia fMP4 keeps is_seekable = false.
        let decoder = build_decoder(
            HlsChunkReader {
                queue: Arc::clone(&queue),
                pos: 0,
            },
            None,
            &self.mime_type,
        )
        .inspect_err(|_| queue.set_status(StreamState::Cancelled))?;
        Ok((queue, Box::new(decoder)))
    }

    /// Repositions the HLS stream to the segment covering `target`, cancelling
    /// the prior download worker and returning `(segment_start, decoder)`.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if fetching or decoding the target segment fails.
    pub fn reposition(
        &self,
        target: Duration,
    ) -> Result<Option<(Duration, BoxedAudioSource)>, PlayerError> {
        let Some((seg_ix, seg_start)) = self.playlist.segment_at(target) else {
            return Ok(None);
        };
        if let Some(previous) = self.current_queue() {
            previous.set_status(StreamState::Cancelled);
        }
        let (queue, decoder) = self.open_from_segment(seg_ix, None)?;
        if let Ok(mut guard) = self.active_queue.lock() {
            *guard = queue;
        }
        Ok(Some((seg_start, decoder)))
    }
}

enum ProgressiveStorage {
    TempFile(std::fs::File),
    Chunks(Vec<Bytes>),
}

impl ProgressiveStorage {
    fn new() -> Self {
        tempfile::tempfile().map_or_else(|_| Self::Chunks(Vec::new()), Self::TempFile)
    }

    fn append(&mut self, bytes: &[u8]) -> io::Result<()> {
        match self {
            Self::TempFile(file) => {
                file.seek(SeekFrom::End(0))?;
                file.write_all(bytes)
            }
            Self::Chunks(chunks) => {
                chunks.push(Bytes::copy_from_slice(bytes));
                Ok(())
            }
        }
    }

    fn read_at(&mut self, offset: u64, output: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::TempFile(file) => {
                file.seek(SeekFrom::Start(offset))?;
                file.read(output)
            }
            Self::Chunks(chunks) => {
                let mut cursor = 0_u64;
                for chunk in chunks {
                    let chunk_len = u64::try_from(chunk.len()).unwrap_or(0);
                    let chunk_end = cursor.saturating_add(chunk_len);
                    if offset < chunk_end {
                        let local = usize::try_from(offset.saturating_sub(cursor)).unwrap_or(0);
                        let slice = chunk.get(local..).unwrap_or(&[]);
                        let count = slice.len().min(output.len());
                        if let (Some(dst), Some(src)) =
                            (output.get_mut(..count), slice.get(..count))
                        {
                            dst.copy_from_slice(src);
                        }
                        return Ok(count);
                    }
                    cursor = chunk_end;
                }
                Ok(0)
            }
        }
    }
}

struct ProgressiveState {
    storage: ProgressiveStorage,
    downloaded_len: u64,
    total_len: Option<u64>,
    status: StreamState,
}

struct ProgressiveShared {
    state: Mutex<ProgressiveState>,
    changed: Condvar,
    url: Url,
    transport: Arc<dyn HttpTransport>,
    accept_ranges: bool,
}

impl ProgressiveShared {
    fn new(
        url: Url,
        transport: Arc<dyn HttpTransport>,
        total_len: Option<u64>,
        accept_ranges: bool,
    ) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(ProgressiveState {
                storage: ProgressiveStorage::new(),
                downloaded_len: 0,
                total_len,
                status: StreamState::Active,
            }),
            changed: Condvar::new(),
            url,
            transport,
            accept_ranges,
        })
    }

    fn push(&self, chunk: &[u8]) -> bool {
        if chunk.is_empty() {
            return true;
        }
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if state.status != StreamState::Active {
            return false;
        }
        if state.storage.append(chunk).is_err() {
            state.status = StreamState::Failed(PlayerError::StreamInterrupted);
            self.changed.notify_all();
            return false;
        }
        state.downloaded_len = state
            .downloaded_len
            .saturating_add(u64::try_from(chunk.len()).unwrap_or(0));
        self.changed.notify_all();
        true
    }

    fn set_status(&self, status: StreamState) {
        if let Ok(mut state) = self.state.lock() {
            if state.status == StreamState::Cancelled {
                return;
            }
            if status == StreamState::Eof {
                state.total_len = Some(state.downloaded_len);
            }
            state.status = status;
            self.changed.notify_all();
        }
    }

    fn status(&self) -> StreamState {
        self.state.lock().map_or(
            StreamState::Failed(PlayerError::StreamInterrupted),
            |state| state.status.clone(),
        )
    }

    fn known_len(&self) -> Option<u64> {
        let state = self.state.lock().ok()?;
        state
            .total_len
            .or_else(|| (state.status == StreamState::Eof).then_some(state.downloaded_len))
    }
}

struct ProgressiveReader {
    shared: Arc<ProgressiveShared>,
    pos: u64,
    range_window: Option<(u64, Bytes)>,
}

impl ProgressiveReader {
    fn try_read_from_range_window(&mut self, output: &mut [u8]) -> Option<usize> {
        let (start, bytes) = self.range_window.as_ref()?;
        let end = start.saturating_add(u64::try_from(bytes.len()).unwrap_or(0));
        if self.pos < *start || self.pos >= end {
            return None;
        }
        let offset = usize::try_from(self.pos.saturating_sub(*start)).ok()?;
        let available = bytes.get(offset..)?;
        if available.is_empty() {
            return None;
        }
        let count = available.len().min(output.len());
        if let (Some(dst), Some(src)) = (output.get_mut(..count), available.get(..count)) {
            dst.copy_from_slice(src);
        }
        self.pos = self.pos.saturating_add(u64::try_from(count).unwrap_or(0));
        Some(count)
    }

    fn fetch_range_window(&mut self, total_len: u64) -> Option<Bytes> {
        if self.pos >= total_len {
            return None;
        }
        let end_inclusive = self
            .pos
            .saturating_add(RANGE_WINDOW_BYTES)
            .saturating_sub(1)
            .min(total_len.saturating_sub(1));
        let range = ByteRange {
            start: self.pos,
            end_inclusive,
        };
        let bytes = futures::executor::block_on(fetch_url_bytes(
            &self.shared.transport,
            &self.shared.url,
            Some(range),
            Some(SEGMENT_FETCH_TIMEOUT),
        ))
        .ok()?;
        self.range_window = Some((self.pos, bytes.clone()));
        Some(bytes)
    }
}

impl Read for ProgressiveReader {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if output.is_empty() {
            return Ok(0);
        }
        if let Some(count) = self.try_read_from_range_window(output) {
            return Ok(count);
        }
        let mut state = self
            .shared
            .state
            .lock()
            .map_err(|_| io::Error::other("progressive audio buffer poisoned"))?;
        loop {
            if state.status == StreamState::Cancelled {
                return Ok(0);
            }
            if self.pos < state.downloaded_len {
                let count = state.storage.read_at(self.pos, output)?;
                if count > 0 {
                    self.pos = self.pos.saturating_add(u64::try_from(count).unwrap_or(0));
                    return Ok(count);
                }
            }
            if state.status == StreamState::Active
                && self.shared.accept_ranges
                && let Some(total_len) = state.total_len
                && self.pos
                    >= state
                        .downloaded_len
                        .saturating_add(RANGE_SEEK_THRESHOLD_BYTES)
            {
                drop(state);
                if self.fetch_range_window(total_len).is_some()
                    && let Some(count) = self.try_read_from_range_window(output)
                {
                    return Ok(count);
                }
                state = self
                    .shared
                    .state
                    .lock()
                    .map_err(|_| io::Error::other("progressive audio buffer poisoned"))?;
                continue;
            }
            match &state.status {
                StreamState::Failed(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "progressive stream failed",
                    ));
                }
                StreamState::Eof | StreamState::Cancelled => return Ok(0),
                StreamState::Active => {
                    state = self
                        .shared
                        .changed
                        .wait(state)
                        .map_err(|_| io::Error::other("progressive audio buffer poisoned"))?;
                }
            }
        }
    }
}

impl Seek for ProgressiveReader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let target = match pos {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::Current(delta) => self.pos.checked_add_signed(delta),
            SeekFrom::End(delta) => {
                let end = self.shared.known_len().ok_or_else(|| {
                    io::Error::new(io::ErrorKind::Unsupported, "unknown progressive length")
                })?;
                end.checked_add_signed(delta)
            }
        }
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid seek offset"))?;
        self.pos = target;
        Ok(target)
    }
}

/// Handle to a file-backed, range-aware progressive audio stream.
pub struct ProgressiveStreamHandle {
    shared: Arc<ProgressiveShared>,
    mime_type: String,
}

impl ProgressiveStreamHandle {
    #[must_use]
    pub fn status(&self) -> StreamState {
        self.shared.status()
    }

    pub fn cancel(&self) {
        self.shared.set_status(StreamState::Cancelled);
    }

    /// Rebuilds a fresh `rodio::Decoder` over the same backing store (used if
    /// in-place seek needs a known length after download completes).
    ///
    /// # Errors
    /// Returns [`PlayerError::UnsupportedFormat`] if decoding fails.
    pub fn rebuild_decoder(&self) -> Result<Option<BoxedAudioSource>, PlayerError> {
        let Some(len) = self.shared.known_len() else {
            return Ok(None);
        };
        let decoder = build_decoder(
            ProgressiveReader {
                shared: Arc::clone(&self.shared),
                pos: 0,
                range_window: None,
            },
            Some(len),
            &self.mime_type,
        )?;
        Ok(Some(Box::new(decoder)))
    }
}

/// Active audio stream handle stored inside [`super::Player`].
pub enum ActiveStream {
    Hls(HlsStreamHandle),
    Progressive(ProgressiveStreamHandle),
}

impl ActiveStream {
    #[must_use]
    pub fn status(&self) -> StreamState {
        match self {
            Self::Hls(hls) => hls.status(),
            Self::Progressive(prog) => prog.status(),
        }
    }

    pub fn cancel(&self) {
        match self {
            Self::Hls(hls) => hls.cancel(),
            Self::Progressive(prog) => prog.cancel(),
        }
    }
}

/// Fully prebuffered stream ready to attach to [`super::Player`].
pub struct PreparedStream {
    pub(super) source: BoxedAudioSource,
    pub(super) active: ActiveStream,
}

impl PreparedStream {
    pub fn cancel(&self) {
        self.active.cancel();
    }

    #[must_use]
    pub const fn active_stream(&self) -> &ActiveStream {
        &self.active
    }
}

fn build_decoder<R: Read + Seek + Send + Sync + 'static>(
    reader: R,
    byte_len: Option<u64>,
    mime_type: &str,
) -> Result<rodio::Decoder<R>, PlayerError> {
    let mut builder = rodio::Decoder::builder().with_data(reader);
    if let Some(len) = byte_len {
        builder = builder.with_byte_len(len);
    }
    if let Some(mime) = mime_type
        .split(';')
        .next()
        .map(str::trim)
        .filter(|m| !m.is_empty())
    {
        builder = builder.with_mime_type(mime);
    }
    builder
        .build()
        .map_err(|error| PlayerError::UnsupportedFormat(error.to_string()))
}

const fn map_http_status(status: u16, retry_after: Option<Duration>) -> ApiError {
    match status {
        401 => ApiError::Unauthorized,
        403 => ApiError::Forbidden,
        404 => ApiError::NotFound,
        429 => ApiError::RateLimited { retry_after },
        other => ApiError::HttpStatus(other),
    }
}

async fn fetch_checked(
    transport: &Arc<dyn HttpTransport>,
    url: &Url,
    range: Option<ByteRange>,
    timeout: Option<Duration>,
) -> Result<HttpResponse, PlayerError> {
    let mut request = HttpRequest::get(url.clone());
    if let Some(range) = range {
        let value = HeaderValue::from_str(&range.to_range_header())
            .map_err(|_| PlayerError::PlaylistParse("invalid Range header"))?;
        request = request.with_header(RANGE, value);
    }
    if let Some(timeout) = timeout {
        request = request.with_timeout(timeout);
    }
    let response = transport.send(request).await.map_err(ApiError::from)?;
    if !(200..300).contains(&response.status) {
        return Err(PlayerError::Api(map_http_status(
            response.status,
            response.retry_after,
        )));
    }
    Ok(response)
}

async fn fetch_url_bytes(
    transport: &Arc<dyn HttpTransport>,
    url: &Url,
    range: Option<ByteRange>,
    timeout: Option<Duration>,
) -> Result<Bytes, PlayerError> {
    let response = fetch_checked(transport, url, range, timeout).await?;
    response
        .body
        .into_bytes()
        .await
        .map_err(|err| PlayerError::Api(err.into()))
}

const fn is_transient_segment_error(error: &PlayerError) -> bool {
    matches!(
        error,
        PlayerError::StreamInterrupted
            | PlayerError::Api(
                ApiError::Network(_)
                    | ApiError::RateLimited { .. }
                    | ApiError::HttpStatus(500..=599)
            )
    )
}

async fn fetch_segment_with_retries(
    transport: &Arc<dyn HttpTransport>,
    url: &Url,
    range: Option<ByteRange>,
    retry_delays: [Duration; 3],
) -> Result<Bytes, PlayerError> {
    let mut attempt = 0_usize;
    loop {
        match fetch_url_bytes(transport, url, range, Some(SEGMENT_FETCH_TIMEOUT)).await {
            Ok(bytes) => return Ok(bytes),
            Err(error) => {
                let Some(&delay) = retry_delays.get(attempt) else {
                    return Err(if is_transient_segment_error(&error) {
                        PlayerError::StreamInterrupted
                    } else {
                        error
                    });
                };
                if !is_transient_segment_error(&error) {
                    return Err(error);
                }
                if !delay.is_zero() {
                    std::thread::sleep(delay);
                }
                attempt = attempt.saturating_add(1);
            }
        }
    }
}

async fn fetch_playlist_doc(
    transport: &Arc<dyn HttpTransport>,
    url: &Url,
) -> Result<PlaylistDoc, PlayerError> {
    let response = fetch_checked(transport, url, None, Some(PLAYLIST_FETCH_TIMEOUT)).await?;
    let final_url = response.final_url.clone();
    let bytes = response
        .body
        .into_bytes()
        .await
        .map_err(|_| PlayerError::PlaylistParse("unreadable playlist"))?;
    let body = String::from_utf8(bytes.to_vec())
        .map_err(|_| PlayerError::PlaylistParse("non-utf8 playlist"))?;
    parse_m3u8(&final_url, &body)
}

async fn prepare_hls_stream(
    transport: &Arc<dyn HttpTransport>,
    url: &Url,
    mime_type: &str,
    config: StreamConfig,
) -> Result<PreparedStream, PlayerError> {
    let playlist = match fetch_playlist_doc(transport, url).await? {
        PlaylistDoc::Media(media) => media,
        PlaylistDoc::Master(variants) => {
            let best = select_best_variant(&variants)
                .ok_or(PlayerError::PlaylistParse("no playable variants"))?;
            match fetch_playlist_doc(transport, &best.url).await? {
                PlaylistDoc::Media(media) => media,
                PlaylistDoc::Master(_) => {
                    return Err(PlayerError::PlaylistParse("nested master playlist"));
                }
            }
        }
    };
    if playlist.segments.is_empty() {
        return Err(PlayerError::PlaylistParse("no segments"));
    }

    let init_bytes = if let Some((ref map_url, map_range)) = playlist.init_map {
        Some(
            fetch_segment_with_retries(transport, map_url, map_range, config.segment_retry_delays)
                .await?,
        )
    } else {
        None
    };

    let first_bytes = if let Some(first_seg) = playlist.segments.first() {
        Some(
            fetch_segment_with_retries(
                transport,
                &first_seg.url,
                first_seg.byte_range,
                config.segment_retry_delays,
            )
            .await?,
        )
    } else {
        None
    };

    let cache = Arc::new(Mutex::new(SegmentCache::new(config.hls_cache_cap_bytes)));
    if let Some(ref first) = first_bytes
        && let Ok(mut guard) = cache.lock()
    {
        guard.insert(0, first.clone());
    }

    let placeholder_queue = ChunkQueue::new(config.hls_readahead_bytes);
    let handle = HlsStreamHandle {
        playlist: Arc::new(playlist),
        init_bytes,
        cache,
        transport: Arc::clone(transport),
        mime_type: mime_type.to_owned(),
        config,
        active_queue: Mutex::new(placeholder_queue),
    };

    let (queue, source) = handle.open_from_segment(0, first_bytes)?;
    if let Ok(mut guard) = handle.active_queue.lock() {
        *guard = queue;
    }

    Ok(PreparedStream {
        source,
        active: ActiveStream::Hls(handle),
    })
}

async fn prepare_progressive_stream(
    transport: &Arc<dyn HttpTransport>,
    url: &Url,
    mime_type: &str,
    config: StreamConfig,
) -> Result<PreparedStream, PlayerError> {
    let response = fetch_checked(transport, url, None, None).await?;
    let total_len = response.content_length;
    let accept_ranges = response.accept_ranges;
    let shared = ProgressiveShared::new(
        response.final_url,
        Arc::clone(transport),
        total_len,
        accept_ranges,
    );
    let mut chunks: ByteStream = response.body.into_stream();
    let mut prebuffered = 0_usize;
    let mut eof = false;

    while prebuffered < config.prebuffer_bytes {
        match chunks.next().await {
            Some(Ok(chunk)) => {
                prebuffered = prebuffered.saturating_add(chunk.len());
                if !shared.push(&chunk) {
                    return Err(PlayerError::StreamInterrupted);
                }
            }
            Some(Err(err)) => return Err(PlayerError::Api(err.into())),
            None => {
                eof = true;
                break;
            }
        }
    }

    if eof {
        shared.set_status(StreamState::Eof);
    } else {
        let worker = Arc::clone(&shared);
        if std::thread::Builder::new()
            .name("soundcumulus-progressive".into())
            .spawn(move || {
                while worker.status() == StreamState::Active {
                    match futures::executor::block_on(chunks.next()) {
                        Some(Ok(chunk)) if worker.push(&chunk) => {}
                        Some(Ok(_)) => return,
                        None => {
                            worker.set_status(StreamState::Eof);
                            return;
                        }
                        Some(Err(err)) => {
                            worker.set_status(StreamState::Failed(PlayerError::Api(err.into())));
                            return;
                        }
                    }
                }
            })
            .is_err()
        {
            shared.set_status(StreamState::Cancelled);
            return Err(PlayerError::WorkerSpawnFailed);
        }
    }

    let known_len = shared.known_len();
    let decoder = build_decoder(
        ProgressiveReader {
            shared: Arc::clone(&shared),
            pos: 0,
            range_window: None,
        },
        known_len,
        mime_type,
    )
    .inspect_err(|_| shared.set_status(StreamState::Cancelled))?;

    Ok(PreparedStream {
        source: Box::new(decoder),
        active: ActiveStream::Progressive(ProgressiveStreamHandle {
            shared,
            mime_type: mime_type.to_owned(),
        }),
    })
}

/// Downloads and prebuffers an [`AudioStream`] (either HLS or progressive)
/// using bounded memory and retries.
///
/// # Errors
/// Returns [`PlayerError`] if the stream URL is untrusted, playlist parsing
/// fails, prebuffering fails, or the format cannot be decoded.
pub async fn prepare_stream(
    transport: &Arc<dyn HttpTransport>,
    stream: &AudioStream,
    config: StreamConfig,
) -> Result<PreparedStream, PlayerError> {
    let url = validate_media_url(&stream.url)?;
    if stream.protocol == StreamProtocol::Hls {
        prepare_hls_stream(transport, &url, &stream.mime_type, config).await
    } else {
        prepare_progressive_stream(transport, &url, &stream.mime_type, config).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segment_cache_enforces_memory_cap_strictly() {
        let cap = 1024 * 1024; // 1 MB
        let mut cache = SegmentCache::new(cap);
        let chunk = Bytes::from(vec![0xAB_u8; 256 * 1024]); // 256 KB
        for i in 0..200_usize {
            // 50 MB total streamed through cache
            cache.insert(i, chunk.clone());
            assert!(cache.cached_bytes() <= cap);
        }
        assert_eq!(cache.cached_bytes(), cap);
        assert!(cache.get(0).is_none());
        assert!(cache.get(199).is_some());
    }
}
