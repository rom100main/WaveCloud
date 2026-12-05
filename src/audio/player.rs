//! High-level audio player orchestrating [`AudioOutput`] and bounded HLS /
//! progressive streams with explicit seek outcomes and error reporting.
use std::time::Duration;

use super::PlayerError;
use super::output::{AudioOutput, RodioOutput};
use super::stream::{ActiveStream, PreparedStream, StreamConfig, StreamState, prepare_stream};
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

/// Resolves and prebuffers the highest-priority playable transcoding for a track
/// using the default [`StreamConfig`].
///
/// # Errors
/// Returns [`PlayerError`] if no candidate transcoding can be resolved or decoded.
pub async fn prepare_track_stream(
    client: &SoundCloudClient,
    token: &OAuthToken,
    track: &Track,
) -> Result<PreparedStream, PlayerError> {
    prepare_track_stream_with_config(client, token, track, StreamConfig::default()).await
}

/// Resolves and prebuffers the highest-priority playable transcoding for a track
/// with custom streaming configuration (useful for tests).
///
/// # Errors
/// Returns [`PlayerError`] if no candidate transcoding can be resolved or decoded.
pub async fn prepare_track_stream_with_config(
    client: &SoundCloudClient,
    token: &OAuthToken,
    track: &Track,
    config: StreamConfig,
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
        match prepare_stream(&transport, &stream, config).await {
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

/// Desktop audio player backed by an injectable [`AudioOutput`].
pub struct Player {
    output: Box<dyn AudioOutput>,
    stream: Option<ActiveStream>,
    position_base: Duration,
    last_error: Option<PlayerError>,
}

impl Default for Player {
    fn default() -> Self {
        Self::new()
    }
}

impl Player {
    #[must_use]
    pub fn new() -> Self {
        Self::with_output(Box::new(RodioOutput::new()))
    }

    #[must_use]
    pub fn with_output(output: Box<dyn AudioOutput>) -> Self {
        Self {
            output,
            stream: None,
            position_base: Duration::ZERO,
            last_error: None,
        }
    }

    /// Starts playback of a prebuffered stream.
    ///
    /// # Errors
    /// Returns [`PlayerError::AudioDeviceUnavailable`] if the output device cannot be opened.
    pub fn play_prepared(&mut self, prepared: PreparedStream) -> Result<(), PlayerError> {
        self.stop();
        self.output.play_source(prepared.source, false)?;
        self.stream = Some(prepared.active);
        self.position_base = Duration::ZERO;
        self.last_error = None;
        Ok(())
    }

    pub fn play(&self) {
        self.output.play();
    }

    pub fn pause(&self) {
        self.output.pause();
    }

    pub fn stop(&mut self) {
        if let Some(stream) = self.stream.take() {
            stream.cancel();
        }
        self.output.stop();
        self.position_base = Duration::ZERO;
        self.last_error = None;
    }

    #[must_use]
    pub fn position(&self) -> f64 {
        self.position_base
            .saturating_add(self.output.position())
            .as_secs_f64()
            .max(0.)
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.output.set_volume(volume);
    }

    #[must_use]
    pub const fn active_stream(&self) -> Option<&ActiveStream> {
        self.stream.as_ref()
    }

    fn stream_status(&self) -> Option<StreamState> {
        self.stream.as_ref().map(ActiveStream::status)
    }

    /// Consumes and returns the latest playback error, if any.
    pub fn take_error(&mut self) -> Option<PlayerError> {
        if let Some(err) = self.last_error.take() {
            return Some(err);
        }
        self.failure_error()
    }

    #[must_use]
    pub fn failure_error(&self) -> Option<PlayerError> {
        if let Some(err) = &self.last_error {
            return Some(err.clone());
        }
        if !self.output.is_empty() {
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
        self.output.is_empty() && self.stream_status() == Some(StreamState::Eof)
    }

    /// Seeks playback to `target`, using instant `#EXTINF` segment
    /// repositioning for HLS streams and in-place / rebuilt seeking for
    /// progressive streams.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if repositioning an HLS segment or reopening
    /// audio output fails.
    pub fn seek(&mut self, target: Duration) -> Result<SeekOutcome, PlayerError> {
        let was_paused = self.output.is_paused();
        match &self.stream {
            Some(ActiveStream::Hls(hls)) => {
                let Some((seg_start, decoder)) = hls.reposition(target)? else {
                    return Ok(SeekOutcome::Unsupported);
                };
                self.output.play_source(decoder, was_paused)?;
                let intra = target.saturating_sub(seg_start);
                self.position_base = seg_start;
                if !intra.is_zero() && self.output.try_seek(intra) {
                    Ok(SeekOutcome::Seeked(target))
                } else {
                    Ok(SeekOutcome::Repositioned(seg_start))
                }
            }
            Some(ActiveStream::Progressive(prog)) => {
                if self.output.try_seek(target) {
                    self.position_base = Duration::ZERO;
                    return Ok(SeekOutcome::Seeked(target));
                }
                let Some(decoder) = prog.rebuild_decoder()? else {
                    return Ok(SeekOutcome::Unsupported);
                };
                self.output.play_source(decoder, was_paused)?;
                self.position_base = Duration::ZERO;
                if self.output.try_seek(target) {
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
