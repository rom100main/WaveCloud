//! Audio playback, bounded streaming, M3U8 parsing, and queue ordering.
pub mod m3u8;
pub mod output;
mod play_order;
mod player;
pub mod stream;

use std::fmt;

use crate::soundcloud::ApiError;

pub use output::{
    AudioOutput, BoxedAudioSource, FakeAudioBehavior, FakeAudioOutput, FakeAudioState, RodioOutput,
};
pub use play_order::{PlayOrder, RepeatMode};
pub use player::{Player, SeekOutcome, prepare_track_stream, prepare_track_stream_with_config};
pub use stream::{ActiveStream, HlsStreamHandle, PreparedStream, StreamConfig, StreamState};

/// Typed errors produced while resolving, decoding, or playing audio.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlayerError {
    Api(ApiError),
    PlaylistParse(&'static str),
    UnsupportedFormat(String),
    AudioDeviceUnavailable,
    WorkerSpawnFailed,
    StreamInterrupted,
}

impl fmt::Display for PlayerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Api(error) => error.fmt(f),
            Self::PlaylistParse(reason) => write!(f, "Couldn’t read audio playlist ({reason})."),
            Self::UnsupportedFormat(detail) => {
                write!(f, "Unsupported audio format: {detail}")
            }
            Self::AudioDeviceUnavailable => f.write_str("Couldn’t open an audio output device."),
            Self::WorkerSpawnFailed => f.write_str("Couldn’t start the background audio loader."),
            Self::StreamInterrupted => f.write_str("Audio stream was interrupted while playing."),
        }
    }
}

impl From<ApiError> for PlayerError {
    fn from(error: ApiError) -> Self {
        Self::Api(error)
    }
}
