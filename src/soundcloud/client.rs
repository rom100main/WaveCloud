use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use std::time::Duration;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::types::{
    ApiError, AudioStream, Comment, OAuthToken, Playlist, PlaylistId, PlaylistKind, StreamProtocol,
    StreamQuality, Track, TrackId, Transcoding, TransportErrorKind, User, UserId,
};

mod wire {
    use super::{
        Comment, Playlist, PlaylistId, PlaylistKind, StreamProtocol, StreamQuality, Track, TrackId,
        Transcoding, User, UserId,
    };
    use serde::Deserialize;

    fn optional_id<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<u64>, D::Error> {
        let value = Option::<serde_json::Value>::deserialize(deserializer)?;
        Ok(value.and_then(|value| {
            value
                .as_u64()
                .or_else(|| value.as_str().and_then(|id| id.parse().ok()))
        }))
    }

    fn partial_tracks<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<Track>, D::Error> {
        let values =
            Option::<Vec<serde_json::Value>>::deserialize(deserializer)?.unwrap_or_default();
        Ok(values
            .into_iter()
            .filter_map(|v| serde_json::from_value::<WireTrack>(v).ok().map(Track::from))
            .collect())
    }

    fn canonical_key(id: Option<u64>, urn: &str) -> String {
        id.map_or_else(|| urn.to_owned(), |id| id.to_string())
    }

    #[derive(Deserialize)]
    pub struct WireUser {
        #[serde(default, deserialize_with = "optional_id")]
        id: Option<u64>,
        #[serde(default)]
        urn: String,
        username: String,
        #[serde(default)]
        avatar_url: Option<String>,
        #[serde(default)]
        followers_count: Option<u64>,
        #[serde(default)]
        followings_count: Option<u64>,
        #[serde(default)]
        track_count: Option<u64>,
    }

    impl From<WireUser> for User {
        fn from(wire: WireUser) -> Self {
            Self {
                id: UserId::from(canonical_key(wire.id, &wire.urn)),
                username: wire.username,
                avatar_url: wire.avatar_url,
                followers_count: wire.followers_count,
                followings_count: wire.followings_count,
                track_count: wire.track_count,
            }
        }
    }

    #[derive(Deserialize)]
    struct WireMedia {
        #[serde(default)]
        transcodings: Vec<WireTranscoding>,
    }

    #[derive(Deserialize)]
    struct WireTranscoding {
        url: String,
        #[serde(default)]
        quality: String,
        format: WireStreamFormat,
    }

    #[derive(Deserialize)]
    struct WireStreamFormat {
        protocol: String,
        #[serde(default)]
        mime_type: String,
    }

    impl TryFrom<WireTranscoding> for Transcoding {
        type Error = ();

        fn try_from(wire: WireTranscoding) -> Result<Self, Self::Error> {
            let protocol = match wire.format.protocol.as_str() {
                "progressive" => StreamProtocol::Progressive,
                "hls" => StreamProtocol::Hls,
                _ => return Err(()),
            };
            let quality = if wire.quality == "hq" {
                StreamQuality::High
            } else {
                StreamQuality::Standard
            };
            Ok(Self {
                url: wire.url,
                quality,
                protocol,
                mime_type: wire.format.mime_type,
            })
        }
    }

    #[derive(Deserialize)]
    pub struct WireTrack {
        #[serde(default, deserialize_with = "optional_id")]
        id: Option<u64>,
        #[serde(default)]
        urn: String,
        title: String,
        user: WireUser,
        #[serde(default)]
        duration: Option<u64>,
        #[serde(default)]
        playback_count: Option<u64>,
        #[serde(default)]
        likes_count: Option<u64>,
        #[serde(default)]
        comment_count: Option<u64>,
        #[serde(default)]
        reposts_count: Option<u64>,
        #[serde(default)]
        description: Option<String>,
        #[serde(default)]
        genre: Option<String>,
        #[serde(default)]
        waveform_url: Option<String>,
        #[serde(default)]
        artwork_url: Option<String>,
        #[serde(default, rename = "track_authorization")]
        authorization: Option<String>,
        #[serde(default)]
        media: Option<WireMedia>,
    }

