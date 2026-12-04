//! Cross-platform audio output backed by `rodio` and `symphonia`.
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use crate::api::{self, AudioStream, Track};

const INITIAL_PREBUFFER_BYTES: usize = 64 * 1024;
const STREAM_CHUNK_BYTES: usize = 32 * 1024;

struct BufferState {
    bytes: Vec<u8>,
    total_len: Option<u64>,
    eof: bool,
    failed: bool,
    cancelled: bool,
}

struct SharedBuffer {
    state: Mutex<BufferState>,
    changed: Condvar,
    failed_flag: Arc<AtomicBool>,
}

impl SharedBuffer {
    fn new(total_len: Option<u64>) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(BufferState {
                bytes: Vec::new(),
                total_len,
                eof: false,
                failed: false,
                cancelled: false,
            }),
            changed: Condvar::new(),
            failed_flag: Arc::new(AtomicBool::new(false)),
        })
    }

    fn push(&self, chunk: &[u8]) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if state.cancelled {
            return false;
        }
        state.bytes.extend_from_slice(chunk);
        self.changed.notify_all();
        true
    }

    fn mark_eof(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.total_len = u64::try_from(state.bytes.len()).ok();
            state.eof = true;
            self.changed.notify_all();
        }
    }

    fn mark_failed(&self) {
        self.failed_flag.store(true, Ordering::Relaxed);
        if let Ok(mut state) = self.state.lock() {
            state.failed = true;
            self.changed.notify_all();
        }
    }

    fn cancel(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.cancelled = true;
            self.changed.notify_all();
        }
    }

    fn is_cancelled(&self) -> bool {
        self.state.lock().map_or(true, |state| state.cancelled)
    }

    fn final_len(&self) -> Option<u64> {
        let state = self.state.lock().ok()?;
        state.eof.then(|| state.total_len).flatten()
    }

    fn failed_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.failed_flag)
    }
}

pub struct StreamingReader {
    buffer: Arc<SharedBuffer>,
    position: u64,
}

impl StreamingReader {
    const fn new(buffer: Arc<SharedBuffer>) -> Self {
        Self {
            buffer,
            position: 0,
        }
    }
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
            if state.cancelled {
                return Ok(0);
            }
            let offset = usize::try_from(self.position)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "seek offset overflow"))?;
            if let Some(available) = state.bytes.get(offset..)
                && !available.is_empty()
            {
                let count = available.len().min(output.len());
                if let (Some(src), Some(dst)) = (available.get(..count), output.get_mut(..count)) {
                    dst.copy_from_slice(src);
                    let advance = u64::try_from(count).unwrap_or(0);
                    self.position = self.position.saturating_add(advance);
                    return Ok(count);
                }
            }
            if state.eof {
                return Ok(0);
            }
            if state.failed {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "audio stream download failed",
                ));
            }
            state = self
                .buffer
                .changed
                .wait(state)
                .map_err(|_| io::Error::other("audio buffer lock poisoned"))?;
        }
    }
}

impl Seek for StreamingReader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let target = match pos {
            SeekFrom::Start(offset) => offset,
            SeekFrom::Current(delta) => apply_signed_offset(self.position, delta)?,
            SeekFrom::End(delta) => {
                let end = {
                    let mut state = self
                        .buffer
                        .state
                        .lock()
                        .map_err(|_| io::Error::other("audio buffer lock poisoned"))?;
                    loop {
                        if let Some(total) = state.total_len {
                            break total;
                        }
                        if state.eof || state.failed || state.cancelled {
                            break u64::try_from(state.bytes.len()).unwrap_or(u64::MAX);
                        }
                        state = self
                            .buffer
                            .changed
                            .wait(state)
                            .map_err(|_| io::Error::other("audio buffer lock poisoned"))?;
                    }
                };
                apply_signed_offset(end, delta)?
            }
        };
        self.position = target;
        Ok(self.position)
    }
}

