use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Deserializer};

macro_rules! id_newtype {
    ($name:ident) => {
        #[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
        pub struct $name(Arc<str>);

        impl $name {
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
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
    ProtocolViolation(&'static str),
    Decode,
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

    #[must_use]
    pub fn from_reqwest(error: &reqwest::Error) -> Self {
        let kind = if error.is_timeout() {
            TransportErrorKind::Timeout
        } else if error.is_connect() {
            TransportErrorKind::Offline
        } else if error.is_redirect() {
            TransportErrorKind::RedirectBlocked
        } else {
            TransportErrorKind::Other
        };
        Self::Network(kind)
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
            Self::ProtocolViolation(reason) => {
                write!(f, "Unexpected SoundCloud response: {reason}")
            }
            Self::Decode => f.write_str("Couldn’t read the SoundCloud response."),
            Self::NoPlayableStream => f.write_str("This track has no supported stream."),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlaylistKind {
    #[default]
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

fn deserialize_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct RawId {
    numeric: Option<u64>,
    text: Option<String>,
}

fn deserialize_raw_id<'de, D: Deserializer<'de>>(deserializer: D) -> Result<RawId, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(match value {
        Some(serde_json::Value::Number(num)) => RawId {
            numeric: num.as_u64(),
            text: None,
        },
        Some(serde_json::Value::String(raw)) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                RawId::default()
            } else if let Ok(num) = trimmed.parse::<u64>() {
                RawId {
                    numeric: Some(num),
                    text: None,
                }
            } else {
                RawId {
                    numeric: None,
                    text: Some(trimmed.to_owned()),
                }
            }
        }
        _ => RawId::default(),
    })
}

fn deserialize_optional_u64_id<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<u64>, D::Error> {
    Ok(deserialize_raw_id(deserializer)?.numeric)
}

fn deserialize_tracks<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Track>, D::Error> {
    let values = Option::<Vec<serde_json::Value>>::deserialize(deserializer)?.unwrap_or_default();
    Ok(values
        .into_iter()
        .filter_map(|value| serde_json::from_value(value).ok())
        .collect())
}

fn canonical_key(raw_id: &RawId, urn: Option<&str>) -> String {
    if let Some(num) = raw_id.numeric {
        return num.to_string();
    }
    urn.map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| raw_id.text.clone())
        .unwrap_or_default()
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct User {
    #[serde(skip)]
    pub id: UserId,
    #[serde(default, rename = "id", deserialize_with = "deserialize_raw_id")]
    raw_id: RawId,
    #[serde(default)]
    urn: Option<String>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub username: String,
    #[serde(default)]
    pub avatar_url: Option<String>,
    #[serde(default)]
    pub followers_count: Option<u64>,
    #[serde(default)]
    pub followings_count: Option<u64>,
    #[serde(default)]
    pub track_count: Option<u64>,
}

impl User {
    pub(crate) fn normalize(&mut self) {
        if self.id.as_str().is_empty() {
            self.id = UserId::from(canonical_key(&self.raw_id, self.urn.as_deref()));
        }
    }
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
        !self.mime_type.to_ascii_lowercase().contains("opus")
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

fn deserialize_transcodings<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<Transcoding>, D::Error> {
    #[derive(Deserialize)]
    struct RawFormat {
        #[serde(default)]
        protocol: String,
        #[serde(default)]
        mime_type: String,
    }
    #[derive(Deserialize)]
    struct RawTranscoding {
        url: String,
        format: RawFormat,
        #[serde(default)]
        quality: Option<String>,
    }
    #[derive(Deserialize)]
    struct RawMedia {
        #[serde(default)]
        transcodings: Vec<RawTranscoding>,
    }

    let Some(media) = Option::<RawMedia>::deserialize(deserializer)? else {
        return Ok(Vec::new());
    };
    Ok(media
        .transcodings
        .into_iter()
        .filter_map(|raw| {
            let protocol = match raw.format.protocol.as_str() {
                "progressive" => StreamProtocol::Progressive,
                "hls" => StreamProtocol::Hls,
                _ => return None,
            };
            let quality = match raw.quality.as_deref() {
                Some("hq") => StreamQuality::High,
                _ => StreamQuality::Standard,
            };
            Some(Transcoding {
                url: raw.url,
                protocol,
                mime_type: raw.format.mime_type,
                quality,
            })
        })
        .collect())
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Track {
    #[serde(skip)]
    pub id: TrackId,
    #[serde(default, rename = "id", deserialize_with = "deserialize_raw_id")]
    raw_id: RawId,
    #[serde(skip)]
    pub numeric_id: Option<u64>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub urn: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub title: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub user: User,
    #[serde(default)]
    pub duration: Option<u64>,
    #[serde(default)]
    pub playback_count: Option<u64>,
    #[serde(default)]
    pub likes_count: Option<u64>,
    #[serde(default)]
    pub comment_count: Option<u64>,
    #[serde(default)]
    pub reposts_count: Option<u64>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub genre: Option<String>,
    #[serde(default)]
    pub waveform_url: Option<String>,
    #[serde(default)]
    pub artwork_url: Option<String>,
    #[serde(default, rename = "track_authorization")]
    pub authorization: Option<String>,
    #[serde(
        default,
        rename = "media",
        deserialize_with = "deserialize_transcodings"
    )]
    pub transcodings: Vec<Transcoding>,
}

impl Track {
    pub(crate) fn normalize(&mut self) {
        self.user.normalize();
        if self.numeric_id.is_none() {
            self.numeric_id = self.raw_id.numeric;
        }
        if self.id.as_str().is_empty() {
            let urn = (!self.urn.is_empty()).then_some(self.urn.as_str());
            self.id = TrackId::from(canonical_key(&self.raw_id, urn));
        }
    }

    pub(crate) const fn is_stub(&self) -> bool {
        self.title.is_empty() && self.transcodings.is_empty()
    }

    pub(crate) const fn missing_id(&self) -> Option<u64> {
        if self.is_stub() {
            self.numeric_id
        } else {
            None
        }
    }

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

#[derive(Clone, Debug, Deserialize)]
pub struct Playlist {
    #[serde(skip)]
    pub id: PlaylistId,
    #[serde(default, rename = "id", deserialize_with = "deserialize_raw_id")]
    raw_id: RawId,
    #[serde(default)]
    urn: Option<String>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub title: String,
    #[serde(default)]
    pub artwork_url: Option<String>,
    #[serde(default)]
    pub calculated_artwork_url: Option<String>,
    #[serde(default)]
    pub user: Option<User>,
    #[serde(default)]
    is_album: Option<bool>,
    #[serde(default, rename = "kind")]
    pub(crate) raw_kind: Option<String>,
    #[serde(skip)]
    pub kind: PlaylistKind,
    #[serde(default)]
    pub track_count: Option<u64>,
    #[serde(default, deserialize_with = "deserialize_tracks")]
    pub tracks: Vec<Track>,
}

impl Playlist {
    pub(crate) fn normalize(&mut self) {
        self.kind = if self.raw_kind.as_deref() == Some("system-playlist") {
            PlaylistKind::SystemPlaylist
        } else if self.is_album.unwrap_or(false) {
            PlaylistKind::Album
        } else {
            PlaylistKind::Playlist
        };
        if self.id.as_str().is_empty() {
            let key = if matches!(self.kind, PlaylistKind::SystemPlaylist) {
                self.urn
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(ToOwned::to_owned)
                    .or_else(|| self.raw_id.text.clone())
                    .unwrap_or_else(|| canonical_key(&self.raw_id, self.urn.as_deref()))
            } else {
                canonical_key(&self.raw_id, self.urn.as_deref())
            };
            self.id = PlaylistId::from(key);
        }
        if let Some(user) = &mut self.user {
            user.normalize();
        }
        for track in &mut self.tracks {
            track.normalize();
        }
    }

    #[must_use]
    pub const fn is_album(&self) -> bool {
        matches!(self.kind, PlaylistKind::Album)
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Comment {
    #[serde(default, deserialize_with = "deserialize_optional_u64_id")]
    pub id: Option<u64>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub body: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub user: User,
    #[serde(default)]
    pub timestamp: Option<u64>,
}

impl Comment {
    pub(crate) fn normalize(&mut self) {
        self.user.normalize();
    }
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

    #[test]
    fn deserializes_urn_only_track_and_partial_playlist_stubs() {
        let mut track: Track = serde_json::from_str(
            r#"{"urn":"soundcloud:tracks:42","title":"Sky","user":{"urn":"soundcloud:users:9","username":"aria"},"media":{"transcodings":[{"url":"https://api-v2.soundcloud.com/m","format":{"protocol":"hls","mime_type":"audio/mp4"},"quality":"hq"}]}}"#,
        )
        .unwrap_or_else(|_| std::process::abort());
        track.normalize();
        assert_eq!(track.id.as_str(), "soundcloud:tracks:42");
        assert_eq!(track.hydration_numeric_id(), Some(42));
        assert_eq!(track.user.id.as_str(), "soundcloud:users:9");
        assert_eq!(track.transcodings.len(), 1);

        let mut playlist: Playlist = serde_json::from_str(
            r#"{"id":10,"title":"Mix","is_album":true,"tracks":[{"id":99},{"id":100,"title":"Full","user":{"username":"u"}}]}"#,
        )
        .unwrap_or_else(|_| std::process::abort());
        playlist.normalize();
        assert!(playlist.is_album());
        assert_eq!(
            playlist.tracks.first().and_then(Track::missing_id),
            Some(99)
        );
        assert_eq!(playlist.tracks.get(1).and_then(Track::missing_id), None);

        let mut system_playlist: Playlist = serde_json::from_str(
            r#"{"id":"soundcloud:system-playlists:personalized-tracks::1","urn":"soundcloud:system-playlists:personalized-tracks::1","kind":"system-playlist","title":null,"tracks":null}"#,
        )
        .unwrap_or_else(|_| std::process::abort());
        system_playlist.normalize();
        assert_eq!(system_playlist.kind, PlaylistKind::SystemPlaylist);
        assert_eq!(
            system_playlist.id.as_str(),
            "soundcloud:system-playlists:personalized-tracks::1"
        );
        assert!(system_playlist.tracks.is_empty());

        let mut string_id_playlist: Playlist = serde_json::from_str(
            r#"{"id":"23","title":"String ID","user":{"id":"77","username":null}}"#,
        )
        .unwrap_or_else(|_| std::process::abort());
        string_id_playlist.normalize();
        assert_eq!(string_id_playlist.id.as_str(), "23");
        assert_eq!(
            string_id_playlist.user.as_ref().map(|u| u.id.as_str()),
            Some("77")
        );
    }
}