    impl From<WireTrack> for Track {
        fn from(wire: WireTrack) -> Self {
            let transcodings = wire.media.map_or_default(|m| {
                m.transcodings
                    .into_iter()
                    .filter_map(|t| Transcoding::try_from(t).ok())
                    .collect()
            });
            Self {
                id: TrackId::from(canonical_key(wire.id, &wire.urn)),
                numeric_id: wire.id,
                urn: wire.urn,
                title: wire.title,
                user: wire.user.into(),
                duration: wire.duration,
                playback_count: wire.playback_count,
                likes_count: wire.likes_count,
                comment_count: wire.comment_count,
                reposts_count: wire.reposts_count,
                description: wire.description,
                genre: wire.genre,
                waveform_url: wire.waveform_url,
                artwork_url: wire.artwork_url,
                authorization: wire.authorization,
                transcodings,
            }
        }
    }

    #[derive(Deserialize)]
    pub struct WirePlaylist {
        #[serde(default, deserialize_with = "optional_id")]
        id: Option<u64>,
        #[serde(default)]
        urn: String,
        title: String,
        #[serde(default)]
        artwork_url: Option<String>,
        #[serde(default)]
        calculated_artwork_url: Option<String>,
        #[serde(default)]
        user: Option<WireUser>,
        #[serde(default)]
        is_album: bool,
        #[serde(default)]
        kind: String,
        #[serde(default)]
        track_count: Option<u64>,
        #[serde(default, deserialize_with = "partial_tracks")]
        tracks: Vec<Track>,
    }

    impl From<WirePlaylist> for Playlist {
        fn from(wire: WirePlaylist) -> Self {
            let kind = if wire.kind == "system-playlist" {
                PlaylistKind::SystemPlaylist
            } else if wire.is_album {
                PlaylistKind::Album
            } else {
                PlaylistKind::Playlist
            };
            let key = if kind == PlaylistKind::SystemPlaylist && !wire.urn.is_empty() {
                wire.urn
            } else {
                canonical_key(wire.id, &wire.urn)
            };
            Self {
                id: PlaylistId::from(key),
                title: wire.title,
                artwork_url: wire.artwork_url,
                calculated_artwork_url: wire.calculated_artwork_url,
                user: wire.user.map(User::from),
                kind,
                track_count: wire.track_count,
                tracks: wire.tracks,
            }
        }
    }

    #[derive(Deserialize)]
    pub struct WireComment {
        #[serde(default, deserialize_with = "optional_id")]
        id: Option<u64>,
        body: String,
        user: WireUser,
        #[serde(default)]
        timestamp: Option<u64>,
    }

    impl From<WireComment> for Comment {
        fn from(wire: WireComment) -> Self {
            Self {
                id: wire.id,
                body: wire.body,
                user: wire.user.into(),
                timestamp: wire.timestamp,
            }
        }
    }
}

use wire::{WireComment, WirePlaylist, WireTrack, WireUser};

#[derive(Deserialize)]
#[serde(untagged)]
enum Collection<T> {
    Page {
        collection: Vec<T>,
        #[serde(default)]
        next_href: Option<String>,
    },
    Items(Vec<T>),
}

impl<T> Collection<T> {
    fn items(self) -> Vec<T> {
        match self {
            Self::Page { collection, .. } => collection,
            Self::Items(items) => items,
        }
    }
}

fn https_only_redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 5 {
            attempt.error("too many redirects")
        } else if attempt.url().scheme() != "https" {
            attempt.error("insecure redirect")
        } else {
            attempt.follow()
        }
    })
}

