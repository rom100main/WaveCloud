//! High-level audio player backed directly by `rodio` and bounded HLS /
//! progressive streams with explicit seek outcomes and error reporting.
use std::time::Duration;

use super::PlayerError;
use super::stream::{ActiveStream, AudioSource, PreparedStream, StreamState, prepare_stream};
use crate::soundcloud::{self, ApiError, OAuthToken, SoundCloudClient, Track};

/// Explicit result of a [`Player::seek`] call so callers can keep scrubber
/// position and comment timelines in sync without snap-back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeekOutcome {
    /// Output seeked cleanly to the requested position.
    Seeked(Duration),
    /// Stream was repositioned to the nearest HLS segment boundary.
    Repositioned(Duration),
    /// Seeking is not possible for the current stream state.
    Unsupported,
}

impl SeekOutcome {
    #[must_use]
    pub const fn position(self) -> Option<Duration> {
        match self {
            Self::Seeked(pos) | Self::Repositioned(pos) => Some(pos),
            Self::Unsupported => None,
        }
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

/// Desktop audio player backed by `rodio`.
pub struct Player {
    sink: Option<rodio::MixerDeviceSink>,
    output: Option<rodio::Player>,
    stream: Option<ActiveStream>,
    position_base: Duration,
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
            stream: None,
            position_base: Duration::ZERO,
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

    fn attach_source(&mut self, source: AudioSource, paused: bool) -> Result<(), PlayerError> {
        let volume = self.volume;
        let next = rodio::Player::connect_new(self.ensure_sink()?.mixer());
        next.set_volume(volume);
        if paused {
            next.pause();
        }
        next.append(source);
        if let Some(previous) = self.output.replace(next) {
            previous.stop();
        }
        Ok(())
    }

    /// Starts playback of a prebuffered stream.
    ///
    /// # Errors
    /// Returns [`PlayerError::AudioDeviceUnavailable`] if the output device cannot be opened.
    pub fn play_prepared(&mut self, prepared: PreparedStream) -> Result<(), PlayerError> {
        self.stop();
        self.attach_source(prepared.source, false)?;
        self.stream = Some(prepared.active);
        self.position_base = Duration::ZERO;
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
        if let Some(stream) = self.stream.take() {
            stream.cancel();
        }
        if let Some(output) = self.output.take() {
            output.stop();
        }
        self.position_base = Duration::ZERO;
    }

    #[must_use]
    pub fn position(&self) -> f64 {
        let elapsed = self
            .output
            .as_ref()
            .map_or(Duration::ZERO, rodio::Player::get_pos);
        self.position_base
            .saturating_add(elapsed)
            .as_secs_f64()
            .max(0.)
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0., 1.);
        if let Some(output) = &self.output {
            output.set_volume(self.volume);
        }
    }

    fn stream_status(&self) -> Option<StreamState> {
        self.stream.as_ref().map(ActiveStream::status)
    }

    fn try_seek_output(&self, target: Duration) -> bool {
        self.output
            .as_ref()
            .is_some_and(|output| output.try_seek(target).is_ok())
    }

    /// Returns any playback failure if output drained unexpectedly.
    pub fn take_error(&self) -> Option<PlayerError> {
        if !self.output.as_ref().is_some_and(rodio::Player::empty) {
            return None;
        }
        match self.stream_status() {
            Some(StreamState::Failed(err)) => Some(err),
            Some(StreamState::Active) => Some(PlayerError::StreamInterrupted),
            _ => None,
        }
    }

    #[must_use]
    pub fn finished(&self) -> bool {
        self.output.as_ref().is_some_and(rodio::Player::empty)
            && self.stream_status() == Some(StreamState::Eof)
    }

    /// Seeks playback to `target`, using instant `#EXTINF` segment
    /// repositioning for HLS streams and in-place / rebuilt seeking for
    /// progressive streams.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if repositioning an HLS segment or reopening
    /// audio output fails.
    pub fn seek(&mut self, target: Duration) -> Result<SeekOutcome, PlayerError> {
        let was_paused = self.output.as_ref().is_some_and(rodio::Player::is_paused);
        match &self.stream {
            Some(ActiveStream::Hls(hls)) => {
                let Some((seg_start, decoder)) = hls.reposition(target)? else {
                    return Ok(SeekOutcome::Unsupported);
                };
                self.attach_source(decoder, was_paused)?;
                let intra = target.saturating_sub(seg_start);
                self.position_base = seg_start;
                if !intra.is_zero() && self.try_seek_output(intra) {
                    Ok(SeekOutcome::Seeked(target))
                } else {
                    Ok(SeekOutcome::Repositioned(seg_start))
                }
            }
            Some(ActiveStream::Progressive(prog)) => {
                if self.try_seek_output(target) {
                    self.position_base = Duration::ZERO;
                    return Ok(SeekOutcome::Seeked(target));
                }
                let Some(decoder) = prog.rebuild_decoder()? else {
                    return Ok(SeekOutcome::Unsupported);
                };
                self.attach_source(decoder, was_paused)?;
                self.position_base = Duration::ZERO;
                if self.try_seek_output(target) {
                    Ok(SeekOutcome::Seeked(target))
                } else {
                    Ok(SeekOutcome::Unsupported)
                }
            }
            None => Ok(SeekOutcome::Unsupported),
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop();
    }
}
