//! Cross-platform audio output backed by `rodio` and `symphonia`.
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use futures::StreamExt as _;
use url::Url;

use super::PlayerError;
use crate::soundcloud::{
    self, ApiError, AudioStream, ByteStream, HttpRequest, HttpResponse, HttpTransport, OAuthToken,
    SoundCloudClient, StreamProtocol, Track,
};

const PREBUFFER_BYTES: usize = 64 * 1024;
const PLAYLIST_FETCH_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, PartialEq, Eq)]
enum StreamState {
    Active,
    Eof,
    Failed(PlayerError),
    Cancelled,
}

struct BufferState {
    bytes: Vec<u8>,
    total_len: Option<u64>,
    status: StreamState,
}

struct SharedBuffer {
    state: Mutex<BufferState>,
    changed: Condvar,
}

impl SharedBuffer {
    fn new(total_len: Option<u64>) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(BufferState {
                bytes: Vec::new(),
                total_len,
                status: StreamState::Active,
            }),
            changed: Condvar::new(),
        })
    }

    fn push(&self, chunk: &[u8]) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if state.status != StreamState::Active {
            return false;
        }
        state.bytes.extend_from_slice(chunk);
        self.changed.notify_all();
        true
    }

    fn set_status(&self, status: StreamState) {
        if let Ok(mut state) = self.state.lock() {
            if state.status == StreamState::Cancelled {
                return;
            }
            if status == StreamState::Eof {
                state.total_len = u64::try_from(state.bytes.len()).ok();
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

    fn final_len(&self) -> Option<u64> {
        let state = self.state.lock().ok()?;
        (state.status == StreamState::Eof)
            .then_some(state.total_len)
            .flatten()
    }
}

pub struct StreamingReader {
    buffer: Arc<SharedBuffer>,
    pos: u64,
}

impl Read for StreamingReader {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if output.is_empty() {
            return Ok(0);
        }
        let mut state = self
            .buffer
            .state
            .lock()
            .map_err(|_| io::Error::other("audio buffer lock poisoned"))?;
        loop {
            if state.status == StreamState::Cancelled {
                return Ok(0);
            }
            let offset = usize::try_from(self.pos)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "seek offset overflow"))?;
            if let Some(mut available) = state.bytes.get(offset..)
                && !available.is_empty()
            {
                let count = available.read(output)?;
                self.pos = self.pos.saturating_add(u64::try_from(count).unwrap_or(0));
                return Ok(count);
            }
            match &state.status {
                StreamState::Failed(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "audio stream download failed",
                    ));
                }
                StreamState::Eof | StreamState::Cancelled => return Ok(0),
                StreamState::Active => {
                    state = self
                        .buffer
                        .changed
                        .wait(state)
                        .map_err(|_| io::Error::other("audio buffer lock poisoned"))?;
                }
            }
        }
    }
}

impl Seek for StreamingReader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let target = match pos {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::Current(delta) => self.pos.checked_add_signed(delta),
            SeekFrom::End(delta) => {
                let end = self
                    .buffer
                    .state
                    .lock()
                    .map_err(|_| io::Error::other("audio buffer lock poisoned"))?
                    .total_len
                    .ok_or_else(|| {
                        io::Error::new(io::ErrorKind::Unsupported, "unknown stream length")
                    })?;
                end.checked_add_signed(delta)
            }
        }
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid seek offset"))?;
        self.pos = target;
        Ok(target)
    }
}

async fn fetch_checked(
    transport: &Arc<dyn HttpTransport>,
    url: &str,
    timeout: Option<Duration>,
) -> Result<HttpResponse, PlayerError> {
    let parsed = Url::parse(url).map_err(|_| PlayerError::PlaylistParse("invalid URL"))?;
    let mut request = HttpRequest::get(parsed);
    if let Some(t) = timeout {
        request = request.with_timeout(t);
    }
    let response = transport.send(request).await.map_err(ApiError::from)?;
    if !(200..300).contains(&response.status) {
        return Err(PlayerError::Api(match response.status {
            401 => ApiError::Unauthorized,
            403 => ApiError::Forbidden,
            404 => ApiError::NotFound,
            429 => ApiError::RateLimited {
                retry_after: response.retry_after,
            },
            other => ApiError::HttpStatus(other),
        }));
    }
    Ok(response)
}