/// Returns the shared blocking HTTP client for API metadata requests.
///
/// # Errors
/// Returns [`ApiError::Network`] if TLS/client initialization fails.
pub fn http_client() -> Result<&'static reqwest::blocking::Client, ApiError> {
    static CLIENT: OnceLock<Result<reqwest::blocking::Client, ApiError>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::blocking::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(30))
                .redirect(https_only_redirect_policy())
                .build()
                .map_err(|_| ApiError::Network(TransportErrorKind::Tls))
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// Returns the shared blocking HTTP client for long-lived audio streams (no total timeout).
///
/// # Errors
/// Returns [`ApiError::Network`] if TLS/client initialization fails.
pub fn audio_http_client() -> Result<&'static reqwest::blocking::Client, ApiError> {
    static CLIENT: OnceLock<Result<reqwest::blocking::Client, ApiError>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::blocking::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .timeout(None)
                .redirect(https_only_redirect_policy())
                .build()
                .map_err(|_| ApiError::Network(TransportErrorKind::Tls))
        })
        .as_ref()
        .map_err(Clone::clone)
}

fn map_reqwest_error(error: &reqwest::Error) -> ApiError {
    if error.is_timeout() {
        ApiError::Network(TransportErrorKind::Timeout)
    } else if error.is_redirect() {
        ApiError::Network(TransportErrorKind::RedirectBlocked)
    } else if error.is_connect() {
        ApiError::Network(TransportErrorKind::Offline)
    } else {
        ApiError::Network(TransportErrorKind::Other)
    }
}

fn map_status_error(response: &reqwest::blocking::Response) -> ApiError {
    match response.status().as_u16() {
        401 => ApiError::Unauthorized,
        403 => ApiError::Forbidden,
        404 => ApiError::NotFound,
        429 => {
            let retry_after = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.parse::<u64>().ok())
                .map(Duration::from_secs);
            ApiError::RateLimited { retry_after }
        }
        code => ApiError::HttpStatus(code),
    }
}

fn with_oauth(
    request: reqwest::blocking::RequestBuilder,
    token: &OAuthToken,
) -> reqwest::blocking::RequestBuilder {
    request.header(
        reqwest::header::AUTHORIZATION,
        format!("OAuth {}", token.as_str()),
    )
}

fn api_url(segments: &[&str]) -> Result<reqwest::Url, ApiError> {
    let mut url =
        reqwest::Url::parse("https://api-v2.soundcloud.com").map_err(|_| ApiError::InvalidUrl)?;
    {
        let mut path = url.path_segments_mut().map_err(|()| ApiError::InvalidUrl)?;
        for segment in segments {
            path.push(segment);
        }
    }
    Ok(url)
}

/// Sends a request and maps HTTP/transport failures into [`ApiError`].
///
/// # Errors
/// Returns [`ApiError`] on network failure or non-2xx HTTP status.
pub fn send_checked(
    request: reqwest::blocking::RequestBuilder,
) -> Result<reqwest::blocking::Response, ApiError> {
    let response = request.send().map_err(|e| map_reqwest_error(&e))?;
    if !response.status().is_success() {
        return Err(map_status_error(&response));
    }
    Ok(response)
}

fn send_json<T: DeserializeOwned>(
    request: reqwest::blocking::RequestBuilder,
) -> Result<T, ApiError> {
    send_checked(request)?.json().map_err(|_| ApiError::Decode)
}

fn get<T: DeserializeOwned>(
    token: &OAuthToken,
    segments: &[&str],
    query: &[(&str, &str)],
) -> Result<T, ApiError> {
    let url = api_url(segments)?;
    send_json(with_oauth(http_client()?.get(url), token).query(query))
}

fn get_items<T: DeserializeOwned>(
    token: &OAuthToken,
    segments: &[&str],
    query: &[(&str, &str)],
) -> Result<Vec<T>, ApiError> {
    get::<Collection<T>>(token, segments, query).map(Collection::items)
}

fn take_field<T: DeserializeOwned>(item: &mut Value, key: &str) -> Option<T> {
    item.get_mut(key)
        .map(Value::take)
        .and_then(|value| serde_json::from_value(value).ok())
}

