//! `SoundCloud` async API client and domain types.
mod client;
mod types;

pub use client::{
    ByteStream, MediaResponse, PageLimit, SoundCloudClient, stream_candidates, validate_media_url,
};
pub use types::{
    ApiError, AudioStream, Comment, OAuthToken, Playlist, PlaylistId, PlaylistKind, QueueEntry,
    QueueEntryId, StreamProtocol, StreamQuality, Track, TrackId, Transcoding, TransportErrorKind,
    User, UserId,
};
