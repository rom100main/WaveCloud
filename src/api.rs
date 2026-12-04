use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::sync::OnceLock;
use std::time::Duration;

fn optional_id<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<u64>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value.and_then(|value| {
        value
            .as_u64()
            .or_else(|| value.as_str().and_then(|id| id.parse().ok()))
    }))
}

#[derive(Clone, Debug, Deserialize)]
pub struct User {
    #[serde(default, deserialize_with = "optional_id")]
    pub id: Option<u64>,
    #[serde(default)]
    pub urn: String,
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

#[derive(Clone, Debug, Deserialize)]
pub struct Track {
    #[serde(default, deserialize_with = "optional_id")]
    pub id: Option<u64>,
    #[serde(default)]
    pub urn: String,
    pub title: String,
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
    #[serde(default)]
    pub media: Option<Media>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Playlist {
    #[serde(default, deserialize_with = "optional_id")]
    pub id: Option<u64>,
    #[serde(default)]
    pub urn: String,
    pub title: String,
    #[serde(default)]
    pub artwork_url: Option<String>,
    #[serde(default)]
    pub calculated_artwork_url: Option<String>,
    #[serde(default)]
    pub user: Option<User>,
    #[serde(default)]
    pub is_album: bool,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub track_count: Option<u64>,
    #[serde(default, deserialize_with = "partial_tracks")]
    pub tracks: Vec<Track>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Media {
    #[serde(default)]
    pub transcodings: Vec<Transcoding>,
}
#[derive(Clone, Debug, Deserialize)]
pub struct Transcoding {
    pub url: String,
    #[serde(default)]
    pub quality: String,
    pub format: StreamFormat,
}
#[derive(Clone, Debug, Deserialize)]
pub struct StreamFormat {
    pub protocol: String,
    #[serde(default)]
    pub mime_type: String,
}

#[derive(Clone, Debug)]
pub struct AudioStream {
    pub url: String,
    pub protocol: String,
    pub mime_type: String,
}
fn partial_tracks<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<Track>, D::Error> {
    let values = Option::<Vec<serde_json::Value>>::deserialize(deserializer)?.unwrap_or_default();
    Ok(values
        .into_iter()
        .filter_map(|v| serde_json::from_value(v).ok())
        .collect())
}

#[derive(Clone, Debug, Deserialize)]
pub struct Comment {
    #[serde(default, deserialize_with = "optional_id")]
    pub id: Option<u64>,
    pub body: String,
    pub user: User,
    #[serde(default)]
    pub timestamp: Option<u64>,
}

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

pub fn http_client() -> Result<&'static reqwest::blocking::Client, String> {
    static CLIENT: OnceLock<Result<reqwest::blocking::Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::blocking::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(30))
                .redirect(https_only_redirect_policy())
                .build()
                .map_err(|e| e.to_string())
        })
        .as_ref()
        .map_err(Clone::clone)
}

pub fn audio_http_client() -> Result<&'static reqwest::blocking::Client, String> {
    static CLIENT: OnceLock<Result<reqwest::blocking::Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::blocking::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .timeout(None)
                .redirect(https_only_redirect_policy())
                .build()
                .map_err(|e| e.to_string())
        })
        .as_ref()
        .map_err(Clone::clone)
}

fn with_oauth(
    request: reqwest::blocking::RequestBuilder,
    token: &str,
) -> reqwest::blocking::RequestBuilder {
    request.header(reqwest::header::AUTHORIZATION, format!("OAuth {token}"))
}

fn api_url(segments: &[&str]) -> Result<reqwest::Url, String> {
    let mut url = reqwest::Url::parse("https://api-v2.soundcloud.com")
        .map_err(|_| "Invalid SoundCloud URL")?;
    {
        let mut path = url
            .path_segments_mut()
            .map_err(|()| "Invalid SoundCloud URL")?;
        for segment in segments {
            path.push(segment);
        }
    }
    Ok(url)
}

pub fn send_checked(
    request: reqwest::blocking::RequestBuilder,
    context: &str,
) -> Result<reqwest::blocking::Response, String> {
    let response = request
        .send()
        .map_err(|e| format!("{context}: {}", e.without_url()))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("{context} ({status})"));
    }
    Ok(response)
}

fn send_json<T: DeserializeOwned>(
    request: reqwest::blocking::RequestBuilder,
    context: &str,
) -> Result<T, String> {
    send_checked(request, context)?
        .json()
        .map_err(|e| format!("Couldn’t read {context}: {}", e.without_url()))
}