fn extract_tracks(items: Vec<Value>) -> Vec<Track> {
    items
        .into_iter()
        .filter_map(|mut item| take_field::<WireTrack>(&mut item, "track").map(Track::from))
        .collect()
}

fn safe_page_url(mut url: reqwest::Url) -> Result<reqwest::Url, ApiError> {
    if url.scheme() != "https"
        || url.host_str() != Some("api-v2.soundcloud.com")
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(ApiError::ProtocolViolation("invalid page URL"));
    }
    let pairs: Vec<_> = url
        .query_pairs()
        .filter(|(name, _)| name != "oauth_token")
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    url.set_query(None);
    if !pairs.is_empty() {
        url.query_pairs_mut().extend_pairs(pairs);
    }
    Ok(url)
}

fn all_pages<T: DeserializeOwned>(
    token: &OAuthToken,
    segments: &[&str],
    query: &[(&str, &str)],
) -> Result<Vec<T>, ApiError> {
    let mut result = Vec::new();
    visit_pages(token, segments, query, |page| {
        result.extend(page);
        true
    })?;
    Ok(result)
}

fn visit_pages<T: DeserializeOwned>(
    token: &OAuthToken,
    segments: &[&str],
    query: &[(&str, &str)],
    mut on_page: impl FnMut(Vec<T>) -> bool,
) -> Result<(), ApiError> {
    let mut first = api_url(segments)?;
    {
        let mut pairs = first.query_pairs_mut();
        for &(key, value) in query {
            pairs.append_pair(key, value);
        }
        pairs.append_pair("limit", "150");
    }
    let mut next = Some(first);
    let mut seen = HashSet::new();
    let client = http_client()?;
    while let Some(url) = next {
        let url = safe_page_url(url)?;
        if !seen.insert(url.clone()) {
            return Err(ApiError::ProtocolViolation("repeated page URL"));
        }
        match send_json::<Collection<T>>(with_oauth(client.get(url), token))? {
            Collection::Items(items) => {
                on_page(items);
                next = None;
            }
            Collection::Page {
                collection,
                next_href,
            } => {
                if !on_page(collection) {
                    break;
                }
                next = next_href
                    .map(|value| reqwest::Url::parse(&value))
                    .transpose()
                    .map_err(|_| ApiError::ProtocolViolation("invalid next_href"))?;
            }
        }
    }
    Ok(())
}

/// Fetches the signed-in user profile.
///
/// # Errors
/// Returns [`ApiError`] on transport, auth, or decode failure.
pub fn me(token: &OAuthToken) -> Result<User, ApiError> {
    get::<WireUser>(token, &["me"], &[]).map(User::from)
}

/// Searches `SoundCloud` tracks.
///
/// # Errors
/// Returns [`ApiError`] on transport, auth, or decode failure.
pub fn search(token: &OAuthToken, query: &str) -> Result<Vec<Track>, ApiError> {
    get_items::<WireTrack>(
        token,
        &["search", "tracks"],
        &[
            ("q", query),
            ("limit", "50"),
            ("linked_partitioning", "true"),
        ],
    )
    .map(|items| items.into_iter().map(Track::from).collect())
}

/// Searches `SoundCloud` users.
///
/// # Errors
/// Returns [`ApiError`] on transport, auth, or decode failure.
pub fn search_users(token: &OAuthToken, query: &str) -> Result<Vec<User>, ApiError> {
    get_items::<WireUser>(
        token,
        &["search", "users"],
        &[("q", query), ("limit", "50")],
    )
    .map(|items| items.into_iter().map(User::from).collect())
}

/// Searches `SoundCloud` playlists.
///
/// # Errors
/// Returns [`ApiError`] on transport, auth, or decode failure.
pub fn search_playlists(token: &OAuthToken, query: &str) -> Result<Vec<Playlist>, ApiError> {
    get_items::<WirePlaylist>(
        token,
        &["search", "playlists"],
        &[("q", query), ("limit", "50")],
    )
    .map(|items| items.into_iter().map(Playlist::from).collect())
}

