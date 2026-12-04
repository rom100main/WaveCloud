//! Cross-platform audio output backed by `rodio` and `symphonia`.
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use crate::api::{self, AudioStream, Track};

const PREBUFFER_BYTES: usize = 64 * 1024;
const CHUNK_BYTES: usize = 32 * 1024;

struct BufferState {
    bytes: Vec<u8>,
    total_len: Option<u64>,
    eof: bool,
}

struct SharedBuffer {
    state: Mutex<BufferState>,
    changed: Condvar,
    failed: AtomicBool,
    cancelled: AtomicBool,
}

impl SharedBuffer {
    fn new(total_len: Option<u64>) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(BufferState {
                bytes: Vec::new(),
                total_len,
                eof: false,
            }),
            changed: Condvar::new(),
            failed: AtomicBool::new(false),
            cancelled: AtomicBool::new(false),
        })
    }

    fn push(&self, chunk: &[u8]) -> bool {
        if self.cancelled.load(Ordering::Relaxed) {
            return false;
        }
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        state.bytes.extend_from_slice(chunk);
        self.changed.notify_all();
        true
    }

    fn finish(&self, failed: bool) {
        if failed {
            self.failed.store(true, Ordering::Relaxed);
        }
        if let Ok(mut state) = self.state.lock() {
            if !failed {
                state.total_len = u64::try_from(state.bytes.len()).ok();
            }
            state.eof = true;
            self.changed.notify_all();
        }
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
        self.changed.notify_all();
    }

    fn final_len(&self) -> Option<u64> {
        (!self.failed.load(Ordering::Relaxed))
            .then(|| {
                let state = self.state.lock().ok()?;
                state.eof.then_some(state.total_len).flatten()
            })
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
            if self.buffer.cancelled.load(Ordering::Relaxed) {
                return Ok(0);
            }
            let offset = usize::try_from(self.pos)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "seek offset overflow"))?;
            if let Some(available) = state.bytes.get(offset..)
                && !available.is_empty()
            {
                let count = available.len().min(output.len());
                if let (Some(src), Some(dst)) = (available.get(..count), output.get_mut(..count)) {
                    dst.copy_from_slice(src);
                    self.pos = self.pos.saturating_add(u64::try_from(count).unwrap_or(0));
                    return Ok(count);
                }
            }
            if self.buffer.failed.load(Ordering::Relaxed) {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "audio stream download failed",
                ));
            }
            if state.eof {
                return Ok(0);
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

fn fetch(
    client: &reqwest::blocking::Client,
    url: &str,
) -> Result<reqwest::blocking::Response, String> {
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
    Ok(response)
}

fn parse_m3u8(base_url: &str, body: &str) -> Result<(bool, Vec<String>), String> {
    let base = reqwest::Url::parse(base_url).map_err(|_| "Invalid audio playlist URL.")?;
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
            .map_err(|_| "Invalid audio segment URL.")?;
        if url.scheme() != "https" {
            return Err("Invalid audio segment URL.".into());
        }
        urls.push(url.into());
    }
    Ok((is_master, urls))
}

fn build_decoder(
    buffer: Arc<SharedBuffer>,
    byte_len: Option<u64>,
    mime_type: &str,
) -> Result<rodio::Decoder<StreamingReader>, String> {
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
        .map_err(|error| format!("SoundCloud audio format isn’t supported ({error})."))
}

fn start_stream(
    total_len: Option<u64>,
    mime_type: &str,
    mut next_chunk: impl FnMut() -> Result<Option<Vec<u8>>, String> + Send + 'static,
) -> Result<PreparedStream, String> {
    let buffer = SharedBuffer::new(total_len);
    let mut prebuffered = 0_usize;
    let mut eof = false;
    while prebuffered < PREBUFFER_BYTES {
        if let Some(chunk) = next_chunk()? {
            prebuffered = prebuffered.saturating_add(chunk.len());
            let _ = buffer.push(&chunk);
        } else {
            eof = true;
            break;
        }
    }
    if eof {
        buffer.finish(false);
    } else {
        let worker = Arc::clone(&buffer);
        let _ = std::thread::Builder::new()
            .name("soundcumulus-audio".into())
            .spawn(move || {
                while !worker.cancelled.load(Ordering::Relaxed) {
                    match next_chunk() {
                        Ok(Some(chunk)) if worker.push(&chunk) => {}
                        Ok(Some(_)) => return,
                        Ok(None) => {
                            worker.finish(false);
                            return;
                        }
                        Err(_) => {
                            worker.finish(true);
                            return;
                        }
                    }
                }
            });
    }

    let known_len = total_len.or_else(|| buffer.final_len());
    let decoder = match build_decoder(Arc::clone(&buffer), known_len, mime_type) {
        Ok(decoder) => decoder,
        Err(error) => {
            buffer.cancel();
            return Err(error);
        }
    };
    Ok(PreparedStream {
        decoder,
        buffer,
        mime_type: mime_type.to_owned(),
    })
}