fn apply_signed_offset(base: u64, delta: i64) -> io::Result<u64> {
    if delta >= 0 {
        base.checked_add(delta.unsigned_abs())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek overflow"))
    } else {
        base.checked_sub(delta.unsigned_abs())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "negative seek offset"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ByteRange {
    start: u64,
    end_inclusive: u64,
}

impl ByteRange {
    const fn next_offset(self) -> u64 {
        self.end_inclusive.saturating_add(1)
    }

    fn header_value(self) -> String {
        format!("bytes={}-{}", self.start, self.end_inclusive)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SegmentRequest {
    url: String,
    fallback_query: Option<String>,
    range: Option<ByteRange>,
}

#[derive(Debug, PartialEq, Eq)]
enum ParsedPlaylist {
    Master(Vec<SegmentRequest>),
    Media {
        init_segment: Option<SegmentRequest>,
        segments: Vec<SegmentRequest>,
    },
}

fn parse_byterange(spec: &str, default_offset: u64) -> Option<ByteRange> {
    let trimmed = spec.trim().trim_matches('"');
    let (length_str, offset) = match trimmed.split_once('@') {
        Some((len, off)) => (len, off.parse::<u64>().ok()?),
        None => (trimmed, default_offset),
    };
    let length = length_str.parse::<u64>().ok()?;
    let end_inclusive = offset.checked_add(length.checked_sub(1)?)?;
    Some(ByteRange {
        start: offset,
        end_inclusive,
    })
}

fn parse_quoted_attribute<'a>(attributes: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("{key}=\"");
    let rest = attributes.split(&needle).nth(1)?;
    rest.split('"').next()
}

fn resolve_segment_request(
    base: &reqwest::Url,
    reference: &str,
    range: Option<ByteRange>,
) -> Option<SegmentRequest> {
    let trimmed = reference.trim();
    let is_relative_without_query = !trimmed.contains("://") && !trimmed.contains('?');
    let resolved = base.join(trimmed).ok()?;
    if resolved.scheme() != "https" {
        return None;
    }
    let fallback_query = is_relative_without_query
        .then(|| base.query().map(str::to_owned))
        .flatten();
    Some(SegmentRequest {
        url: resolved.to_string(),
        fallback_query,
        range,
    })
}

fn parse_m3u8(base_url: &str, body: &str) -> Result<ParsedPlaylist, String> {
    let base = reqwest::Url::parse(base_url).map_err(|_| "Invalid audio playlist URL.")?;
    let mut init_segment = None;
    let mut variants = Vec::new();
    let mut segments = Vec::new();
    let mut next_is_variant = false;
    let mut next_range = None;
    let mut rolling_offset = 0_u64;

    for raw_line in body.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("#EXT-X-STREAM-INF") {
            next_is_variant = true;
            continue;
        }
        if let Some(attributes) = line.strip_prefix("#EXT-X-MAP:") {
            if let Some(uri) = parse_quoted_attribute(attributes, "URI") {
                let range = parse_quoted_attribute(attributes, "BYTERANGE")
                    .and_then(|spec| parse_byterange(spec, 0));
                if let Some(resolved) = resolve_segment_request(&base, uri, range) {
                    init_segment = Some(resolved);
                }
            }
            continue;
        }
        if let Some(spec) = line.strip_prefix("#EXT-X-BYTERANGE:") {
            next_range = parse_byterange(spec, rolling_offset);
            if let Some(range) = next_range {
                rolling_offset = range.next_offset();
            }
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        let range = next_range.take();
        let Some(resolved) = resolve_segment_request(&base, line, range) else {
            return Err("Invalid audio segment URL.".into());
        };
        if next_is_variant {
            variants.push(resolved);
            next_is_variant = false;
        } else {
            segments.push(resolved);
        }
    }

    if variants.is_empty() {
        Ok(ParsedPlaylist::Media {
            init_segment,
            segments,
        })
    } else {
        Ok(ParsedPlaylist::Master(variants))
    }
}

fn http_client() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|error| format!("Couldn’t initialize audio client: {error}"))
}

fn send_get(
    client: &reqwest::blocking::Client,
    url: &str,
    range: Option<ByteRange>,
) -> Result<reqwest::blocking::Response, String> {
    let mut request = client.get(url);
    if let Some(range) = range {
        request = request.header(reqwest::header::RANGE, range.header_value());
    }
    request
        .send()
        .map_err(|error| format!("Couldn’t load audio: {}", error.without_url()))
}

fn fetch_segment_with_url(
    client: &reqwest::blocking::Client,
    segment: &SegmentRequest,
) -> Result<(String, Vec<u8>), String> {
    let mut response = send_get(client, &segment.url, segment.range)?;
    if matches!(response.status().as_u16(), 403 | 404)
        && let Some(query) = &segment.fallback_query
        && let Ok(mut fallback_url) = reqwest::Url::parse(&segment.url)
    {
        fallback_url.set_query(Some(query));
        response = send_get(client, fallback_url.as_str(), segment.range)?;
    }
    if !response.status().is_success() {
        return Err(format!(
            "SoundCloud couldn’t play this track ({})",
            response.status()
        ));
    }
    let final_url = response.url().as_str().to_owned();
    let bytes = response
        .bytes()
        .map(|bytes| bytes.to_vec())
        .map_err(|_| "Couldn’t read audio data.".to_owned())?;
    Ok((final_url, bytes))
}

fn fetch_segment(
    client: &reqwest::blocking::Client,
    segment: &SegmentRequest,
) -> Result<Vec<u8>, String> {
    fetch_segment_with_url(client, segment).map(|(_, bytes)| bytes)
}

fn is_hls_stream(stream: &AudioStream) -> bool {
    stream.protocol == "hls"
        || reqwest::Url::parse(&stream.url).is_ok_and(|url| {
            url.path()
                .rsplit_once('.')
                .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("m3u8"))
        })
}

