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
    pub followers_count: Option<u64>,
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
    pub genre: Option<String>,
    #[serde(default)]
    pub waveform_url: Option<String>,
    #[serde(default)]
    pub artwork_url: Option<String>,
    #[serde(default)]
    pub permalink_url: Option<String>,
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
        #[serde(default, rename = "next_href")]
        _next_href: Option<String>,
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
            "SoundCloud returned {status}. Check your token and try again."
        ));
    }
    response
        .json()
        .map_err(|e| format!("Couldn’t read the SoundCloud response: {e}"))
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
    let mut next = Some(
        reqwest::Url::parse("https://api-v2.soundcloud.com/me/library/all?limit=150")
            .map_err(|_| "Invalid library URL".to_string())?,
    );
    let mut seen = std::collections::HashSet::new();
    let mut result = Vec::new();
    let client = client()?;
    while let Some(url) = next {
        if url.scheme() != "https"
            || url.host_str() != Some("api-v2.soundcloud.com")
            || url.port().is_some()
            || !seen.insert(url.clone())
        {
            return Err("SoundCloud returned an invalid playlist page.".into());
        }
        let response = client
            .get(url)
            .query(&[("oauth_token", token)])
            .send()
            .map_err(|e| format!("Couldn’t reach SoundCloud: {}", e.without_url()))?;
        if !response.status().is_success() {
            return Err(format!("Couldn’t load playlists: {}", response.status()));
        }
        let data: serde_json::Value = response
            .json()
            .map_err(|e| format!("Couldn’t read playlists: {e}"))?;
        if let Some(items) = data.get("collection").and_then(|v| v.as_array()) {
            for item in items {
                if let Some(value) = item.get("playlist").or_else(|| item.get("system_playlist")) {
                    if let Ok(playlist) = serde_json::from_value(value.clone()) {
                        result.push(playlist);
                    }
                }
            }
        }
        next = data
            .get("next_href")
            .and_then(|v| v.as_str())
            .map(reqwest::Url::parse)
            .transpose()
            .map_err(|_| "Invalid playlist page.".to_string())?;
    }
    Ok(result)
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
                .and_then(|id| id.as_u64())
                .map(|id| id.to_string())
        })
        .collect();
    let mut playlist: Playlist =
        serde_json::from_value(data).map_err(|e| format!("Couldn’t read playlist: {e}"))?;
    if ids.len() > playlist.tracks.len() {
        playlist.tracks = get(token, "/tracks", &[("ids", &ids.join(","))])?;
    }
    Ok(playlist)
}
fn wrapped_tracks(token: &str, path: &str, field: &str) -> Result<Vec<Track>, String> {
    let data: Collection<serde_json::Value> = get(token, path, &[("limit", "50")])?;
    Ok(data
        .items()
        .into_iter()
        .filter_map(|value| value.get(field).cloned())
        .filter_map(|value| serde_json::from_value(value).ok())
        .collect())
}
pub fn feed(token: &str) -> Result<Vec<Track>, String> {
    wrapped_tracks(token, "/stream", "track")
}
pub fn history(token: &str) -> Result<Vec<Track>, String> {
    wrapped_tracks(token, "/me/play-history/tracks", "track")
}
pub fn favorites(token: &str, user_id: &str) -> Result<Vec<Track>, String> {
    wrapped_tracks(token, &format!("/users/{user_id}/track_likes"), "track")
}
pub fn following(token: &str, user_id: &str) -> Result<Vec<User>, String> {
    get::<Collection<User>>(
        token,
        &format!("/users/{user_id}/followings"),
        &[("limit", "150")],
    )
    .map(Collection::items)
}
pub fn artist_playlists(token: &str, user_id: &str) -> Result<Vec<Playlist>, String> {
    get::<Collection<Playlist>>(
        token,
        &format!("/users/{user_id}/playlists"),
        &[("limit", "150")],
    )
    .map(Collection::items)
}
pub fn artist_reposts(token: &str, user_id: &str) -> Result<Vec<Track>, String> {
    let data: Collection<serde_json::Value> = get(
        token,
        &format!("/stream/users/{user_id}"),
        &[("limit", "150")],
    )?;
    Ok(data
        .items()
        .into_iter()
        .filter(|value| value.get("type").and_then(|v| v.as_str()) == Some("track-repost"))
        .filter_map(|value| value.get("track").cloned())
        .filter_map(|value| serde_json::from_value(value).ok())
        .collect())
}
pub fn artist_tracks(token: &str, id: &str) -> Result<Vec<Track>, String> {
    get::<Collection<Track>>(
        token,
        &format!("/users/{id}/tracks"),
        &[("limit", "50"), ("linked_partitioning", "true")],
    )
    .map(Collection::items)
}
pub fn comments(token: &str, id: &str) -> Result<Vec<Comment>, String> {
    get::<Collection<Comment>>(
        token,
        &format!("/tracks/{id}/comments"),
        &[
            ("limit", "50"),
            ("client_id", "D7YkmhAjzaV0qsA9e71yKXufTMyJAX2Q"),
            ("filter_replies", "0"),
            ("threaded", "1"),
        ],
    )
    .map(Collection::items)
}

