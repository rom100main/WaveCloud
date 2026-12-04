use std::fmt;
use std::sync::Arc;
use std::time::Duration;

macro_rules! id_newtype {
    ($name:ident) => {
        #[derive(Clone, Debug, PartialEq, Eq, Hash)]
        pub struct $name(Arc<str>);

        impl $name {
            #[must_use]
            pub fn new(value: impl Into<Arc<str>>) -> Self {
                Self(value.into())
            }

            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }

            #[must_use]
            pub fn is_empty(&self) -> bool {
                self.0.is_empty()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl From<String> for $name {
            fn from(value: String) -> Self {
                Self(Arc::from(value))
            }
        }

        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                Self(Arc::from(value))
            }
        }
    };
}

id_newtype!(TrackId);
id_newtype!(PlaylistId);
id_newtype!(UserId);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct QueueEntryId(pub u64);

#[derive(Clone, PartialEq, Eq)]
pub struct OAuthToken(Arc<str>);

impl OAuthToken {
    #[must_use]
    pub fn new(value: impl Into<Arc<str>>) -> Self {
        Self(value.into())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for OAuthToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("OAuthToken([REDACTED])")
    }
}

impl From<String> for OAuthToken {
    fn from(value: String) -> Self {
        Self(Arc::from(value))
    }
}

impl From<&str> for OAuthToken {
    fn from(value: &str) -> Self {
        Self(Arc::from(value))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransportErrorKind {
    Offline,
    Timeout,
    Tls,
    RedirectBlocked,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApiError {
    Unauthorized,
    Forbidden,
    NotFound,
    RateLimited { retry_after: Option<Duration> },
    HttpStatus(u16),
    Network(TransportErrorKind),
    InvalidUrl,
    ProtocolViolation(&'static str),
    Decode,
    Cancelled,
    NoPlayableStream,
}

impl ApiError {
    #[must_use]
    pub const fn is_candidate_fallback_eligible(&self) -> bool {
        matches!(self, Self::NotFound | Self::Forbidden)
    }

    #[must_use]
    pub const fn requires_reauth(&self) -> bool {
        matches!(self, Self::Unauthorized)
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unauthorized => {
                f.write_str("Your SoundCloud session expired. Sign in again to continue.")
            }
            Self::Forbidden => f.write_str("SoundCloud denied access to this item (403)."),
            Self::NotFound => f.write_str("SoundCloud couldn’t find this item (404)."),
            Self::RateLimited { .. } => {
                f.write_str("SoundCloud rate-limited the request. Try again in a moment.")
            }
            Self::HttpStatus(code) => write!(f, "SoundCloud returned HTTP {code}."),
            Self::Network(TransportErrorKind::Timeout) => {
                f.write_str("SoundCloud timed out. Check your connection and try again.")
            }
            Self::Network(_) => {
                f.write_str("Couldn’t reach SoundCloud. Check your internet connection.")
            }
            Self::InvalidUrl => f.write_str("SoundCloud returned an invalid URL."),
            Self::ProtocolViolation(reason) => {
                write!(f, "Unexpected SoundCloud response: {reason}")
            }
            Self::Decode => f.write_str("Couldn’t read the SoundCloud response."),
            Self::Cancelled => f.write_str("Request cancelled."),
            Self::NoPlayableStream => f.write_str("This track has no supported stream."),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaylistKind {
    Playlist,
    Album,
    SystemPlaylist,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamProtocol {
    Progressive,
    Hls,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamQuality {
    Standard,
    High,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct User {
    pub id: UserId,
    pub username: String,
    pub avatar_url: Option<String>,
    pub followers_count: Option<u64>,
    pub followings_count: Option<u64>,
    pub track_count: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct Transcoding {
    pub url: String,
    pub quality: StreamQuality,
    pub protocol: StreamProtocol,
    pub mime_type: String,
}

impl Transcoding {
    #[must_use]
    pub fn is_supported(&self) -> bool {
        let mime = self.mime_type.to_ascii_lowercase();
        !mime.contains("opus")
    }

    #[must_use]
    pub fn priority_key(&self) -> (u8, u8, u8) {
        let proto = match self.protocol {
            StreamProtocol::Progressive => 0,
            StreamProtocol::Hls => 1,
        };
        let mime = self.mime_type.to_ascii_lowercase();
        let codec = if mime.contains("mp4") || mime.contains("aac") {
            0
        } else if mime.contains("mpeg") || mime.contains("mp3") {
            1
        } else {
            2
        };
        let quality = match self.quality {
            StreamQuality::High => 0,
            StreamQuality::Standard => 1,
        };
        (proto, codec, quality)
    }
}

#[derive(Clone, Debug)]
pub struct Track {
    pub id: TrackId,
    pub numeric_id: Option<u64>,
    pub urn: String,
    pub title: String,
    pub user: User,
    pub duration: Option<u64>,
    pub playback_count: Option<u64>,
    pub likes_count: Option<u64>,
    pub comment_count: Option<u64>,
    pub reposts_count: Option<u64>,
    pub description: Option<String>,
    pub genre: Option<String>,
    pub waveform_url: Option<String>,
    pub artwork_url: Option<String>,
    pub authorization: Option<String>,
    pub transcodings: Vec<Transcoding>,
}

impl Track {
    #[must_use]
    pub fn urn_or_synthetic(&self) -> String {
        if self.urn.is_empty() {
            format!("soundcloud:tracks:{}", self.id)
        } else {
            self.urn.clone()
        }
    }

    #[must_use]
    pub fn hydration_numeric_id(&self) -> Option<u64> {
        self.numeric_id.or_else(|| {
            self.urn
                .strip_prefix("soundcloud:tracks:")
                .and_then(|tail| tail.parse::<u64>().ok())
        })
    }
}

#[derive(Clone, Debug)]
pub struct Playlist {
    pub id: PlaylistId,
    pub title: String,
    pub artwork_url: Option<String>,
    pub calculated_artwork_url: Option<String>,
    pub user: Option<User>,
    pub kind: PlaylistKind,
    pub track_count: Option<u64>,
    pub tracks: Vec<Track>,
}

impl Playlist {
    #[must_use]
    pub const fn is_album(&self) -> bool {
        matches!(self.kind, PlaylistKind::Album)
    }

    #[must_use]
    pub const fn is_system_playlist(&self) -> bool {
        matches!(self.kind, PlaylistKind::SystemPlaylist)
    }
}

#[derive(Clone, Debug)]
pub struct Comment {
    pub id: Option<u64>,
    pub body: String,
    pub user: User,
    pub timestamp: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioStream {
    pub url: String,
    pub protocol: StreamProtocol,
    pub mime_type: String,
}

#[derive(Clone, Debug)]
pub struct QueueEntry {
    pub id: QueueEntryId,
    pub track: Track,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oauth_token_debug_is_redacted() {
        let token = OAuthToken::from("super-secret-oauth-value".to_owned());
        let formatted = format!("{token:?}");
        assert_eq!(formatted, "OAuthToken([REDACTED])");
        assert!(!formatted.contains("super-secret"));
    }
}
