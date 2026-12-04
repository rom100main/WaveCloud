//! Cross-platform audio output backed by `rodio` and `symphonia`.
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use crate::api::AudioStream;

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

#[derive(Debug, PartialEq, Eq)]
enum ParsedPlaylist {
    Master(Vec<String>),
    Media {
        init_segment: Option<String>,
        segments: Vec<String>,
    },
}

fn parse_map_uri(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("#EXT-X-MAP:")?;
    let uri_part = rest.split("URI=\"").nth(1)?;
    uri_part.split('"').next()
}

fn resolve_https_url(base: &reqwest::Url, reference: &str) -> Option<String> {
    let resolved = base.join(reference.trim()).ok()?;
    (resolved.scheme() == "https").then(|| resolved.to_string())
}

fn parse_m3u8(base_url: &str, body: &str) -> Result<ParsedPlaylist, String> {
    let base = reqwest::Url::parse(base_url).map_err(|_| "Invalid audio playlist URL.")?;
    let mut init_segment = None;
    let mut variants = Vec::new();
    let mut segments = Vec::new();
    let mut next_is_variant = false;

    for raw_line in body.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("#EXT-X-STREAM-INF") {
            next_is_variant = true;
            continue;
        }
        if let Some(uri) = parse_map_uri(line) {
            if let Some(resolved) = resolve_https_url(&base, uri) {
                init_segment = Some(resolved);
            }
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        let Some(resolved) = resolve_https_url(&base, line) else {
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

fn fetch_bytes(client: &reqwest::blocking::Client, url: &str) -> Result<Vec<u8>, String> {
    let response = client
        .get(url)
        .send()
        .map_err(|error| format!("Couldn’t load audio: {}", error.without_url()))?;
    if !response.status().is_success() {
        return Err(format!(
            "SoundCloud couldn’t play this track ({})",
            response.status()
        ));
    }
    response
        .bytes()
        .map(|bytes| bytes.to_vec())
        .map_err(|_| "Couldn’t read audio data.".into())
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
    let mut builder = rodio::Decoder::builder()
        .with_data(StreamingReader::new(buffer))
        .with_seekable(true);
    if let Some(len) = byte_len {
        builder = builder.with_byte_len(len);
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
    let mut response = client
        .get(&stream.url)
        .send()
        .map_err(|error| format!("Couldn’t load audio: {}", error.without_url()))?;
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

    let decoder = build_decoder(Arc::clone(&buffer), total_len, &stream.mime_type)?;
    Ok(PreparedStream { decoder, buffer })
}

fn resolve_media_playlist(
    client: &reqwest::blocking::Client,
    playlist_url: &str,
) -> Result<(Option<String>, Vec<String>), String> {
    let text = String::from_utf8(fetch_bytes(client, playlist_url)?)
        .map_err(|_| "Couldn’t read audio playlist.".to_owned())?;
    match parse_m3u8(playlist_url, &text)? {
        ParsedPlaylist::Media {
            init_segment,
            segments,
        } => Ok((init_segment, segments)),
        ParsedPlaylist::Master(variants) => {
            let first = variants
                .first()
                .ok_or("Audio playlist contains no playable variants.")?;
            let sub_text = String::from_utf8(fetch_bytes(client, first)?)
                .map_err(|_| "Couldn’t read audio playlist.".to_owned())?;
            match parse_m3u8(first, &sub_text)? {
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
    if let Some(init_url) = init_segment {
        let init_bytes = fetch_bytes(&client, &init_url)?;
        let _ = buffer.push(&init_bytes);
    }
    let first_bytes = fetch_bytes(&client, &first_segment)?;
    let _ = buffer.push(&first_bytes);

    let remaining: Vec<String> = segments_iter.collect();
    if remaining.is_empty() {
        buffer.mark_eof();
    } else {
        let worker_buffer = Arc::clone(&buffer);
        let _ = std::thread::Builder::new()
            .name("soundcumulus-hls".into())
            .spawn(move || {
                for segment_url in remaining {
                    if worker_buffer.is_cancelled() {
                        return;
                    }
                    if let Ok(bytes) = fetch_bytes(&client, &segment_url) {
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

    let decoder = build_decoder(Arc::clone(&buffer), None, &stream.mime_type)?;
    Ok(PreparedStream { decoder, buffer })
}

pub struct PreparedStream {
    decoder: rodio::Decoder<StreamingReader>,
    buffer: Arc<SharedBuffer>,
}

impl PreparedStream {
    pub fn cancel(&self) {
        self.buffer.cancel();
    }
}

pub fn prepare_stream(stream: &AudioStream) -> Result<PreparedStream, String> {
    let client = http_client()?;
    if is_hls_stream(stream) {
        prepare_hls(client, stream)
    } else {
        prepare_progressive(&client, stream)
    }
}

pub struct Player {
    sink: Option<rodio::MixerDeviceSink>,
    output: Option<rodio::Player>,
    active_buffer: Option<Arc<SharedBuffer>>,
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

    pub fn seek(&self, seconds: f64) {
        let Some(output) = &self.output else {
            return;
        };
        if let Ok(target) = Duration::try_from_secs_f64(seconds.max(0.)) {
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
    fn parses_media_m3u8_with_init_map_and_relative_segments() {
        let playlist = "\
#EXTM3U
#EXT-X-VERSION:7
#EXT-X-MAP:URI=\"init.mp4\"
#EXTINF:4.0,
seg0.m4s
#EXTINF:4.0,
https://cf-hls-media.sndcdn.com/seg1.m4s
#EXT-X-ENDLIST
";
        let parsed = parse_m3u8(
            "https://cf-hls-media.sndcdn.com/playlist/index.m3u8",
            playlist,
        );
        assert_eq!(
            parsed,
            Ok(ParsedPlaylist::Media {
                init_segment: Some("https://cf-hls-media.sndcdn.com/playlist/init.mp4".into()),
                segments: vec![
                    "https://cf-hls-media.sndcdn.com/playlist/seg0.m4s".into(),
                    "https://cf-hls-media.sndcdn.com/seg1.m4s".into(),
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
            Ok(ParsedPlaylist::Master(vec![
                "https://cf-hls-media.sndcdn.com/audio/128.m3u8".into()
            ]))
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
