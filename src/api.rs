use serde::Deserialize;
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

fn client() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())
}
fn get<T: serde::de::DeserializeOwned>(
    token: &str,
    path: &str,
    query: &[(&str, &str)],
) -> Result<T, String> {
    let response = client()?
        .get(format!("https://api-v2.soundcloud.com{path}"))
        .query(&[("oauth_token", token)])
        .query(query)
        .send()
        .map_err(|e| format!("Couldn’t reach SoundCloud: {}", e.without_url()))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!(
            "SoundCloud returned {status}. Check your connection or sign in again."
        ));
    }
    response
        .json()
        .map_err(|e| format!("Couldn’t read the SoundCloud response: {e}"))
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
fn all_pages<T: serde::de::DeserializeOwned>(token: &str, path: &str) -> Result<Vec<T>, String> {
    let mut result = Vec::new();
    visit_pages(token, path, |page| {
        result.extend(page);
        true
    })?;
    Ok(result)
}
fn visit_pages<T: serde::de::DeserializeOwned>(
    token: &str,
    path: &str,
    mut on_page: impl FnMut(Vec<T>) -> bool,
) -> Result<(), String> {
    let first = format!("https://api-v2.soundcloud.com{path}");
    let mut first = reqwest::Url::parse(&first).map_err(|_| "Invalid SoundCloud URL")?;
    first.query_pairs_mut().append_pair("limit", "150");
    let mut next = Some(first);
    let mut seen = std::collections::HashSet::new();
    let client = client()?;
    while let Some(url) = next {
        let url = safe_page_url(url)?;
        if !seen.insert(url.clone()) {
            return Err("SoundCloud returned a repeated page.".into());
        }
        let response = client
            .get(url)
            .query(&[("oauth_token", token)])
            .send()
            .map_err(|e| format!("Couldn’t reach SoundCloud: {}", e.without_url()))?;
        if !response.status().is_success() {
            return Err(format!(
                "Couldn’t load SoundCloud data: {}",
                response.status()
            ));
        }
        match response
            .json::<Collection<T>>()
            .map_err(|e| format!("Couldn’t read SoundCloud data: {e}"))?
        {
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
    get(token, "/me", &[])
}
pub fn search(token: &str, query: &str) -> Result<Vec<Track>, String> {
    get::<Collection<Track>>(
        token,
        "/search/tracks",
        &[
            ("q", query),
            ("limit", "50"),
            ("linked_partitioning", "true"),
        ],
    )
    .map(Collection::items)
}
pub fn search_users(token: &str, query: &str) -> Result<Vec<User>, String> {
    get::<Collection<User>>(token, "/search/users", &[("q", query), ("limit", "50")])
        .map(Collection::items)
}
pub fn search_playlists(token: &str, query: &str) -> Result<Vec<Playlist>, String> {
    get::<Collection<Playlist>>(token, "/search/playlists", &[("q", query), ("limit", "50")])
        .map(Collection::items)
}
pub fn playlists(token: &str) -> Result<Vec<Playlist>, String> {
    let values: Vec<serde_json::Value> = all_pages(token, "/me/library/all")?;
    Ok(values
        .into_iter()
        .filter_map(|item| {
            item.get("playlist")
                .or_else(|| item.get("system_playlist"))
                .cloned()
        })
        .filter_map(|item| serde_json::from_value(item).ok())
        .collect())
}
pub fn playlist(token: &str, id: &str) -> Result<Playlist, String> {
    let path = if id.starts_with("soundcloud:system-playlists:") {
        format!("/system-playlists/{id}")
    } else {
        format!("/playlists/{id}")
    };
    let data: serde_json::Value = get(token, &path, &[])?;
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
        let mut loaded = std::collections::HashMap::new();
        for chunk in ids.chunks(50) {
            let tracks: Vec<Track> = get(token, "/tracks", &[("ids", &chunk.join(","))])?;
            for track in tracks {
                loaded.insert(track.key(), track);
            }
        }
        playlist.tracks = ids
            .iter()
            .filter_map(|id| loaded.get(id).cloned())
            .collect();
    }
    Ok(playlist)
}
fn wrapped_tracks(token: &str, path: &str, field: &str) -> Result<Vec<Track>, String> {
    let data: Vec<serde_json::Value> = all_pages(token, path)?;
    Ok(data
        .into_iter()
        .filter_map(|value| value.get(field).cloned())
        .filter_map(|value| serde_json::from_value(value).ok())
        .collect())
}
pub fn feed(token: &str) -> Result<Vec<Track>, String> {
    let data: Collection<serde_json::Value> = get(token, "/stream", &[("limit", "50")])?;
    Ok(data
        .items()
        .into_iter()
        .filter_map(|item| item.get("track").cloned())
        .filter_map(|track| serde_json::from_value(track).ok())
        .collect())
}
pub fn history(token: &str) -> Result<Vec<Track>, String> {
    wrapped_tracks(token, "/me/play-history/tracks", "track")
}
pub fn favorites_pages(
    token: &str,
    user_id: &str,
    mut on_page: impl FnMut(Vec<Track>) -> bool,
) -> Result<(), String> {
    visit_pages(
        token,
        &format!("/users/{user_id}/track_likes"),
        |page: Vec<serde_json::Value>| {
            let tracks = page
                .into_iter()
                .filter_map(|value| value.get("track").cloned())
                .filter_map(|value| serde_json::from_value(value).ok())
                .collect();
            on_page(tracks)
        },
    )
}
pub fn following(token: &str, user_id: &str) -> Result<Vec<User>, String> {
    all_pages(token, &format!("/users/{user_id}/followings"))
}
pub fn artist_playlists(token: &str, user_id: &str) -> Result<Vec<Playlist>, String> {
    all_pages(token, &format!("/users/{user_id}/playlists"))
}
pub fn artist_stream(
    token: &str,
    user_id: &str,
    reposts_only: bool,
) -> Result<(Vec<Track>, Vec<Playlist>), String> {
    let data: Vec<serde_json::Value> = all_pages(token, &format!("/stream/users/{user_id}"))?;
    let mut tracks = Vec::new();
    let mut playlists = Vec::new();
    for item in data {
        if reposts_only
            && !item
                .get("type")
                .and_then(|value| value.as_str())
                .is_some_and(|kind| kind.ends_with("-repost"))
        {
            continue;
        }
        if let Some(track) = item
            .get("track")
            .cloned()
            .and_then(|value| serde_json::from_value(value).ok())
        {
            tracks.push(track);
        }
        if let Some(playlist) = item
            .get("playlist")
            .cloned()
            .and_then(|value| serde_json::from_value(value).ok())
        {
            playlists.push(playlist);
        }
    }
    Ok((tracks, playlists))
}
pub fn artist_tracks(token: &str, id: &str) -> Result<Vec<Track>, String> {
    all_pages(token, &format!("/users/{id}/tracks"))
}
pub fn comments(token: &str, id: &str) -> Result<Vec<Comment>, String> {
    all_pages(
        token,
        &format!(
            "/tracks/{id}/comments?client_id=D7YkmhAjzaV0qsA9e71yKXufTMyJAX2Q&filter_replies=0&threaded=1"
        ),
    )
}
pub fn record_play(token: &str, track: &Track) -> Result<(), String> {
    let urn = if track.urn.is_empty() {
        format!("soundcloud:tracks:{}", track.key())
    } else {
        track.urn.clone()
    };
    let response = client()?
        .post("https://api-v2.soundcloud.com/me/play-history")
        .query(&[("oauth_token", token)])
        .json(&serde_json::json!({"track_urn": urn}))
        .send()
        .map_err(|_| "Couldn’t update listening history")?;
    if !response.status().is_success() {
        return Err(format!(
            "Couldn’t update listening history ({})",
            response.status()
        ));
    }
    Ok(())
}
fn transcoding_priority(transcoding: &Transcoding) -> Option<u8> {
    let protocol = transcoding.format.protocol.as_str();
    let mime = transcoding.format.mime_type.to_ascii_lowercase();
    let hq = transcoding.quality == "hq";
    if protocol == "progressive" {
        return Some(u8::from(!hq));
    }
    if protocol != "hls" {
        return None;
    }
    if mime.contains("mp4") || mime.contains("aac") {
        Some(if hq { 2 } else { 3 })
    } else if mime.contains("mpeg") || mime.contains("mp3") {
        Some(if hq { 4 } else { 5 })
    } else if mime.contains("ogg") && !mime.contains("opus") {
        Some(6)
    } else {
        Some(7)
    }
}

pub fn stream_candidates(track: &Track) -> Result<Vec<Transcoding>, String> {
    let media = track
        .media
        .as_ref()
        .ok_or("This track has no playable stream.")?;
    let mut candidates: Vec<(u8, usize, &Transcoding)> = media
        .transcodings
        .iter()
        .enumerate()
        .filter_map(|(index, transcoding)| {
            transcoding_priority(transcoding).map(|priority| (priority, index, transcoding))
        })
        .collect();
    if candidates.is_empty() {
        return Err("This track has no supported stream.".into());
    }
    candidates.sort_by_key(|(priority, index, _)| (*priority, *index));
    Ok(candidates
        .into_iter()
        .map(|(_, _, transcoding)| transcoding.clone())
        .collect())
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

    let url = reqwest::Url::parse(&candidate.url).map_err(|_| "Invalid stream URL")?;
    if url.scheme() != "https" || url.host_str() != Some("api-v2.soundcloud.com") {
        return Err("Invalid stream host.".into());
    }
    let has_track_auth = url
        .query_pairs()
        .any(|(name, _)| name == "track_authorization");
    let mut request = client()?.get(url).query(&[("oauth_token", token)]);
    if !has_track_auth
        && let Some(auth) = track
            .authorization
            .as_deref()
            .filter(|value| !value.is_empty())
    {
        request = request.query(&[("track_authorization", auth)]);
    }
    let response = request
        .send()
        .map_err(|e| format!("Couldn’t load audio: {}", e.without_url()))?;
    if !response.status().is_success() {
        return Err(format!(
            "SoundCloud couldn’t play this track ({})",
            response.status()
        ));
    }
    let audio: Audio = response
        .json()
        .map_err(|e| format!("Couldn’t read audio stream: {e}"))?;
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
    let response = client()?
        .get(url)
        .send()
        .map_err(|_| "Couldn’t load waveform")?;
    if !response.status().is_success() {
        return Err("Couldn’t load waveform".into());
    }
    Ok(response
        .json::<Waveform>()
        .map_err(|_| "Couldn’t read waveform")?
        .samples)
}

impl User {
    pub fn key(&self) -> String {
        self.id
            .map_or_else(|| self.urn.clone(), |id| id.to_string())
    }
}
impl Track {
    pub fn key(&self) -> String {
        self.id
            .map_or_else(|| self.urn.clone(), |id| id.to_string())
    }
}
impl Playlist {
    pub fn key(&self) -> String {
        if self.kind == "system-playlist" && !self.urn.is_empty() {
            return self.urn.clone();
        }
        self.id
            .map_or_else(|| self.urn.clone(), |id| id.to_string())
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
        let page: Result<Collection<Playlist>, _> = serde_json::from_str(
            r#"{"collection":[{"urn":"soundcloud:playlists:12","title":"Mix"}],"next_href":null}"#,
        );
        assert!(page.is_ok());
        if let Ok(page) = page {
            assert_eq!(
                page.items().first().map(Playlist::key).as_deref(),
                Some("soundcloud:playlists:12")
            );
        }
        let legacy: Result<Collection<Playlist>, _> =
            serde_json::from_str(r#"[{"id":23,"title":"Mix"}]"#);
        assert!(legacy.is_ok());
        if let Ok(legacy) = legacy {
            assert_eq!(
                legacy.items().first().map(Playlist::key).as_deref(),
                Some("23")
            );
        }
    }
    #[test]
    fn page_urls_keep_credentials_on_soundcloud() {
        let input = reqwest::Url::parse(
            "https://api-v2.soundcloud.com/me/library/all?cursor=next&oauth_token=old",
        );
        assert!(input.is_ok());
        if let Ok(input) = input {
            let output = safe_page_url(input);
            assert!(output.is_ok());
            if let Ok(output) = output {
                assert_eq!(output.query(), Some("cursor=next"));
            }
        }
        for url in [
            "https://example.com/steal",
            "http://api-v2.soundcloud.com/me",
            "https://api-v2.soundcloud.com.evil.test/me",
        ] {
            let parsed = reqwest::Url::parse(url);
            assert!(parsed.is_ok());
            if let Ok(parsed) = parsed {
                assert!(safe_page_url(parsed).is_err());
            }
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
    fn transcodings_prefer_progressive_then_aac_hls_before_legacy_mp3_hls() {
        let parsed: Result<Track, _> = serde_json::from_str(
            r#"{
                "urn": "soundcloud:tracks:99",
                "title": "Demo",
                "track_authorization": "auth-token",
                "user": { "urn": "soundcloud:users:1", "username": "Artist" },
                "media": {
                    "transcodings": [
                        {
                            "url": "https://api-v2.soundcloud.com/media/hls-mp3",
                            "quality": "sq",
                            "format": { "protocol": "hls", "mime_type": "audio/mpeg" }
                        },
                        {
                            "url": "https://api-v2.soundcloud.com/media/hls-opus",
                            "quality": "sq",
                            "format": { "protocol": "hls", "mime_type": "audio/ogg; codecs=\"opus\"" }
                        },
                        {
                            "url": "https://api-v2.soundcloud.com/media/hls-aac",
                            "quality": "sq",
                            "format": { "protocol": "hls", "mime_type": "audio/mp4; codecs=\"mp4a.40.2\"" }
                        },
                        {
                            "url": "https://api-v2.soundcloud.com/media/prog",
                            "quality": "sq",
                            "format": { "protocol": "progressive", "mime_type": "audio/mpeg" }
                        }
                    ]
                }
            }"#,
        );
        assert!(parsed.is_ok());
        if let Ok(track) = parsed {
            assert_eq!(track.authorization.as_deref(), Some("auth-token"));
            let ordered = stream_candidates(&track);
            assert!(ordered.is_ok());
            if let Ok(candidates) = ordered {
                let urls: Vec<&str> = candidates.iter().map(|c| c.url.as_str()).collect();
                assert_eq!(
                    urls,
                    vec![
                        "https://api-v2.soundcloud.com/media/prog",
                        "https://api-v2.soundcloud.com/media/hls-aac",
                        "https://api-v2.soundcloud.com/media/hls-mp3",
                        "https://api-v2.soundcloud.com/media/hls-opus",
                    ]
                );
            }
        }
    }
}