pub fn record_play(token: &str, track: &Track) -> Result<(), String> {
    let urn = if !track.urn.is_empty() {
        track.urn.clone()
    } else {
        format!("soundcloud:tracks:{}", track.key())
    };
    let response = client()?
        .post("https://api-v2.soundcloud.com/me/play-history")
        .query(&[("oauth_token", token)])
        .json(&serde_json::json!({"track_urn": urn}))
        .send()
        .map_err(|_| "Couldn’t update listening history")?;
    if !response.status().is_success() {
        return Err("Couldn’t update listening history".into());
    }
    Ok(())
}
pub fn stream(token: &str, track: &Track) -> Result<String, String> {
    let media = track
        .media
        .as_ref()
        .ok_or("This track has no playable stream.")?;
    let candidate = media
        .transcodings
        .iter()
        .find(|t| t.format.protocol == "progressive" && t.quality == "hq")
        .or_else(|| {
            media
                .transcodings
                .iter()
                .find(|t| t.format.protocol == "progressive")
        })
        .or_else(|| {
            media
                .transcodings
                .iter()
                .find(|t| t.format.protocol == "hls")
        })
        .ok_or("This track has no supported stream.")?;
    let url = reqwest::Url::parse(&candidate.url).map_err(|_| "Invalid stream URL")?;
    if url.scheme() != "https" || url.host_str() != Some("api-v2.soundcloud.com") {
        return Err("Invalid stream host.".into());
    }
    let response = client()?
        .get(url)
        .query(&[("oauth_token", token)])
        .send()
        .map_err(|e| format!("Couldn’t load audio: {}", e.without_url()))?;
    if !response.status().is_success() {
        return Err(format!(
            "SoundCloud couldn’t play this track ({})",
            response.status()
        ));
    }
    #[derive(Deserialize)]
    struct Audio {
        url: String,
    }
    let audio: Audio = response
        .json()
        .map_err(|e| format!("Couldn’t read audio stream: {e}"))?;
    let url = reqwest::Url::parse(&audio.url).map_err(|_| "Invalid audio URL")?;
    if url.scheme() != "https" {
        return Err("Invalid audio URL.".into());
    }
    Ok(audio.url)
}
pub fn waveform(track: &Track) -> Result<Vec<u32>, String> {
    let url = track
        .waveform_url
        .as_deref()
        .ok_or("Waveform unavailable")?;
    let mut url = reqwest::Url::parse(url).map_err(|_| "Invalid waveform URL")?;
    if url.scheme() != "https" || !url.host_str().is_some_and(|host| host == "wave.sndcdn.com") {
        return Err("Invalid waveform host.".into());
    }
    if url.path().ends_with(".png") {
        let path = url.path().replace(".png", ".json");
        url.set_path(&path);
    }
    #[derive(Deserialize)]
    struct Waveform {
        samples: Vec<u32>,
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
            .map(|id| id.to_string())
            .unwrap_or_else(|| self.urn.clone())
    }
}
impl Track {
    pub fn key(&self) -> String {
        self.id
            .map(|id| id.to_string())
            .unwrap_or_else(|| self.urn.clone())
    }
}
impl Playlist {
    pub fn key(&self) -> String {
        if self.kind == "system-playlist" && !self.urn.is_empty() {
            return self.urn.clone();
        }
        self.id
            .map(|id| id.to_string())
            .unwrap_or_else(|| self.urn.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_current_soundcloud_track_without_legacy_ids() {
        let track: Track = serde_json::from_str(
            r#"{
            "urn":"soundcloud:tracks:1234", "title":"A track", "duration":40000,
            "likes_count":271, "user":{"urn":"soundcloud:users:12345", "username":"An artist"}
        }"#,
        )
        .unwrap();
        assert_eq!(track.key(), "soundcloud:tracks:1234");
        assert_eq!(track.user.key(), "soundcloud:users:12345");
        assert_eq!(track.likes_count, Some(271));
    }

    #[test]
    fn parses_paginated_and_legacy_collections() {
        let page: Collection<Playlist> = serde_json::from_str(
            r#"{"collection":[{"urn":"soundcloud:playlists:12","title":"Mix"}],"next_href":null}"#,
        )
        .unwrap();
        assert_eq!(page.items()[0].key(), "soundcloud:playlists:12");
        let legacy: Collection<Playlist> =
            serde_json::from_str(r#"[{"id":23,"title":"Mix"}]"#).unwrap();
        assert_eq!(legacy.items()[0].key(), "23");
    }
}
