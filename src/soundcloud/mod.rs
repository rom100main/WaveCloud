//! `SoundCloud` API client, async HTTP transport seam, and domain types.
mod client;
pub mod transport;
mod types;

pub use client::{PageLimit, RetryPolicy, SoundCloudClient, stream_candidates, validate_media_url};
pub use transport::{
    ByteStream, FakeTransport, HttpBody, HttpRequest, HttpResponse, HttpTransport, RecordedRequest,
    ReqwestTransport, TransportError, is_safe_https_domain_url,
};
pub use types::{
    ApiError, AudioStream, Comment, OAuthToken, Playlist, PlaylistId, PlaylistKind, QueueEntry,
    QueueEntryId, StreamProtocol, StreamQuality, Track, TrackId, Transcoding, TransportErrorKind,
    User, UserId,
};