/// Fetches the user's library playlists, albums, and stations.
///
/// # Errors
/// Returns [`ApiError`] on transport, auth, or decode failure.
pub fn playlists(token: &OAuthToken) -> Result<Vec<Playlist>, ApiError> {
    let values: Vec<Value> = all_pages(token, &["me", "library", "all"], &[])?;
    Ok(values
        .into_iter()
        .filter_map(|mut item| {
            take_field::<WirePlaylist>(&mut item, "playlist")
                .or_else(|| take_field::<WirePlaylist>(&mut item, "system_playlist"))
                .map(Playlist::from)
        })
        .collect())
}

fn hydrate_playlist_tracks(ids: &[String], loaded_tracks: Vec<Track>) -> Vec<Track> {
    let mut loaded = HashMap::new();
    for track in loaded_tracks {
        if let Some(id) = track.numeric_id {
            loaded.insert(id.to_string(), track.clone());
        }
        if let Some(numeric) = track.urn.strip_prefix("soundcloud:tracks:") {
            loaded.insert(numeric.to_owned(), track.clone());
        }
        loaded.insert(track.id.as_str().to_owned(), track);
    }
    ids.iter()
        .filter_map(|id| loaded.get(id).cloned())
        .collect()
}

/// Fetches a playlist and hydrates any partial track stubs in batches of 50.
///
/// # Errors
/// Returns [`ApiError`] on transport, auth, or decode failure.
pub fn playlist(token: &OAuthToken, id: &PlaylistId) -> Result<Playlist, ApiError> {
    let id_str = id.as_str();
    let segments = if id_str.starts_with("soundcloud:system-playlists:") {
        ["system-playlists", id_str]
    } else {
        ["playlists", id_str]
    };
    let data: Value = get(token, &segments, &[])?;
    let ids: Vec<String> = data
        .get("tracks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| v.get("id").and_then(Value::as_u64).map(|id| id.to_string()))
        .collect();
    let wire: WirePlaylist = serde_json::from_value(data).map_err(|_| ApiError::Decode)?;
    let mut playlist = Playlist::from(wire);
    if ids.len() > playlist.tracks.len() {
        let mut hydrated = Vec::new();
        for chunk in ids.chunks(50) {
            let tracks: Vec<WireTrack> = get(token, &["tracks"], &[("ids", &chunk.join(","))])?;
            hydrated.extend(tracks.into_iter().map(Track::from));
        }
        playlist.tracks = hydrate_playlist_tracks(&ids, hydrated);
    }
    Ok(playlist)
}

/// Fetches the user's home feed tracks.
///
/// # Errors
/// Returns [`ApiError`] on transport, auth, or decode failure.
pub fn feed(token: &OAuthToken) -> Result<Vec<Track>, ApiError> {
    Ok(extract_tracks(get_items(
        token,
        &["stream"],
        &[("limit", "50")],
    )?))
}

/// Fetches the user's listening history.
///
/// # Errors
/// Returns [`ApiError`] on transport, auth, or decode failure.
pub fn history(token: &OAuthToken) -> Result<Vec<Track>, ApiError> {
    Ok(extract_tracks(all_pages(
        token,
        &["me", "play-history", "tracks"],
        &[],
    )?))
}

/// Streams pages of favorited tracks until `on_page` returns `false`.
///
/// # Errors
/// Returns [`ApiError`] on transport, auth, or decode failure.
pub fn favorites_pages(
    token: &OAuthToken,
    user_id: &UserId,
    mut on_page: impl FnMut(Vec<Track>) -> bool,
) -> Result<(), ApiError> {
    visit_pages(
        token,
        &["users", user_id.as_str(), "track_likes"],
        &[],
        |page: Vec<Value>| on_page(extract_tracks(page)),
    )
}

/// Fetches followed artists.
///
/// # Errors
/// Returns [`ApiError`] on transport, auth, or decode failure.
pub fn following(token: &OAuthToken, user_id: &UserId) -> Result<Vec<User>, ApiError> {
    all_pages::<WireUser>(token, &["users", user_id.as_str(), "followings"], &[])
        .map(|items| items.into_iter().map(User::from).collect())
}

/// Fetches playlists/albums published by an artist.
///
/// # Errors
/// Returns [`ApiError`] on transport, auth, or decode failure.
pub fn artist_playlists(token: &OAuthToken, user_id: &UserId) -> Result<Vec<Playlist>, ApiError> {
    all_pages::<WirePlaylist>(token, &["users", user_id.as_str(), "playlists"], &[])
        .map(|items| items.into_iter().map(Playlist::from).collect())
}

/// Fetches an artist's combined stream or reposts.
///
/// # Errors
/// Returns [`ApiError`] on transport, auth, or decode failure.
pub fn artist_stream(
    token: &OAuthToken,
    user_id: &UserId,
    reposts_only: bool,
) -> Result<(Vec<Track>, Vec<Playlist>), ApiError> {
    let data: Vec<Value> = all_pages(token, &["stream", "users", user_id.as_str()], &[])?;
    let mut tracks = Vec::new();
    let mut playlists = Vec::new();
    for mut item in data {
        if reposts_only
            && !item
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(|kind| kind.ends_with("-repost"))
        {
            continue;
        }
        if let Some(track) = take_field::<WireTrack>(&mut item, "track").map(Track::from) {
            tracks.push(track);
        }
        if let Some(playlist) =
            take_field::<WirePlaylist>(&mut item, "playlist").map(Playlist::from)
        {
            playlists.push(playlist);
        }
    }
    Ok((tracks, playlists))
}

/// Fetches tracks uploaded by an artist.
///
/// # Errors
/// Returns [`ApiError`] on transport, auth, or decode failure.
pub fn artist_tracks(token: &OAuthToken, user_id: &UserId) -> Result<Vec<Track>, ApiError> {
    all_pages::<WireTrack>(token, &["users", user_id.as_str(), "tracks"], &[])
        .map(|items| items.into_iter().map(Track::from).collect())
}

/// Fetches timed comments for a track.
///
/// # Errors
/// Returns [`ApiError`] on transport, auth, or decode failure.
pub fn comments(token: &OAuthToken, track_id: &TrackId) -> Result<Vec<Comment>, ApiError> {
    all_pages::<WireComment>(
        token,
        &["tracks", track_id.as_str(), "comments"],
        &[
            ("client_id", "D7YkmhAjzaV0qsA9e71yKXufTMyJAX2Q"),
            ("filter_replies", "0"),
            ("threaded", "1"),
        ],
    )
    .map(|items| items.into_iter().map(Comment::from).collect())
}

/// Records a play event in `SoundCloud` listening history.
///
/// # Errors
/// Returns [`ApiError`] on transport or auth failure.
pub fn record_play(token: &OAuthToken, track: &Track) -> Result<(), ApiError> {
    let urn = track.urn_or_synthetic();
    let request = with_oauth(
        http_client()?.post(api_url(&["me", "play-history"])?),
        token,
    )
    .json(&serde_json::json!({"track_urn": urn}));
    send_checked(request).map(|_| ())
}

fn transcoding_priority(t: &Transcoding) -> Option<u8> {
    let hq = t.quality == StreamQuality::High;
    let mime = t.mime_type.to_ascii_lowercase();
    if mime.contains("opus") {
        return None;
    }
    match t.protocol {
        StreamProtocol::Progressive => Some(u8::from(!hq)),
        StreamProtocol::Hls if mime.contains("mp4") || mime.contains("aac") => {
            Some(if hq { 2 } else { 3 })
        }
        StreamProtocol::Hls if mime.contains("mpeg") || mime.contains("mp3") => {
            Some(if hq { 4 } else { 5 })
        }
        StreamProtocol::Hls if mime.contains("ogg") => Some(6),
        StreamProtocol::Hls => Some(7),
    }
}

/// Returns playable transcoding candidates ranked by preference.
///
/// # Errors
/// Returns [`ApiError::NoPlayableStream`] when no supported transcoding exists.
pub fn stream_candidates(track: &Track) -> Result<Vec<&Transcoding>, ApiError> {
    let mut ranked: Vec<_> = track
        .transcodings
        .iter()
        .filter_map(|t| transcoding_priority(t).map(|p| (p, t)))
        .collect();
    if ranked.is_empty() {
        return Err(ApiError::NoPlayableStream);
    }
    ranked.sort_by_key(|(p, _)| *p);
    Ok(ranked.into_iter().map(|(_, t)| t).collect())
}

/// Resolves a transcoding descriptor to a signed HTTPS audio stream URL.
///
/// # Errors
/// Returns [`ApiError`] on invalid host, transport/auth failure, or decode error.
pub fn resolve_transcoding(
    token: &OAuthToken,
    track: &Track,
    candidate: &Transcoding,
) -> Result<AudioStream, ApiError> {
    #[derive(Deserialize)]
    struct Audio {
        url: String,
    }

    let url =
        safe_page_url(reqwest::Url::parse(&candidate.url).map_err(|_| ApiError::InvalidUrl)?)?;
    let has_track_auth = url
        .query_pairs()
        .any(|(name, _)| name == "track_authorization");
    let mut request = with_oauth(http_client()?.get(url), token);
    if !has_track_auth
        && let Some(auth) = track
            .authorization
            .as_deref()
            .filter(|value| !value.is_empty())
    {
        request = request.query(&[("track_authorization", auth)]);
    }
    let audio: Audio = send_json(request)?;
    let url = reqwest::Url::parse(&audio.url).map_err(|_| ApiError::InvalidUrl)?;
    if url.scheme() != "https" {
        return Err(ApiError::InvalidUrl);
    }
    Ok(AudioStream {
        url: audio.url,
        protocol: candidate.protocol,
        mime_type: candidate.mime_type.clone(),
    })
}

/// Fetches waveform sample peaks for a track.
///
/// # Errors
/// Returns [`ApiError`] if the waveform URL is missing, invalid, or fails to fetch.
pub fn waveform(track: &Track) -> Result<Vec<u32>, ApiError> {
    #[derive(Deserialize)]
    struct Waveform {
        samples: Vec<u32>,
    }

    let url = track.waveform_url.as_deref().ok_or(ApiError::NotFound)?;
    let mut url = reqwest::Url::parse(url).map_err(|_| ApiError::InvalidUrl)?;
    if url.scheme() != "https" || url.host_str().is_none_or(|host| host != "wave.sndcdn.com") {
        return Err(ApiError::ProtocolViolation("invalid waveform host"));
    }
    let path = url.path().to_owned();
    if let Some((base, ext)) = path.rsplit_once('.')
        && ext.eq_ignore_ascii_case("png")
    {
        url.set_path(&format!("{base}.json"));
    }
    Ok(send_json::<Waveform>(http_client()?.get(url))?.samples)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_current_soundcloud_track_without_legacy_ids() {
        let parsed: Result<WireTrack, _> = serde_json::from_str(
            r#"{
            "urn":"soundcloud:tracks:1234", "title":"A track", "duration":40000,
            "likes_count":271, "user":{"urn":"soundcloud:users:12345", "username":"An artist"}
        }"#,
        );
        assert!(parsed.is_ok());
        if let Ok(wire) = parsed {
            let track = Track::from(wire);
            assert_eq!(track.id.as_str(), "soundcloud:tracks:1234");
            assert_eq!(track.user.id.as_str(), "soundcloud:users:12345");
            assert_eq!(track.likes_count, Some(271));
        }
    }

    #[test]
    fn parses_paginated_and_legacy_collections() {
        let first_key = |json: &str| {
            serde_json::from_str::<Collection<WirePlaylist>>(json)
                .ok()
                .and_then(|c| c.items().into_iter().next())
                .map(|p| Playlist::from(p).id)
        };
        assert_eq!(
            first_key(
                r#"{"collection":[{"urn":"soundcloud:playlists:12","title":"Mix"}],"next_href":null}"#
            )
            .as_ref()
            .map(PlaylistId::as_str),
            Some("soundcloud:playlists:12")
        );
        assert_eq!(
            first_key(r#"[{"id":23,"title":"Mix"}]"#)
                .as_ref()
                .map(PlaylistId::as_str),
            Some("23")
        );
    }

    #[test]
    fn page_urls_keep_credentials_on_soundcloud() {
        let cleaned = reqwest::Url::parse(
            "https://api-v2.soundcloud.com/me/library/all?cursor=next&oauth_token=old",
        )
        .ok()
        .and_then(|url| safe_page_url(url).ok());
        assert_eq!(
            cleaned.as_ref().and_then(reqwest::Url::query),
            Some("cursor=next")
        );
        for url in [
            "https://example.com/steal",
            "http://api-v2.soundcloud.com/me",
            "https://api-v2.soundcloud.com.evil.test/me",
        ] {
            assert!(reqwest::Url::parse(url).is_ok_and(|u| safe_page_url(u).is_err()));
        }
    }

    #[test]
    fn playlist_partial_tracks_do_not_break_metadata() {
        let playlist: Result<WirePlaylist, _> =
            serde_json::from_str(r#"{"id":"23","title":"Mix","tracks":[{"id":1}]}"#);
        assert!(playlist.is_ok());
        if let Ok(wire) = playlist {
            let playlist = Playlist::from(wire);
            assert_eq!(playlist.id.as_str(), "23");
            assert!(playlist.tracks.is_empty());
        }
    }

    #[test]
    fn transcodings_prefer_progressive_then_aac_hls() {
        let parsed: Result<WireTrack, _> = serde_json::from_str(
            r#"{"urn":"soundcloud:tracks:99","title":"Demo","track_authorization":"auth-token",
                "user":{"urn":"soundcloud:users:1","username":"Artist"},
                "media":{"transcodings":[
                    {"url":"https://api-v2.soundcloud.com/media/hls-mp3","quality":"sq","format":{"protocol":"hls","mime_type":"audio/mpeg"}},
                    {"url":"https://api-v2.soundcloud.com/media/hls-opus","quality":"sq","format":{"protocol":"hls","mime_type":"audio/ogg; codecs=\"opus\""}},
                    {"url":"https://api-v2.soundcloud.com/media/hls-aac","quality":"sq","format":{"protocol":"hls","mime_type":"audio/mp4; codecs=\"mp4a.40.2\""}},
                    {"url":"https://api-v2.soundcloud.com/media/prog","quality":"sq","format":{"protocol":"progressive","mime_type":"audio/mpeg"}}
                ]}}"#,
        );
        assert!(parsed.is_ok());
        if let Ok(wire) = parsed {
            let track = Track::from(wire);
            assert_eq!(track.authorization.as_deref(), Some("auth-token"));
            let urls: Vec<&str> = stream_candidates(&track)
                .map_or_default(|list| list.into_iter().map(|c| c.url.as_str()).collect());
            assert_eq!(
                urls,
                [
                    "https://api-v2.soundcloud.com/media/prog",
                    "https://api-v2.soundcloud.com/media/hls-aac",
                    "https://api-v2.soundcloud.com/media/hls-mp3",
                ]
            );
        }
    }

    #[test]
    fn hydrates_urn_only_playlist_tracks_by_numeric_stub_id() {
        let parsed: Result<WireTrack, _> = serde_json::from_str(
            r#"{"urn":"soundcloud:tracks:42","title":"URN Track","user":{"urn":"soundcloud:users:1","username":"Artist"}}"#,
        );
        assert!(parsed.is_ok());
        if let Ok(wire) = parsed {
            let hydrated = hydrate_playlist_tracks(&["42".into()], vec![Track::from(wire)]);
            assert_eq!(hydrated.len(), 1);
            assert_eq!(
                hydrated.first().map(|item| item.title.as_str()),
                Some("URN Track")
            );
        }
    }
}