fn base_mime_type(mime_type: &str) -> Option<&str> {
    let base = mime_type.split(';').next()?.trim();
    (!base.is_empty()).then_some(base)
}

fn extension_hint(mime_type: &str) -> Option<&'static str> {
    let lower = mime_type.to_ascii_lowercase();
    if lower.contains("mpeg") || lower.contains("mp3") {
        Some("mp3")
    } else if lower.contains("mp4") || lower.contains("aac") {
        Some("mp4")
    } else if lower.contains("ogg") {
        Some("ogg")
    } else {
        None
    }
}

fn build_decoder(
    buffer: Arc<SharedBuffer>,
    byte_len: Option<u64>,
    mime_type: &str,
) -> Result<rodio::Decoder<StreamingReader>, String> {
    let mut builder = rodio::Decoder::builder().with_data(StreamingReader::new(buffer));
    if let Some(len) = byte_len {
        builder = builder.with_byte_len(len);
    } else {
        // `symphonia-format-isomp4` requires a known byte length whenever `is_seekable` is true;
        // keep streaming HLS non-seekable until all segments finish buffering.
        builder = builder.with_seekable(false);
    }
    if let Some(base_mime) = base_mime_type(mime_type) {
        builder = builder.with_mime_type(base_mime);
    }
    if let Some(hint) = extension_hint(mime_type) {
        builder = builder.with_hint(hint);
    }
    builder
        .build()
        .map_err(|error| format!("SoundCloud audio format isn’t supported ({error})."))
}

fn prepare_progressive(
    client: &reqwest::blocking::Client,
    stream: &AudioStream,
) -> Result<PreparedStream, String> {
    let mut response = send_get(client, &stream.url, None)?;
    if !response.status().is_success() {
        return Err(format!(
            "SoundCloud couldn’t play this track ({})",
            response.status()
        ));
    }
    let total_len = response.content_length();
    let buffer = SharedBuffer::new(total_len);
    let mut chunk = vec![0_u8; STREAM_CHUNK_BYTES];
    let mut prebuffered = 0_usize;
    let mut reached_eof = false;

    while prebuffered < INITIAL_PREBUFFER_BYTES {
        let read = response
            .read(&mut chunk)
            .map_err(|_| "Couldn’t read audio stream.".to_owned())?;
        if read == 0 {
            reached_eof = true;
            break;
        }
        if let Some(slice) = chunk.get(..read) {
            let _ = buffer.push(slice);
        }
        prebuffered = prebuffered.saturating_add(read);
    }

    if reached_eof {
        buffer.mark_eof();
    } else {
        let worker_buffer = Arc::clone(&buffer);
        let _ = std::thread::Builder::new()
            .name("soundcumulus-audio".into())
            .spawn(move || {
                let mut chunk = vec![0_u8; STREAM_CHUNK_BYTES];
                loop {
                    if worker_buffer.is_cancelled() {
                        return;
                    }
                    match response.read(&mut chunk) {
                        Ok(0) => {
                            worker_buffer.mark_eof();
                            return;
                        }
                        Ok(read) => {
                            if let Some(slice) = chunk.get(..read)
                                && !worker_buffer.push(slice)
                            {
                                return;
                            }
                        }
                        Err(_) => {
                            worker_buffer.mark_failed();
                            return;
                        }
                    }
                }
            });
    }

    let known_len = total_len.or_else(|| buffer.final_len());
    let decoder = match build_decoder(Arc::clone(&buffer), known_len, &stream.mime_type) {
        Ok(decoder) => decoder,
        Err(error) => {
            buffer.cancel();
            return Err(error);
        }
    };
    Ok(PreparedStream {
        decoder,
        buffer,
        mime_type: stream.mime_type.clone(),
    })
}