fn get<T: DeserializeOwned>(
    token: &str,
    segments: &[&str],
    query: &[(&str, &str)],
) -> Result<T, String> {
    let url = api_url(segments)?;
    let request = with_oauth(http_client()?.get(url), token).query(query);
    send_json(request, "SoundCloud request failed")
}

fn get_items<T: DeserializeOwned>(
    token: &str,
    segments: &[&str],
    query: &[(&str, &str)],
) -> Result<Vec<T>, String> {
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
        .filter_map(|mut item| take_field(&mut item, "track"))
        .collect()
}
fn safe_page_url(mut url: reqwest::Url) -> Result<reqwest::Url, String> {
    if url.scheme() != "https"
        || url.host_str() != Some("api-v2.soundcloud.com")
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("SoundCloud returned an invalid page URL.".into());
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
fn all_pages<T: serde::de::DeserializeOwned>(
    token: &str,
    segments: &[&str],
    query: &[(&str, &str)],
) -> Result<Vec<T>, String> {
    let mut result = Vec::new();
    visit_pages(token, segments, query, |page| {
        result.extend(page);
        true
    })?;
    Ok(result)
}
fn visit_pages<T: serde::de::DeserializeOwned>(
    token: &str,
    segments: &[&str],
    query: &[(&str, &str)],
    mut on_page: impl FnMut(Vec<T>) -> bool,
) -> Result<(), String> {
    let mut first = api_url(segments)?;
    {
        let mut pairs = first.query_pairs_mut();
        for &(key, value) in query {
            pairs.append_pair(key, value);
        }
        pairs.append_pair("limit", "150");
    }
    let mut next = Some(first);
    let mut seen = std::collections::HashSet::new();
    let client = http_client()?;
    while let Some(url) = next {
        let url = safe_page_url(url)?;
        if !seen.insert(url.clone()) {
            return Err("SoundCloud returned a repeated page.".into());
        }
        match send_json::<Collection<T>>(
            with_oauth(client.get(url), token),
            "Couldn’t load SoundCloud data",
        )? {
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
                    .map_err(|_| "SoundCloud returned an invalid page URL.")?;
            }
        }
    }
    Ok(())
}
pub fn me(token: &str) -> Result<User, String> {
    get(token, &["me"], &[])
}
pub fn search(token: &str, query: &str) -> Result<Vec<Track>, String> {
    get_items(
        token,
        &["search", "tracks"],
        &[
            ("q", query),
            ("limit", "50"),
            ("linked_partitioning", "true"),
        ],
    )
}
pub fn search_users(token: &str, query: &str) -> Result<Vec<User>, String> {
    get_items(
        token,
        &["search", "users"],
        &[("q", query), ("limit", "50")],
    )
}
pub fn search_playlists(token: &str, query: &str) -> Result<Vec<Playlist>, String> {
    get_items(
        token,
        &["search", "playlists"],
        &[("q", query), ("limit", "50")],
    )
}
pub fn playlists(token: &str) -> Result<Vec<Playlist>, String> {
    let values: Vec<Value> = all_pages(token, &["me", "library", "all"], &[])?;
    Ok(values
        .into_iter()
        .filter_map(|mut item| {
            take_field(&mut item, "playlist").or_else(|| take_field(&mut item, "system_playlist"))
        })
        .collect())
}

fn hydrate_playlist_tracks(ids: &[String], loaded_tracks: Vec<Track>) -> Vec<Track> {
    let mut loaded = std::collections::HashMap::new();
    for track in loaded_tracks {
        if let Some(id) = track.id {
            loaded.insert(id.to_string(), track.clone());
        }
        if let Some(numeric) = track.urn.strip_prefix("soundcloud:tracks:") {
            loaded.insert(numeric.to_owned(), track.clone());
        }
        loaded.insert(track.key(), track);
    }
    ids.iter()
        .filter_map(|id| loaded.get(id).cloned())
        .collect()
}