fn parse_m3u8(base_url: &str, body: &str) -> Result<(bool, Vec<String>), PlayerError> {
    let base = Url::parse(base_url).map_err(|_| PlayerError::PlaylistParse("invalid URL"))?;
    let mut is_master = false;
    let mut urls = Vec::new();
    for line in body.lines().map(str::trim).filter(|line| !line.is_empty()) {
        let target = if let Some(rest) = line.strip_prefix("#EXT-X-MAP:") {
            let Some(uri) = rest
                .split("URI=\"")
                .nth(1)
                .and_then(|s| s.split('"').next())
            else {
                continue;
            };
            uri
        } else if line.starts_with("#EXT-X-STREAM-INF") {
            is_master = true;
            continue;
        } else if line.starts_with('#') {
            continue;
        } else {
            line
        };
        let url = base
            .join(target)
            .map_err(|_| PlayerError::PlaylistParse("invalid segment URL"))?;
        if url.scheme() != "https" {
            return Err(PlayerError::PlaylistParse("insecure segment URL"));
        }
        urls.push(url.into());
    }
    Ok((is_master, urls))
}

async fn fetch_m3u8(
    transport: &Arc<dyn HttpTransport>,
    url: &str,
) -> Result<(bool, Vec<String>), PlayerError> {
    let response = fetch_checked(transport, url, Some(PLAYLIST_FETCH_TIMEOUT)).await?;
    let final_url = response.final_url.as_str().to_owned();
    let bytes = response
        .body
        .into_bytes()
        .await
        .map_err(|_| PlayerError::PlaylistParse("unreadable playlist"))?;
    let body = String::from_utf8(bytes.to_vec())
        .map_err(|_| PlayerError::PlaylistParse("non-utf8 playlist"))?;
    parse_m3u8(&final_url, &body)
}

fn build_decoder(
    buffer: Arc<SharedBuffer>,
    byte_len: Option<u64>,
    mime_type: &str,
) -> Result<rodio::Decoder<StreamingReader>, PlayerError> {
    let mut builder = rodio::Decoder::builder().with_data(StreamingReader { buffer, pos: 0 });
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

async fn start_stream_async(
    total_len: Option<u64>,
    mime_type: &str,
    mut chunks: ByteStream,
) -> Result<PreparedStream, PlayerError> {
    let buffer = SharedBuffer::new(total_len);
    let mut prebuffered = 0_usize;
    let mut eof = false;
    while prebuffered < PREBUFFER_BYTES {
        match chunks.next().await {
            Some(Ok(chunk)) => {
                prebuffered = prebuffered.saturating_add(chunk.len());
                let _ = buffer.push(&chunk);
            }
            Some(Err(err)) => return Err(PlayerError::Api(err.into())),
            None => {
                eof = true;
                break;
            }
        }
    }
    if eof {
        buffer.set_status(StreamState::Eof);
    } else {
        let worker = Arc::clone(&buffer);
        if std::thread::Builder::new()
            .name("soundcumulus-audio".into())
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
            buffer.set_status(StreamState::Cancelled);
            return Err(PlayerError::WorkerSpawnFailed);
        }
    }

    let known_len = total_len.or_else(|| buffer.final_len());
    let decoder = match build_decoder(Arc::clone(&buffer), known_len, mime_type) {
        Ok(decoder) => decoder,
        Err(error) => {
            buffer.set_status(StreamState::Cancelled);
            return Err(error);
        }
    };
    Ok(PreparedStream {
        decoder,
        buffer,
        mime_type: mime_type.to_owned(),
    })
}