fn resolve_media_playlist(
    client: &reqwest::blocking::Client,
    playlist_url: &str,
) -> Result<(Option<SegmentRequest>, Vec<SegmentRequest>), String> {
    let root_request = SegmentRequest {
        url: playlist_url.to_owned(),
        fallback_query: None,
        range: None,
    };
    let (resolved_url, raw_body) = fetch_segment_with_url(client, &root_request)?;
    let text =
        String::from_utf8(raw_body).map_err(|_| "Couldn’t read audio playlist.".to_owned())?;
    match parse_m3u8(&resolved_url, &text)? {
        ParsedPlaylist::Media {
            init_segment,
            segments,
        } => Ok((init_segment, segments)),
        ParsedPlaylist::Master(variants) => {
            let first = variants
                .first()
                .ok_or("Audio playlist contains no playable variants.")?;
            let (variant_url, sub_body) = fetch_segment_with_url(client, first)?;
            let sub_text = String::from_utf8(sub_body)
                .map_err(|_| "Couldn’t read audio playlist.".to_owned())?;
            match parse_m3u8(&variant_url, &sub_text)? {
                ParsedPlaylist::Media {
                    init_segment,
                    segments,
                } => Ok((init_segment, segments)),
                ParsedPlaylist::Master(_) => Err("Nested audio playlists aren’t supported.".into()),
            }
        }
    }
}

fn prepare_hls(
    client: reqwest::blocking::Client,
    stream: &AudioStream,
) -> Result<PreparedStream, String> {
    let (init_segment, segments) = resolve_media_playlist(&client, &stream.url)?;
    let mut segments_iter = segments.into_iter();
    let first_segment = segments_iter
        .next()
        .ok_or("Audio playlist contains no segments.")?;

    let buffer = SharedBuffer::new(None);
    if let Some(init) = init_segment {
        let init_bytes = fetch_segment(&client, &init)?;
        let _ = buffer.push(&init_bytes);
    }
    let first_bytes = fetch_segment(&client, &first_segment)?;
    let _ = buffer.push(&first_bytes);

    let remaining: Vec<SegmentRequest> = segments_iter.collect();
    if remaining.is_empty() {
        buffer.mark_eof();
    } else {
        let worker_buffer = Arc::clone(&buffer);
        let _ = std::thread::Builder::new()
            .name("soundcumulus-hls".into())
            .spawn(move || {
                for segment in remaining {
                    if worker_buffer.is_cancelled() {
                        return;
                    }
                    if let Ok(bytes) = fetch_segment(&client, &segment) {
                        if !worker_buffer.push(&bytes) {
                            return;
                        }
                    } else {
                        worker_buffer.mark_failed();
                        return;
                    }
                }
                worker_buffer.mark_eof();
            });
    }

    let known_len = buffer.final_len();
    let decoder = match build_decoder(Arc::clone(&buffer), known_len, &stream.mime_type) {
        Ok(decoder) => decoder,
        Err(error) => {
            buffer.cancel();
            return Err(error);
        }
    };
    Ok(PreparedStream {
        decoder,
        buffer,
        mime_type: stream.mime_type.clone(),
    })
}