fn fetch_m3u8(
    client: &reqwest::blocking::Client,
    url: &str,
) -> Result<(bool, Vec<String>), String> {
    let response = fetch(client, url)?;
    let final_url = response.url().as_str().to_owned();
    let body = response
        .text()
        .map_err(|_| "Couldn’t read audio playlist.")?;
    parse_m3u8(&final_url, &body)
}

fn prepare_hls(
    client: reqwest::blocking::Client,
    stream: &AudioStream,
) -> Result<PreparedStream, String> {
    let (is_master, mut urls) = fetch_m3u8(&client, &stream.url)?;
    if is_master {
        let first = urls
            .first()
            .ok_or("Audio playlist contains no playable variants.")?;
        urls = fetch_m3u8(&client, first)?.1;
    }
    if urls.is_empty() {
        return Err("Audio playlist contains no segments.".into());
    }
    let mut segments = urls.into_iter();
    start_stream(None, &stream.mime_type, move || {
        let Some(segment_url) = segments.next() else {
            return Ok(None);
        };
        let bytes = fetch(&client, &segment_url)?
            .bytes()
            .map(|b| b.to_vec())
            .map_err(|_| "Couldn’t read audio data.".to_owned())?;
        Ok(Some(bytes))
    })
}

fn prepare_stream(stream: &AudioStream) -> Result<PreparedStream, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|error| format!("Couldn’t initialize audio client: {error}"))?;
    if stream.protocol == "hls" {
        return prepare_hls(client, stream);
    }
    let mut response = fetch(&client, &stream.url)?;
    let total_len = response.content_length();
    start_stream(total_len, &stream.mime_type, move || {
        let mut chunk = vec![0_u8; CHUNK_BYTES];
        let read = response
            .read(&mut chunk)
            .map_err(|_| "Couldn’t read audio stream.".to_owned())?;
        if read == 0 {
            return Ok(None);
        }
        chunk.truncate(read);
        Ok(Some(chunk))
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

pub fn prepare_track_stream(token: &str, track: &Track) -> Result<PreparedStream, String> {
    let mut last_error = String::from("This track has no supported stream.");
    for candidate in api::stream_candidates(track)? {
        match api::resolve_transcoding(token, track, candidate)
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
    buffer: Option<Arc<SharedBuffer>>,
    mime_type: String,
    volume: f32,
}

impl Player {
    pub const fn new() -> Self {
        Self {
            sink: None,
            output: None,
            buffer: None,
            mime_type: String::new(),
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
        let output = rodio::Player::connect_new(self.ensure_sink()?.mixer());
        output.set_volume(volume);
        output.append(prepared.decoder);
        self.buffer = Some(prepared.buffer);
        self.mime_type = prepared.mime_type;
        self.output = Some(output);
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
            buffer.cancel();
        }
        if let Some(output) = self.output.take() {
            output.stop();
        }
        self.mime_type.clear();
    }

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

    pub fn failed(&self) -> bool {
        self.buffer
            .as_deref()
            .is_some_and(|b| b.failed.load(Ordering::Relaxed))
            && self.output.as_ref().is_some_and(rodio::Player::empty)
    }

    pub fn finished(&self) -> bool {
        !self
            .buffer
            .as_deref()
            .is_some_and(|b| b.failed.load(Ordering::Relaxed))
            && self.output.as_ref().is_some_and(rodio::Player::empty)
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
        let volume = self.volume;
        let Ok(sink) = self.ensure_sink() else {
            return;
        };
        let next = rodio::Player::connect_new(sink.mixer());
        next.set_volume(volume);
        if was_paused {
            next.pause();
        }
        next.append(decoder);
        let _ = next.try_seek(target);
        if let Some(previous) = self.output.replace(next) {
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
        buffer.finish(false);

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
