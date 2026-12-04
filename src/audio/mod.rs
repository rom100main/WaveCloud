pub mod play_order;
pub mod player;

use std::fmt;

use crate::soundcloud::ApiError;

pub use play_order::{PlayOrder, RepeatMode};
pub use player::{Player, PreparedStream, prepare_track_stream};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlayerError {
    Api(ApiError),
    AudioDeviceUnavailable,
    UnsupportedFormat(String),
    PlaylistParse(&'static str),
    StreamInterrupted,
    WorkerSpawnFailed,
}

impl From<ApiError> for PlayerError {
    fn from(error: ApiError) -> Self {
        Self::Api(error)
    }
}

impl fmt::Display for PlayerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Api(err) => err.fmt(f),
            Self::AudioDeviceUnavailable => f.write_str("Couldn’t open audio output device."),
            Self::UnsupportedFormat(detail) => {
                write!(f, "SoundCloud audio format isn’t supported ({detail}).")
            }
            Self::PlaylistParse(reason) => write!(f, "Couldn’t read audio playlist ({reason})."),
            Self::StreamInterrupted => f.write_str("SoundCloud audio playback was interrupted."),
            Self::WorkerSpawnFailed => f.write_str("Couldn’t start audio download worker."),
        }
    }
}