pub struct PreparedStream {
    decoder: rodio::Decoder<StreamingReader>,
    buffer: Arc<SharedBuffer>,
    mime_type: String,
}

impl PreparedStream {
    pub fn cancel(&self) {
        self.buffer.cancel();
    }
}

fn prepare_stream(stream: &AudioStream) -> Result<PreparedStream, String> {
    let client = http_client()?;
    if is_hls_stream(stream) {
        prepare_hls(client, stream)
    } else {
        prepare_progressive(&client, stream)
    }
}

pub fn prepare_track_stream(token: &str, track: &Track) -> Result<PreparedStream, String> {
    let candidates = api::stream_candidates(track)?;
    let mut last_error = String::from("This track has no supported stream.");
    for candidate in candidates {
        match api::resolve_transcoding(token, track, &candidate)
            .and_then(|stream| prepare_stream(&stream))
        {
            Ok(prepared) => return Ok(prepared),
            Err(error) => last_error = error,
        }
    }
    Err(last_error)
}

pub struct Player {
    sink: Option<rodio::MixerDeviceSink>,
    output: Option<rodio::Player>,
    active_buffer: Option<Arc<SharedBuffer>>,
    active_mime_type: String,
    download_failed: Arc<AtomicBool>,
    volume: f32,
}

impl Player {
    pub fn new() -> Self {
        let sink = rodio::DeviceSinkBuilder::open_default_sink()
            .ok()
            .map(|mut sink| {
                sink.log_on_drop(false);
                sink
            });
        Self {
            sink,
            output: None,
            active_buffer: None,
            active_mime_type: String::new(),
            download_failed: Arc::new(AtomicBool::new(false)),
            volume: 0.8,
        }
    }

    fn ensure_sink(&mut self) -> Result<&rodio::MixerDeviceSink, String> {
        if self.sink.is_none() {
            let mut sink = rodio::DeviceSinkBuilder::open_default_sink()
                .map_err(|error| format!("Couldn’t open audio output device: {error}"))?;
            sink.log_on_drop(false);
            self.sink = Some(sink);
        }
        self.sink
            .as_ref()
            .ok_or_else(|| "Couldn’t open audio output device.".into())
    }

    pub fn play_prepared(&mut self, prepared: PreparedStream) -> Result<(), String> {
        self.stop();
        let volume = self.volume;
        let sink = self.ensure_sink()?;
        let rodio_player = rodio::Player::connect_new(sink.mixer());
        rodio_player.set_volume(volume);
        rodio_player.append(prepared.decoder);
        self.download_failed = prepared.buffer.failed_flag();
        self.active_buffer = Some(prepared.buffer);
        self.active_mime_type = prepared.mime_type;
        self.output = Some(rodio_player);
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
        if let Some(buffer) = self.active_buffer.take() {
            buffer.cancel();
        }
        if let Some(output) = self.output.take() {
            output.stop();
        }
        self.active_mime_type.clear();
        self.download_failed = Arc::new(AtomicBool::new(false));
    }

    pub fn position(&self) -> f64 {
        self.output
            .as_ref()
            .map_or(0., |output| output.get_pos().as_secs_f64().max(0.))
    }

    pub fn set_volume(&mut self, volume: f32) {
        let clamped = volume.clamp(0., 1.);
        self.volume = clamped;
        if let Some(output) = &self.output {
            output.set_volume(clamped);
        }
    }

    pub fn failed(&self) -> bool {
        self.download_failed.load(Ordering::Relaxed)
            && self.output.as_ref().is_some_and(rodio::Player::empty)
    }

    pub fn finished(&self) -> bool {
        !self.download_failed.load(Ordering::Relaxed)
            && self.output.as_ref().is_some_and(rodio::Player::empty)
    }