async fn prepare_stream(
    transport: &Arc<dyn HttpTransport>,
    stream: &AudioStream,
) -> Result<PreparedStream, PlayerError> {
    if stream.protocol == StreamProtocol::Hls {
        let (is_master, mut urls) = fetch_m3u8(transport, &stream.url).await?;
        if is_master {
            let first = urls
                .first()
                .ok_or(PlayerError::PlaylistParse("no playable variants"))?;
            urls = fetch_m3u8(transport, first).await?.1;
        }
        if urls.is_empty() {
            return Err(PlayerError::PlaylistParse("no segments"));
        }
        let seg_transport = Arc::clone(transport);
        let seg_stream: ByteStream = Box::pin(futures::stream::unfold(
            (urls.into_iter(), seg_transport),
            |(mut iter, transport)| async move {
                let url = iter.next()?;
                let result =
                    match fetch_checked(&transport, &url, Some(PLAYLIST_FETCH_TIMEOUT)).await {
                        Ok(resp) => resp.body.into_bytes().await,
                        Err(err) => Err(soundcloud::TransportError::new(
                            soundcloud::TransportErrorKind::Other,
                            err.to_string(),
                        )),
                    };
                Some((result, (iter, transport)))
            },
        ));
        return start_stream_async(None, &stream.mime_type, seg_stream).await;
    }
    let response = fetch_checked(transport, &stream.url, None).await?;
    let total_len = response.content_length;
    start_stream_async(total_len, &stream.mime_type, response.body.into_stream()).await
}

pub struct PreparedStream {
    decoder: rodio::Decoder<StreamingReader>,
    buffer: Arc<SharedBuffer>,
    mime_type: String,
}

impl PreparedStream {
    pub fn cancel(&self) {
        self.buffer.set_status(StreamState::Cancelled);
    }
}

/// Resolves and prebuffers the highest-priority playable transcoding for a track.
///
/// # Errors
/// Returns [`PlayerError`] if no candidate transcoding can be resolved or decoded.
pub async fn prepare_track_stream(
    client: &SoundCloudClient,
    token: &OAuthToken,
    track: &Track,
) -> Result<PreparedStream, PlayerError> {
    let transport = client.transport();
    let mut last_error = PlayerError::Api(ApiError::NoPlayableStream);
    for candidate in soundcloud::stream_candidates(track)? {
        let stream = match client.resolve_transcoding(token, track, candidate).await {
            Ok(stream) => stream,
            Err(api_err) => {
                if !api_err.is_candidate_fallback_eligible() {
                    return Err(PlayerError::Api(api_err));
                }
                last_error = PlayerError::Api(api_err);
                continue;
            }
        };
        match prepare_stream(&transport, &stream).await {
            Ok(prepared) => return Ok(prepared),
            Err(error) => {
                if let PlayerError::Api(ref api_err) = error
                    && !api_err.is_candidate_fallback_eligible()
                {
                    return Err(error);
                }
                last_error = error;
            }
        }
    }
    Err(last_error)
}

pub struct Player {
    sink: Option<rodio::MixerDeviceSink>,
    output: Option<rodio::Player>,
    buffer: Option<Arc<SharedBuffer>>,
    mime_type: String,
    volume: f32,
}

impl Default for Player {
    fn default() -> Self {
        Self::new()
    }
}