pub fn playlist(token: &str, id: &str) -> Result<Playlist, String> {
    let segments = if id.starts_with("soundcloud:system-playlists:") {
        ["system-playlists", id]
    } else {
        ["playlists", id]
    };
    let data: serde_json::Value = get(token, &segments, &[])?;
    let ids: Vec<String> = data
        .get("tracks")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
        .filter_map(|v| {
            v.get("id")
                .and_then(serde_json::Value::as_u64)
                .map(|id| id.to_string())
        })
        .collect();
    let mut playlist: Playlist =
        serde_json::from_value(data).map_err(|e| format!("Couldn’t read playlist: {e}"))?;
    if ids.len() > playlist.tracks.len() {
        let mut hydrated = Vec::new();
        for chunk in ids.chunks(50) {
            let tracks: Vec<Track> = get(token, &["tracks"], &[("ids", &chunk.join(","))])?;
            hydrated.extend(tracks);
        }
        playlist.tracks = hydrate_playlist_tracks(&ids, hydrated);
    }
    Ok(playlist)
}
pub fn feed(token: &str) -> Result<Vec<Track>, String> {
    Ok(extract_tracks(get_items(
        token,
        &["stream"],
        &[("limit", "50")],
    )?))
}
pub fn history(token: &str) -> Result<Vec<Track>, String> {
    Ok(extract_tracks(all_pages(
        token,
        &["me", "play-history", "tracks"],
        &[],
    )?))
}
pub fn favorites_pages(
    token: &str,
    user_id: &str,
    mut on_page: impl FnMut(Vec<Track>) -> bool,
) -> Result<(), String> {
    visit_pages(
        token,
        &["users", user_id, "track_likes"],
        &[],
        |page: Vec<Value>| on_page(extract_tracks(page)),
    )
}
pub fn following(token: &str, user_id: &str) -> Result<Vec<User>, String> {
    all_pages(token, &["users", user_id, "followings"], &[])
}
pub fn artist_playlists(token: &str, user_id: &str) -> Result<Vec<Playlist>, String> {
    all_pages(token, &["users", user_id, "playlists"], &[])
}
pub fn artist_stream(
    token: &str,
    user_id: &str,
    reposts_only: bool,
) -> Result<(Vec<Track>, Vec<Playlist>), String> {
    let data: Vec<Value> = all_pages(token, &["stream", "users", user_id], &[])?;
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
        if let Some(track) = take_field(&mut item, "track") {
            tracks.push(track);
        }
        if let Some(playlist) = take_field(&mut item, "playlist") {
            playlists.push(playlist);
        }
    }
    Ok((tracks, playlists))
}
pub fn artist_tracks(token: &str, id: &str) -> Result<Vec<Track>, String> {
    all_pages(token, &["users", id, "tracks"], &[])
}
pub fn comments(token: &str, id: &str) -> Result<Vec<Comment>, String> {
    all_pages(
        token,
        &["tracks", id, "comments"],
        &[
            ("client_id", "D7YkmhAjzaV0qsA9e71yKXufTMyJAX2Q"),
            ("filter_replies", "0"),
            ("threaded", "1"),
        ],
    )
}
pub fn record_play(token: &str, track: &Track) -> Result<(), String> {
    let urn = if track.urn.is_empty() {
        format!("soundcloud:tracks:{}", track.key())
    } else {
        track.urn.clone()
    };
    let request = with_oauth(
        http_client()?.post(api_url(&["me", "play-history"])?),
        token,
    )
    .json(&serde_json::json!({"track_urn": urn}));
    send_checked(request, "Couldn’t update listening history").map(|_| ())
}
fn transcoding_priority(t: &Transcoding) -> Option<u8> {
    let hq = t.quality == "hq";
    let mime = t.format.mime_type.to_ascii_lowercase();
    if mime.contains("opus") {
        return None;
    }
    match t.format.protocol.as_str() {
        "progressive" => Some(u8::from(!hq)),
        "hls" if mime.contains("mp4") || mime.contains("aac") => Some(if hq { 2 } else { 3 }),
        "hls" if mime.contains("mpeg") || mime.contains("mp3") => Some(if hq { 4 } else { 5 }),
        "hls" if mime.contains("ogg") => Some(6),
        "hls" => Some(7),
        _ => None,
    }
}

pub fn stream_candidates(track: &Track) -> Result<Vec<&Transcoding>, String> {
    let media = track
        .media
        .as_ref()
        .ok_or("This track has no playable stream.")?;
    let mut ranked: Vec<_> = media
        .transcodings
        .iter()
        .filter_map(|t| transcoding_priority(t).map(|p| (p, t)))
        .collect();
    if ranked.is_empty() {
        return Err("This track has no supported stream.".into());
    }
    ranked.sort_by_key(|(p, _)| *p);
    Ok(ranked.into_iter().map(|(_, t)| t).collect())
}