    pub fn seek(&mut self, seconds: f64) {
        let Ok(target) = Duration::try_from_secs_f64(seconds.max(0.)) else {
            return;
        };
        let was_paused = self.output.as_ref().is_some_and(rodio::Player::is_paused);
        if let Some(output) = &self.output
            && output.try_seek(target).is_ok()
        {
            return;
        }
        // If an HLS stream was opened non-seekably while downloading and has now finished
        // buffering, upgrade to a seekable decoder over the complete buffer.
        let Some(buffer) = self.active_buffer.clone() else {
            return;
        };
        let Some(len) = buffer.final_len() else {
            return;
        };
        let Ok(decoder) = build_decoder(buffer, Some(len), &self.active_mime_type) else {
            return;
        };
        let volume = self.volume;
        let Ok(sink) = self.ensure_sink() else {
            return;
        };
        let next_output = rodio::Player::connect_new(sink.mixer());
        next_output.set_volume(volume);
        if was_paused {
            next_output.pause();
        }
        next_output.append(decoder);
        let _ = next_output.try_seek(target);
        if let Some(previous) = self.output.replace(next_output) {
            previous.stop();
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
    fn parses_media_m3u8_with_init_map_byteranges_and_relative_segments() {
        let playlist = "\
#EXTM3U
#EXT-X-VERSION:7
#EXT-X-MAP:URI=\"init.mp4\",BYTERANGE=\"600@0\"
#EXTINF:4.0,
#EXT-X-BYTERANGE:1000@600
seg.m4s
#EXTINF:4.0,
#EXT-X-BYTERANGE:500
seg.m4s
#EXTINF:4.0,
https://cf-hls-media.sndcdn.com/seg1.m4s?sig=1
#EXT-X-ENDLIST
";
        let parsed = parse_m3u8(
            "https://cf-hls-media.sndcdn.com/playlist/index.m3u8?Policy=abc",
            playlist,
        );
        assert_eq!(
            parsed,
            Ok(ParsedPlaylist::Media {
                init_segment: Some(SegmentRequest {
                    url: "https://cf-hls-media.sndcdn.com/playlist/init.mp4".into(),
                    fallback_query: Some("Policy=abc".into()),
                    range: Some(ByteRange {
                        start: 0,
                        end_inclusive: 599,
                    }),
                }),
                segments: vec![
                    SegmentRequest {
                        url: "https://cf-hls-media.sndcdn.com/playlist/seg.m4s".into(),
                        fallback_query: Some("Policy=abc".into()),
                        range: Some(ByteRange {
                            start: 600,
                            end_inclusive: 1599,
                        }),
                    },
                    SegmentRequest {
                        url: "https://cf-hls-media.sndcdn.com/playlist/seg.m4s".into(),
                        fallback_query: Some("Policy=abc".into()),
                        range: Some(ByteRange {
                            start: 1600,
                            end_inclusive: 2099,
                        }),
                    },
                    SegmentRequest {
                        url: "https://cf-hls-media.sndcdn.com/seg1.m4s?sig=1".into(),
                        fallback_query: None,
                        range: None,
                    },
                ],
            })
        );
    }

    #[test]
    fn parses_master_m3u8_and_rejects_non_https_segments() {
        let master = "\
#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=128000
audio/128.m3u8
";
        assert_eq!(
            parse_m3u8("https://cf-hls-media.sndcdn.com/master.m3u8", master),
            Ok(ParsedPlaylist::Master(vec![SegmentRequest {
                url: "https://cf-hls-media.sndcdn.com/audio/128.m3u8".into(),
                fallback_query: None,
                range: None,
            }]))
        );
        let insecure = "#EXTM3U\nhttp://example.com/seg.mp3\n";
        assert!(parse_m3u8("https://cf-hls-media.sndcdn.com/index.m3u8", insecure).is_err());
    }

    #[test]
    fn streaming_reader_reads_and_seeks_across_buffered_data() {
        let buffer = SharedBuffer::new(Some(6));
        assert!(buffer.push(b"abc"));
        assert!(buffer.push(b"def"));
        buffer.mark_eof();

        let mut reader = StreamingReader::new(buffer);
        let mut out = [0_u8; 3];
        assert_eq!(reader.read(&mut out).ok(), Some(3));
        assert_eq!(&out, b"abc");
        assert_eq!(reader.seek(SeekFrom::End(-2)).ok(), Some(4));
        let mut tail = [0_u8; 4];
        assert_eq!(reader.read(&mut tail).ok(), Some(2));
        assert_eq!(tail.get(..2), Some(b"ef".as_slice()));
    }
}