impl Player {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            sink: None,
            output: None,
            buffer: None,
            mime_type: String::new(),
            volume: 0.8,
        }
    }

    fn ensure_sink(&mut self) -> Result<&rodio::MixerDeviceSink, PlayerError> {
        if self.sink.is_none() {
            let mut sink = rodio::DeviceSinkBuilder::open_default_sink()
                .map_err(|_| PlayerError::AudioDeviceUnavailable)?;
            sink.log_on_drop(false);
            self.sink = Some(sink);
        }
        self.sink
            .as_ref()
            .ok_or(PlayerError::AudioDeviceUnavailable)
    }

    fn attach_output(
        &mut self,
        decoder: rodio::Decoder<StreamingReader>,
        paused: bool,
    ) -> Result<&rodio::Player, PlayerError> {
        let volume = self.volume;
        let next = rodio::Player::connect_new(self.ensure_sink()?.mixer());
        next.set_volume(volume);
        if paused {
            next.pause();
        }
        next.append(decoder);
        if let Some(previous) = self.output.replace(next) {
            previous.stop();
        }
        self.output
            .as_ref()
            .ok_or(PlayerError::AudioDeviceUnavailable)
    }

    /// Starts playback of a prebuffered stream.
    ///
    /// # Errors
    /// Returns [`PlayerError::AudioDeviceUnavailable`] if the output device cannot be opened.
    pub fn play_prepared(&mut self, prepared: PreparedStream) -> Result<(), PlayerError> {
        self.stop();
        self.attach_output(prepared.decoder, false)?;
        self.buffer = Some(prepared.buffer);
        self.mime_type = prepared.mime_type;
        Ok(())
    }

    pub fn play(&self) {
        if let Some(output) = &self.output {
            output.play();
        }
    }

    pub fn pause(&self) {
        if let Some(output) = &self.output {
            output.pause();
        }
    }

    pub fn stop(&mut self) {
        if let Some(buffer) = self.buffer.take() {
            buffer.set_status(StreamState::Cancelled);
        }
        if let Some(output) = self.output.take() {
            output.stop();
        }
        self.mime_type.clear();
    }

    #[must_use]
    pub fn position(&self) -> f64 {
        self.output
            .as_ref()
            .map_or(0., |output| output.get_pos().as_secs_f64().max(0.))
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0., 1.);
        if let Some(output) = &self.output {
            output.set_volume(self.volume);
        }
    }

    fn buffer_status(&self) -> Option<StreamState> {
        self.buffer.as_deref().map(SharedBuffer::status)
    }

    #[must_use]
    pub fn failure_error(&self) -> Option<PlayerError> {
        if !self.output.as_ref().is_some_and(rodio::Player::empty) {
            return None;
        }
        match self.buffer_status() {
            Some(StreamState::Failed(err)) => Some(err),
            Some(StreamState::Active) => Some(PlayerError::StreamInterrupted),
            _ => None,
        }
    }

    #[must_use]
    pub fn finished(&self) -> bool {
        self.output.as_ref().is_some_and(rodio::Player::empty)
            && self.buffer_status() == Some(StreamState::Eof)
    }

    pub fn seek(&mut self, seconds: f64) {
        let Ok(target) = Duration::try_from_secs_f64(seconds.max(0.)) else {
            return;
        };
        if self
            .output
            .as_ref()
            .is_some_and(|output| output.try_seek(target).is_ok())
        {
            return;
        }
        let Some(buffer) = self.buffer.clone() else {
            return;
        };
        let Some(len) = buffer.final_len() else {
            return;
        };
        let Ok(decoder) = build_decoder(buffer, Some(len), &self.mime_type) else {
            return;
        };
        let was_paused = self.output.as_ref().is_some_and(rodio::Player::is_paused);
        if let Ok(output) = self.attach_output(decoder, was_paused) {
            let _ = output.try_seek(target);
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_m3u8_media_init_map_master_and_rejects_http() {
        let media = "#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:4.0,\nseg0.m4s\nhttps://cdn.test/seg1.m4s\n";
        assert_eq!(
            parse_m3u8("https://cdn.test/hls/index.m3u8", media),
            Ok((
                false,
                vec![
                    "https://cdn.test/hls/init.mp4".into(),
                    "https://cdn.test/hls/seg0.m4s".into(),
                    "https://cdn.test/seg1.m4s".into(),
                ]
            ))
        );
        let master = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=128000\naudio/128.m3u8\n";
        assert_eq!(
            parse_m3u8("https://cdn.test/master.m3u8", master),
            Ok((true, vec!["https://cdn.test/audio/128.m3u8".into()]))
        );
        assert!(
            parse_m3u8(
                "https://cdn.test/i.m3u8",
                "#EXTM3U\nhttp://cdn.test/a.mp3\n"
            )
            .is_err()
        );
    }

    #[test]
    fn streaming_reader_reads_and_seeks() {
        let buffer = SharedBuffer::new(Some(6));
        assert!(buffer.push(b"abc"));
        assert!(buffer.push(b"def"));
        buffer.set_status(StreamState::Eof);

        let mut reader = StreamingReader { buffer, pos: 0 };
        let mut out = [0_u8; 3];
        assert_eq!(reader.read(&mut out).ok(), Some(3));
        assert_eq!(&out, b"abc");
        assert_eq!(reader.seek(SeekFrom::End(-2)).ok(), Some(4));
        let mut tail = [0_u8; 4];
        assert_eq!(reader.read(&mut tail).ok(), Some(2));
        assert_eq!(tail.get(..2), Some(b"ef".as_slice()));
    }
}