pub fn resolve_transcoding(
    token: &str,
    track: &Track,
    candidate: &Transcoding,
) -> Result<AudioStream, String> {
    #[derive(Deserialize)]
    struct Audio {
        url: String,
    }

    let url =
        safe_page_url(reqwest::Url::parse(&candidate.url).map_err(|_| "Invalid stream URL")?)?;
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
    let audio: Audio = send_json(request, "SoundCloud couldn’t play this track")?;
    let url = reqwest::Url::parse(&audio.url).map_err(|_| "Invalid audio URL")?;
    if url.scheme() != "https" {
        return Err("Invalid audio URL.".into());
    }
    Ok(AudioStream {
        url: audio.url,
        protocol: candidate.format.protocol.clone(),
        mime_type: candidate.format.mime_type.clone(),
    })
}
pub fn waveform(track: &Track) -> Result<Vec<u32>, String> {
    #[derive(Deserialize)]
    struct Waveform {
        samples: Vec<u32>,
    }

    let url = track
        .waveform_url
        .as_deref()
        .ok_or("Waveform unavailable")?;
    let mut url = reqwest::Url::parse(url).map_err(|_| "Invalid waveform URL")?;
    if url.scheme() != "https" || url.host_str().is_none_or(|host| host != "wave.sndcdn.com") {
        return Err("Invalid waveform host.".into());
    }
    let path = url.path().to_owned();
    if let Some((base, ext)) = path.rsplit_once('.')
        && ext.eq_ignore_ascii_case("png")
    {
        url.set_path(&format!("{base}.json"));
    }
    Ok(send_json::<Waveform>(http_client()?.get(url), "waveform")?.samples)
}

fn entity_key(id: Option<u64>, urn: &str) -> String {
    id.map_or_else(|| urn.to_owned(), |id| id.to_string())
}

impl PartialEq for User {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

impl User {
    pub fn key(&self) -> String {
        entity_key(self.id, &self.urn)
    }
}
impl Track {
    pub fn key(&self) -> String {
        entity_key(self.id, &self.urn)
    }
}
impl Playlist {
    pub fn key(&self) -> String {
        if self.kind == "system-playlist" && !self.urn.is_empty() {
            return self.urn.clone();
        }
        entity_key(self.id, &self.urn)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_current_soundcloud_track_without_legacy_ids() {
        let parsed: Result<Track, _> = serde_json::from_str(
            r#"{
            "urn":"soundcloud:tracks:1234", "title":"A track", "duration":40000,
            "likes_count":271, "user":{"urn":"soundcloud:users:12345", "username":"An artist"}
        }"#,
        );
        assert!(parsed.is_ok());
        if let Ok(track) = parsed {
            assert_eq!(track.key(), "soundcloud:tracks:1234");
            assert_eq!(track.user.key(), "soundcloud:users:12345");
            assert_eq!(track.likes_count, Some(271));
        }
    }

    #[test]
    fn parses_paginated_and_legacy_collections() {
        let first_key = |json: &str| {
            serde_json::from_str::<Collection<Playlist>>(json)
                .ok()
                .and_then(|c| c.items().into_iter().next())
                .map(|p| p.key())
        };
        assert_eq!(
            first_key(r#"{"collection":[{"urn":"soundcloud:playlists:12","title":"Mix"}],"next_href":null}"#).as_deref(),
            Some("soundcloud:playlists:12")
        );
        assert_eq!(
            first_key(r#"[{"id":23,"title":"Mix"}]"#).as_deref(),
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
        let playlist: Result<Playlist, _> =
            serde_json::from_str(r#"{"id":"23","title":"Mix","tracks":[{"id":1}]}"#);
        assert!(playlist.is_ok());
        if let Ok(playlist) = playlist {
            assert_eq!(playlist.key(), "23");
            assert!(playlist.tracks.is_empty());
        }
    }

    #[test]
    fn transcodings_prefer_progressive_then_aac_hls() {
        let parsed: Result<Track, _> = serde_json::from_str(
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
        if let Ok(track) = parsed {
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
        let parsed: Result<Track, _> = serde_json::from_str(
            r#"{"urn":"soundcloud:tracks:42","title":"URN Track","user":{"urn":"soundcloud:users:1","username":"Artist"}}"#,
        );
        assert!(parsed.is_ok());
        if let Ok(track) = parsed {
            let hydrated = hydrate_playlist_tracks(&["42".into()], vec![track]);
            assert_eq!(hydrated.len(), 1);
            assert_eq!(
                hydrated.first().map(|item| item.title.as_str()),
                Some("URN Track")
            );
        }
    }
}
