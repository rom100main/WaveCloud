use serde::Deserialize;
use std::time::Duration;

#[derive(Clone, Debug, Deserialize)]
pub struct User {
    #[serde(default)]
    pub id: Option<u64>,
    #[serde(default)]
    pub urn: String,
    pub username: String,
    #[serde(default)]
    pub followers_count: Option<u64>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Track {
    #[serde(default)]
    pub id: Option<u64>,
    #[serde(default)]
    pub urn: String,
    pub title: String,
    pub user: User,
    #[serde(default)]
    pub duration: Option<u64>,
    #[serde(default)]
    pub playback_count: Option<u64>,
    #[serde(default, alias = "favoritings_count")]
    pub likes_count: Option<u64>,
    #[serde(default)]
    pub comment_count: Option<u64>,
    #[serde(default)]
    pub genre: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Playlist {
    #[serde(default)]
    pub id: Option<u64>,
    #[serde(default)]
    pub urn: String,
    pub title: String,
    #[serde(default)]
    pub track_count: Option<u64>,
    #[serde(default)]
    pub tracks: Vec<Track>,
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
        .get(format!("https://api.soundcloud.com{path}"))
        .header("Authorization", format!("OAuth {token}"))
        .query(query)
        .send()
        .map_err(|e| format!("Couldn’t reach SoundCloud: {e}"))?;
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
        "/tracks",
        &[
            ("q", query),
            ("limit", "50"),
            ("linked_partitioning", "true"),
        ],
    )
    .map(Collection::items)
}
pub fn playlists(token: &str) -> Result<Vec<Playlist>, String> {
    let client = client()?;
    let mut next = Some(reqwest::Url::parse("https://api.soundcloud.com/me/playlists?limit=200&linked_partitioning=true&show_tracks=false").map_err(|e| e.to_string())?);
    let mut result = Vec::new();
    let mut seen = std::collections::HashSet::new();
    while let Some(url) = next {
        if !seen.insert(url.clone()) {
            return Err("SoundCloud returned a repeated playlist page.".into());
        }
        if url.scheme() != "https"
            || url.host_str() != Some("api.soundcloud.com")
            || url.port().is_some()
        {
            return Err("SoundCloud returned an invalid playlist page URL.".into());
        }
        let response = client
            .get(url)
            .header("Authorization", format!("OAuth {token}"))
            .send()
            .map_err(|e| format!("Couldn’t reach SoundCloud: {e}"))?;
        if !response.status().is_success() {
            return Err(format!("Couldn’t load playlists: {}", response.status()));
        }
        match response
            .json::<Collection<Playlist>>()
            .map_err(|e| format!("Couldn’t read playlists: {e}"))?
        {
            Collection::Items(items) => {
                result.extend(items);
                next = None;
            }
            Collection::Page {
                collection,
                next_href,
            } => {
                result.extend(collection);
                next = next_href
                    .map(|url| reqwest::Url::parse(&url))
                    .transpose()
                    .map_err(|_| "SoundCloud returned an invalid playlist page URL.".to_string())?;
            }
        }
    }
    Ok(result)
}
pub fn playlist(token: &str, id: &str) -> Result<Playlist, String> {
    get(token, &format!("/playlists/{id}"), &[])
}
pub fn feed(token: &str) -> Result<Vec<Track>, String> {
    #[derive(Deserialize)]
    struct Activity {
        origin: serde_json::Value,
    }
    let activities =
        get::<Collection<Activity>>(token, "/me/feed/tracks", &[("limit", "50")])?.items();
    Ok(activities
        .into_iter()
        .filter_map(|item| serde_json::from_value(item.origin).ok())
        .collect())
}
pub fn history(token: &str) -> Result<Vec<Track>, String> {
    get::<Collection<Track>>(token, "/me/recently-played/tracks", &[]).map(Collection::items)
}
pub fn favorites(token: &str) -> Result<Vec<Track>, String> {
    get::<Collection<Track>>(
        token,
        "/me/likes/tracks",
        &[("limit", "50"), ("linked_partitioning", "true")],
    )
    .map(Collection::items)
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
        &[("limit", "50"), ("linked_partitioning", "true")],
    )
    .map(Collection::items)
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
            "favoritings_count":271, "user":{"urn":"soundcloud:users:12345", "username":"An artist"}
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
