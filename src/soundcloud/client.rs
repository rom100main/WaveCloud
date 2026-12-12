//! Async `SoundCloud` API client built directly on `reqwest` with a shared
//! Tokio reactor for abort-on-drop cancellation from GPUI tasks.
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, OnceLock, RwLock};
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use futures::{Stream, StreamExt as _};
use reqwest::Method;
use reqwest::header::{ACCEPT_RANGES, AUTHORIZATION, HeaderValue, RANGE, RETRY_AFTER};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use url::{Host, Url};

use super::types::{
    ApiError, AudioStream, Comment, OAuthToken, Playlist, PlaylistId, Track, TrackId, Transcoding,
    TransportErrorKind, User, UserId,
};

const API_HOST: &str = "api-v2.soundcloud.com";
const API_BASE: &str = "https://api-v2.soundcloud.com";
const WEB_HOME_URL: &str = "https://soundcloud.com/";
const ASSET_HOST: &str = "a-v2.sndcdn.com";
const ASSET_URL_PREFIX: &str = "https://a-v2.sndcdn.com/assets/";
const WAVEFORM_HOST: &str = "wave.sndcdn.com";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const READ_TIMEOUT: Duration = Duration::from_secs(30);
const JSON_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_REDIRECT_HOPS: usize = 5;
const MAX_RETRY_AFTER: Duration = Duration::from_secs(10);
const MAX_GET_RETRIES: usize = 2;
const RETRY_BASE_MS: u64 = 250;
const HYDRATE_BATCH_SIZE: usize = 50;
const STREAM_CHANNEL_CAPACITY: usize = 16;

const ALLOWED_MEDIA_HOST_SUFFIXES: &[&str] = &[
    "sndcdn.com",
    "soundcloud.com",
    "soundcloud.cloud",
    "akamaized.net",
    "cloudfront.net",
];

/// Boxed async byte stream returned by streaming audio media responses.
pub type ByteStream = Pin<Box<dyn Stream<Item = Result<Bytes, ApiError>> + Send>>;

/// Streaming HTTP response returned for audio/playlist downloads.
pub struct MediaResponse {
    pub final_url: Url,
    pub content_length: Option<u64>,
    pub accept_ranges: bool,
    pub body: ByteStream,
}

/// Bounds for paginated API requests to protect memory and avoid runaway loops.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageLimit {
    pub max_pages: usize,
    pub max_items: usize,
}

impl Default for PageLimit {
    fn default() -> Self {
        Self {
            max_pages: 20,
            max_items: 3_000,
        }
    }
}

struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);

impl<T> Future for AbortOnDrop<T> {
    type Output = Result<T, tokio::task::JoinError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.0).poll(cx)
    }
}

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct StreamPumpGuard(tokio::task::JoinHandle<()>);

impl Drop for StreamPumpGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn shared_tokio_runtime() -> Result<&'static tokio::runtime::Runtime, ApiError> {
    static RUNTIME: OnceLock<Result<tokio::runtime::Runtime, ()>> = OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("soundcumulus-net")
                .enable_all()
                .build()
                .map_err(|_| ())
        })
        .as_ref()
        .map_err(|()| ApiError::Network(TransportErrorKind::Other))
}

async fn sleep_abortable(duration: Duration) {
    if !duration.is_zero()
        && let Ok(runtime) = shared_tokio_runtime()
    {
        let _ = AbortOnDrop(runtime.handle().spawn(tokio::time::sleep(duration))).await;
    }
}

fn host_matches_suffix(host: &str, suffix: &str) -> bool {
    host.eq_ignore_ascii_case(suffix)
        || (host.len() > suffix.len()
            && host
                .get(host.len().saturating_sub(suffix.len())..)
                .is_some_and(|tail| tail.eq_ignore_ascii_case(suffix))
            && host
                .as_bytes()
                .get(host.len().saturating_sub(suffix.len()).saturating_sub(1))
                == Some(&b'.'))
}

fn is_safe_https_domain_url(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && matches!(url.host(), Some(Host::Domain(domain)) if !domain.is_empty())
}

/// Validates that an audio/HLS media URL uses HTTPS, has no userinfo or port,
/// and resolves to an allowlisted `SoundCloud` CDN domain.
///
/// # Errors
/// Returns [`ApiError::ProtocolViolation`] if the URL fails scheme or host checks.
pub fn validate_media_url(raw: &str) -> Result<Url, ApiError> {
    let url = Url::parse(raw).map_err(|_| ApiError::ProtocolViolation("invalid media URL"))?;
    if !is_safe_https_domain_url(&url) {
        return Err(ApiError::ProtocolViolation("unsafe media URL"));
    }
    let Some(host) = url.host_str() else {
        return Err(ApiError::ProtocolViolation("missing media host"));
    };
    if !ALLOWED_MEDIA_HOST_SUFFIXES
        .iter()
        .any(|suffix| host_matches_suffix(host, suffix))
    {
        return Err(ApiError::ProtocolViolation("untrusted media host"));
    }
    Ok(url)
}

fn validate_waveform_url(raw: &str) -> Result<Url, ApiError> {
    let mut url =
        Url::parse(raw).map_err(|_| ApiError::ProtocolViolation("invalid waveform URL"))?;
    if !is_safe_https_domain_url(&url) || url.host_str() != Some(WAVEFORM_HOST) {
        return Err(ApiError::ProtocolViolation("untrusted waveform host"));
    }
    let path = url.path().to_owned();
    if let Some((base, ext)) = path.rsplit_once('.')
        && ext.eq_ignore_ascii_case("png")
    {
        url.set_path(&format!("{base}.json"));
    }
    Ok(url)
}

fn validate_api_url(raw: &str) -> Result<Url, ApiError> {
    let url = Url::parse(raw).map_err(|_| ApiError::ProtocolViolation("invalid API URL"))?;
    if !is_safe_https_domain_url(&url) || url.host_str() != Some(API_HOST) {
        return Err(ApiError::ProtocolViolation("untrusted API host"));
    }
    Ok(url)
}

fn extract_asset_script_urls(html: &str) -> Vec<Url> {
    let mut urls = Vec::new();
    let mut rest = html;
    while let Some(pos) = rest.find(ASSET_URL_PREFIX) {
        let Some(after) = rest.get(pos..) else {
            break;
        };
        let end = after
            .find(['"', '\'', '<', '>', ' '])
            .unwrap_or(after.len());
        let Some(candidate) = after.get(..end) else {
            break;
        };
        if std::path::Path::new(candidate)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("js"))
            && let Ok(url) = Url::parse(candidate)
            && is_safe_https_domain_url(&url)
            && url.host_str() == Some(ASSET_HOST)
        {
            urls.push(url);
        }
        rest = after.get(end..).unwrap_or_default();
    }
    urls
}

fn extract_client_id(script: &str) -> Option<String> {
    for marker in ["client_id:\"", "client_id=\""] {
        let mut rest = script;
        while let Some(pos) = rest.find(marker) {
            let Some(after) = rest.get(pos.saturating_add(marker.len())..) else {
                break;
            };
            let Some(end) = after.find('"') else {
                break;
            };
            if let Some(candidate) = after.get(..end)
                && (16..=64).contains(&candidate.len())
                && candidate
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            {
                return Some(candidate.to_owned());
            }
            rest = after.get(end..).unwrap_or_default();
        }
    }
    None
}

fn resolve_next_page_url(
    href: &str,
    carry_client_id: Option<&str>,
    visited: &HashSet<String>,
) -> Result<Option<Url>, ApiError> {
    let mut next_url = validate_api_url(href)?;
    if let Some(cid) = carry_client_id
        && !next_url.query_pairs().any(|(k, _)| k == "client_id")
    {
        next_url.query_pairs_mut().append_pair("client_id", cid);
    }
    if visited.contains(next_url.as_str()) {
        Err(ApiError::ProtocolViolation("pagination loop detected"))
    } else {
        Ok(Some(next_url))
    }
}

fn api_url(segments: &[&str], query: &[(&str, &str)]) -> Result<Url, ApiError> {
    let mut url =
        Url::parse(API_BASE).map_err(|_| ApiError::ProtocolViolation("invalid API base"))?;
    {
        let mut path = url
            .path_segments_mut()
            .map_err(|()| ApiError::ProtocolViolation("invalid API base"))?;
        path.clear();
        for segment in segments {
            path.push(segment);
        }
    }
    if !query.is_empty() {
        let mut pairs = url.query_pairs_mut();
        for (k, v) in query {
            pairs.append_pair(k, v);
        }
    }
    Ok(url)
}

fn parse_retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let seconds = headers
        .get(RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()?;
    Some(Duration::from_secs(seconds).min(MAX_RETRY_AFTER))
}

fn retry_delay(attempt: usize, retry_after: Option<Duration>) -> Duration {
    if let Some(after) = retry_after {
        return after.min(MAX_RETRY_AFTER);
    }
    let mult = 1_u32
        .checked_shl(u32::try_from(attempt).unwrap_or(0))
        .unwrap_or(u32::MAX);
    let scaled = RETRY_BASE_MS.saturating_mul(u64::from(mult));
    let jitter = fastrand::u64(0..=scaled / 2);
    Duration::from_millis(scaled.saturating_add(jitter)).min(MAX_RETRY_AFTER)
}

const fn map_status_error(status: u16, retry_after: Option<Duration>) -> ApiError {
    match status {
        401 => ApiError::Unauthorized,
        403 => ApiError::Forbidden,
        404 => ApiError::NotFound,
        429 => ApiError::RateLimited { retry_after },
        other => ApiError::HttpStatus(other),
    }
}

async fn pump_response_stream(
    response: reqwest::Response,
    tx: tokio::sync::mpsc::Sender<Result<Bytes, ApiError>>,
) {
    let mut stream = response.bytes_stream();
    while let Some(item) = stream.next().await {
        let mapped = item.map_err(|err| ApiError::from_reqwest(&err.without_url()));
        if tx.send(mapped).await.is_err() {
            break;
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Page<T> {
    Paginated {
        collection: Vec<T>,
        next_href: Option<String>,
    },
    Direct(Vec<T>),
}

impl<T> Page<T> {
    fn into_parts(self) -> (Vec<T>, Option<String>) {
        match self {
            Self::Paginated {
                collection,
                next_href,
            } => (collection, next_href),
            Self::Direct(collection) => (collection, None),
        }
    }
}

fn take_field<T: DeserializeOwned>(item: &mut serde_json::Value, key: &str) -> Option<T> {
    item.get_mut(key)
        .map(serde_json::Value::take)
        .and_then(|value| serde_json::from_value(value).ok())
}

fn extract_tracks(items: Vec<serde_json::Value>) -> Vec<Track> {
    items
        .into_iter()
        .filter_map(|mut item| {
            let mut track: Track = take_field(&mut item, "track")?;
            track.normalize();
            Some(track)
        })
        .collect()
}

#[derive(Deserialize)]
struct WaveformBody {
    #[serde(default)]
    samples: Vec<u32>,
}

#[derive(Deserialize)]
struct StreamUrlBody {
    url: String,
}

/// Async `SoundCloud` API and media client backed by `reqwest`.
#[derive(Clone)]
pub struct SoundCloudClient {
    http: reqwest::Client,
    client_id: Arc<RwLock<Option<String>>>,
}

impl SoundCloudClient {
    /// Creates a new `SoundCloudClient` configured with connect/read timeouts
    /// and a strict HTTPS-only domain redirect policy.
    ///
    /// # Errors
    /// Returns [`ApiError::Network`] if the HTTP client or Tokio runtime cannot
    /// be initialized.
    pub fn new() -> Result<Self, ApiError> {
        let _ = shared_tokio_runtime()?;
        let redirect_policy = reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= MAX_REDIRECT_HOPS {
                attempt.error("too many redirects")
            } else if !is_safe_https_domain_url(attempt.url()) {
                attempt.error("unsafe redirect target")
            } else {
                attempt.follow()
            }
        });
        let http = reqwest::Client::builder()
            .user_agent("SoundCumulus/0.1")
            .connect_timeout(CONNECT_TIMEOUT)
            .read_timeout(READ_TIMEOUT)
            .redirect(redirect_policy)
            .build()
            .map_err(|err| ApiError::from_reqwest(&err.without_url()))?;
        Ok(Self {
            http,
            client_id: Arc::new(RwLock::new(None)),
        })
    }

    fn current_client_id(&self) -> Option<String> {
        self.client_id.read().ok().and_then(|guard| guard.clone())
    }

    fn set_client_id(&self, client_id: Option<String>) {
        if let Ok(mut guard) = self.client_id.write() {
            *guard = client_id;
        }
    }

    async fn discover_client_id(&self) -> Result<String, ApiError> {
        let home_url =
            Url::parse(WEB_HOME_URL).map_err(|_| ApiError::ProtocolViolation("invalid web URL"))?;
        let html_bytes = self.get_bytes(home_url, None).await?;
        let html = String::from_utf8_lossy(&html_bytes);
        for script_url in extract_asset_script_urls(&html).into_iter().rev().take(8) {
            let Ok(bytes) = self.get_bytes(script_url, None).await else {
                continue;
            };
            let script = String::from_utf8_lossy(&bytes);
            if let Some(client_id) = extract_client_id(&script) {
                self.set_client_id(Some(client_id.clone()));
                return Ok(client_id);
            }
        }
        Err(ApiError::Forbidden)
    }

    fn auth_header(token: &OAuthToken) -> Result<HeaderValue, ApiError> {
        HeaderValue::from_str(&format!("OAuth {}", token.as_str()))
            .map_err(|_| ApiError::ProtocolViolation("invalid OAuth token header"))
    }

    async fn send_raw(
        &self,
        method: Method,
        url: Url,
        auth: Option<HeaderValue>,
        range: Option<HeaderValue>,
        json_body: Option<serde_json::Value>,
        timeout: Option<Duration>,
    ) -> Result<reqwest::Response, ApiError> {
        let http = self.http.clone();
        let runtime = shared_tokio_runtime()?;
        let join = AbortOnDrop(runtime.handle().spawn(async move {
            let mut builder = http.request(method, url);
            if let Some(auth) = auth {
                builder = builder.header(AUTHORIZATION, auth);
            }
            if let Some(range) = range {
                builder = builder.header(RANGE, range);
            }
            if let Some(body) = json_body {
                builder = builder.json(&body);
            }
            if let Some(timeout) = timeout {
                builder = builder.timeout(timeout);
            }
            builder
                .send()
                .await
                .map_err(|err| ApiError::from_reqwest(&err.without_url()))
        }));
        join.await
            .unwrap_or(Err(ApiError::Network(TransportErrorKind::Other)))
    }

    async fn get_bytes(&self, url: Url, token: Option<&OAuthToken>) -> Result<Bytes, ApiError> {
        let auth = token.map(Self::auth_header).transpose()?;
        let max_attempts = MAX_GET_RETRIES.saturating_add(1);
        for attempt in 0..max_attempts {
            let response = self
                .send_raw(
                    Method::GET,
                    url.clone(),
                    auth.clone(),
                    None,
                    None,
                    Some(JSON_REQUEST_TIMEOUT),
                )
                .await?;
            let status = response.status().as_u16();
            if (200..300).contains(&status) {
                let runtime = shared_tokio_runtime()?;
                let join = AbortOnDrop(runtime.handle().spawn(async move {
                    response
                        .bytes()
                        .await
                        .map_err(|err| ApiError::from_reqwest(&err.without_url()))
                }));
                return join
                    .await
                    .unwrap_or(Err(ApiError::Network(TransportErrorKind::Other)));
            }
            let retry_after = parse_retry_after(response.headers());
            let retryable = matches!(status, 429 | 502 | 503 | 504);
            if retryable && attempt.saturating_add(1) < max_attempts {
                sleep_abortable(retry_delay(attempt, retry_after)).await;
                continue;
            }
            return Err(map_status_error(status, retry_after));
        }
        Err(ApiError::ProtocolViolation("exhausted retry loop"))
    }

    async fn get_json<T: DeserializeOwned>(
        &self,
        url: Url,
        token: Option<&OAuthToken>,
    ) -> Result<T, ApiError> {
        let bytes = self.get_bytes(url, token).await?;
        serde_json::from_slice(&bytes).map_err(|_| ApiError::Decode)
    }

    /// Downloads a streaming audio or playlist response on the shared Tokio
    /// runtime with abort-on-drop cancellation.
    ///
    /// # Errors
    /// Returns [`ApiError`] on network, redirect, or non-2xx HTTP status failure.
    pub async fn get_media(
        &self,
        url: &Url,
        range: Option<&str>,
        timeout: Option<Duration>,
    ) -> Result<MediaResponse, ApiError> {
        let range_header = range
            .map(|r| HeaderValue::from_str(r).map_err(|_| ApiError::ProtocolViolation("bad Range")))
            .transpose()?;
        let response = self
            .send_raw(Method::GET, url.clone(), None, range_header, None, timeout)
            .await?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(map_status_error(
                status,
                parse_retry_after(response.headers()),
            ));
        }
        let final_url = response.url().clone();
        let content_length = response.content_length();
        let accept_ranges = response
            .headers()
            .get(ACCEPT_RANGES)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("bytes"));
        let runtime = shared_tokio_runtime()?;
        let (tx, rx) = tokio::sync::mpsc::channel(STREAM_CHANNEL_CAPACITY);
        let pump = runtime.handle().spawn(pump_response_stream(response, tx));
        let body: ByteStream = Box::pin(futures::stream::unfold(
            (rx, StreamPumpGuard(pump)),
            |(mut rx, guard)| async move {
                let item = rx.recv().await?;
                Some((item, (rx, guard)))
            },
        ));
        Ok(MediaResponse {
            final_url,
            content_length,
            accept_ranges,
            body,
        })
    }

    fn paginate<T: DeserializeOwned + Send + 'static>(
        &self,
        token: OAuthToken,
        first_url: Result<Url, ApiError>,
        limit: PageLimit,
    ) -> Pin<Box<dyn Stream<Item = Result<Vec<T>, ApiError>> + Send + '_>> {
        let carry_client_id = first_url.as_ref().ok().and_then(|u| {
            u.query_pairs()
                .find(|(k, _)| k == "client_id")
                .map(|(_, v)| v.into_owned())
        });
        let state = (first_url.map(Some), HashSet::new(), 0_usize, 0_usize);
        Box::pin(futures::stream::unfold(
            state,
            move |(next_res, mut visited, mut pages, mut count)| {
                let token = token.clone();
                let carry_client_id = carry_client_id.clone();
                async move {
                    let url = match next_res {
                        Ok(Some(url)) => url,
                        Ok(None) => return None,
                        Err(err) => return Some((Err(err), (Ok(None), visited, pages, count))),
                    };
                    if pages >= limit.max_pages || count >= limit.max_items {
                        return None;
                    }
                    if !visited.insert(url.as_str().to_owned()) {
                        return Some((
                            Err(ApiError::ProtocolViolation("pagination loop detected")),
                            (Ok(None), visited, pages, count),
                        ));
                    }
                    let page: Page<T> = match self.get_json(url, Some(&token)).await {
                        Ok(page) => page,
                        Err(err) => return Some((Err(err), (Ok(None), visited, pages, count))),
                    };
                    pages = pages.saturating_add(1);
                    let (mut items, next_href) = page.into_parts();
                    let remaining = limit.max_items.saturating_sub(count);
                    if items.len() > remaining {
                        items.truncate(remaining);
                    }
                    count = count.saturating_add(items.len());
                    let next = if pages >= limit.max_pages || count >= limit.max_items {
                        Ok(None)
                    } else if let Some(href) = next_href.filter(|value| !value.is_empty()) {
                        resolve_next_page_url(&href, carry_client_id.as_deref(), &visited)
                    } else {
                        Ok(None)
                    };
                    Some((Ok(items), (next, visited, pages, count)))
                }
            },
        ))
    }

    async fn all_pages<T: DeserializeOwned + Send + 'static>(
        &self,
        token: &OAuthToken,
        first_url: Url,
    ) -> Result<Vec<T>, ApiError> {
        let mut items = Vec::new();
        let mut pages = self.paginate(token.clone(), Ok(first_url), PageLimit::default());
        while let Some(page) = pages.next().await {
            items.append(&mut page?);
        }
        Ok(items)
    }

    /// Fetches the authenticated user's profile.
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport, authorization, or decoding failure.
    pub async fn current_user(&self, token: &OAuthToken) -> Result<User, ApiError> {
        let mut user: User = self.get_json(api_url(&["me"], &[])?, Some(token)).await?;
        user.normalize();
        Ok(user)
    }

    /// Fetches tracks from the authenticated user's stream feed.
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport, authorization, or decoding failure.
    pub async fn feed(&self, token: &OAuthToken) -> Result<Vec<Track>, ApiError> {
        let page: Page<serde_json::Value> = self
            .get_json(api_url(&["stream"], &[("limit", "50")])?, Some(token))
            .await?;
        Ok(extract_tracks(page.into_parts().0))
    }

    /// Searches `SoundCloud` tracks.
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport, authorization, or decoding failure.
    pub async fn search(&self, token: &OAuthToken, query: &str) -> Result<Vec<Track>, ApiError> {
        let url = api_url(&["search", "tracks"], &[("q", query), ("limit", "30")])?;
        let mut tracks = self
            .get_json::<Page<Track>>(url, Some(token))
            .await?
            .into_parts()
            .0;
        for track in &mut tracks {
            track.normalize();
        }
        Ok(tracks)
    }

    /// Searches `SoundCloud` users.
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport, authorization, or decoding failure.
    pub async fn search_users(
        &self,
        token: &OAuthToken,
        query: &str,
    ) -> Result<Vec<User>, ApiError> {
        let url = api_url(&["search", "users"], &[("q", query), ("limit", "30")])?;
        let mut users = self
            .get_json::<Page<User>>(url, Some(token))
            .await?
            .into_parts()
            .0;
        for user in &mut users {
            user.normalize();
        }
        Ok(users)
    }

    /// Searches `SoundCloud` playlists.
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport, authorization, or decoding failure.
    pub async fn search_playlists(
        &self,
        token: &OAuthToken,
        query: &str,
    ) -> Result<Vec<Playlist>, ApiError> {
        let url = api_url(&["search", "playlists"], &[("q", query), ("limit", "50")])?;
        let mut playlists = self
            .get_json::<Page<Playlist>>(url, Some(token))
            .await?
            .into_parts()
            .0;
        for playlist in &mut playlists {
            playlist.normalize();
            playlist.tracks.retain(|t| !t.is_stub());
        }
        Ok(playlists)
    }

    /// Fetches all playlists, albums, and stations in the user's library.
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport, authorization, or decoding failure.
    pub async fn playlists(&self, token: &OAuthToken) -> Result<Vec<Playlist>, ApiError> {
        let url = api_url(&["me", "library", "all"], &[("limit", "200")])?;
        let items: Vec<serde_json::Value> = self.all_pages(token, url).await?;
        Ok(items
            .into_iter()
            .filter_map(|mut item| {
                let mut playlist: Playlist = if let Some(p) = take_field(&mut item, "playlist") {
                    p
                } else {
                    let mut sys: Playlist = take_field(&mut item, "system_playlist")?;
                    sys.raw_kind = Some("system-playlist".into());
                    sys
                };
                playlist.normalize();
                playlist.tracks.retain(|t| !t.is_stub());
                Some(playlist)
            })
            .collect())
    }

    async fn fetch_tracks_by_ids(
        &self,
        token: &OAuthToken,
        ids: &[u64],
    ) -> Result<Vec<Track>, ApiError> {
        let mut tracks = Vec::new();
        for chunk in ids.chunks(HYDRATE_BATCH_SIZE) {
            let joined = chunk
                .iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join(",");
            let url = api_url(&["tracks"], &[("ids", &joined)])?;
            let mut batch: Vec<Track> = self.get_json(url, Some(token)).await?;
            for track in &mut batch {
                track.normalize();
            }
            tracks.extend(batch);
        }
        Ok(tracks)
    }

    /// Fetches a playlist and hydrates any stub tracks via `/tracks?ids=...`.
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport, authorization, or decoding failure.
    pub async fn playlist(
        &self,
        token: &OAuthToken,
        id: &PlaylistId,
    ) -> Result<Playlist, ApiError> {
        let url = if id.as_str().starts_with("soundcloud:system-playlists:") {
            api_url(&["system-playlists", id.as_str()], &[])?
        } else {
            api_url(&["playlists", id.as_str()], &[("representation", "full")])?
        };
        let mut playlist: Playlist = self.get_json(url, Some(token)).await?;
        playlist.normalize();
        let missing_ids: Vec<u64> = playlist
            .tracks
            .iter()
            .filter_map(Track::missing_id)
            .collect();
        let mut by_id = HashMap::new();
        if !missing_ids.is_empty() {
            for track in self.fetch_tracks_by_ids(token, &missing_ids).await? {
                if let Some(num) = track.hydration_numeric_id() {
                    by_id.insert(num, track);
                }
            }
        }
        playlist.tracks = playlist
            .tracks
            .into_iter()
            .filter_map(|track| {
                track.missing_id().map_or_else(
                    || (!track.is_stub()).then_some(track),
                    |stub_id| by_id.get(&stub_id).cloned(),
                )
            })
            .collect();
        Ok(playlist)
    }

    /// Fetches all tracks uploaded by an artist.
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport, authorization, or decoding failure.
    pub async fn artist_tracks(
        &self,
        token: &OAuthToken,
        id: &UserId,
    ) -> Result<Vec<Track>, ApiError> {
        let url = api_url(
            &["users", id.as_str(), "tracks"],
            &[("limit", "200"), ("representation", "")],
        )?;
        let mut tracks: Vec<Track> = self.all_pages(token, url).await?;
        for track in &mut tracks {
            track.normalize();
        }
        Ok(tracks)
    }

    /// Fetches all playlists and albums for an artist.
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport, authorization, or decoding failure.
    pub async fn artist_playlists(
        &self,
        token: &OAuthToken,
        id: &UserId,
    ) -> Result<Vec<Playlist>, ApiError> {
        let url = api_url(&["users", id.as_str(), "playlists"], &[("limit", "200")])?;
        let mut playlists: Vec<Playlist> = self.all_pages(token, url).await?;
        for playlist in &mut playlists {
            playlist.normalize();
            playlist.tracks.retain(|t| !t.is_stub());
        }
        Ok(playlists)
    }

    /// Fetches an artist's stream or reposts feed.
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport, authorization, or decoding failure.
    pub async fn artist_stream(
        &self,
        token: &OAuthToken,
        id: &UserId,
        reposts_only: bool,
    ) -> Result<(Vec<Track>, Vec<Playlist>), ApiError> {
        let url = api_url(&["stream", "users", id.as_str()], &[("limit", "200")])?;
        let items: Vec<serde_json::Value> = self.all_pages(token, url).await?;
        let mut tracks = Vec::new();
        let mut playlists = Vec::new();
        for mut item in items {
            if reposts_only
                && !item
                    .get("type")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|kind| kind.ends_with("-repost"))
            {
                continue;
            }
            if let Some(mut track) = take_field::<Track>(&mut item, "track") {
                track.normalize();
                tracks.push(track);
            }
            if let Some(mut playlist) = take_field::<Playlist>(&mut item, "playlist") {
                playlist.normalize();
                playlist.tracks.retain(|t| !t.is_stub());
                playlists.push(playlist);
            }
        }
        Ok((tracks, playlists))
    }

    /// Fetches the user's listening history.
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport, authorization, or decoding failure.
    pub async fn history(&self, token: &OAuthToken) -> Result<Vec<Track>, ApiError> {
        let url = api_url(&["me", "play-history", "tracks"], &[("limit", "200")])?;
        let items: Vec<serde_json::Value> = self.all_pages(token, url).await?;
        Ok(extract_tracks(items))
    }

    /// Fetches the accounts followed by a user.
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport, authorization, or decoding failure.
    pub async fn following(&self, token: &OAuthToken, id: &UserId) -> Result<Vec<User>, ApiError> {
        let url = api_url(&["users", id.as_str(), "followings"], &[("limit", "200")])?;
        let mut users: Vec<User> = self.all_pages(token, url).await?;
        for user in &mut users {
            user.normalize();
        }
        Ok(users)
    }

    /// Returns an async stream yielding pages of favorited tracks.
    /// Dropping the stream immediately cancels any in-flight page request.
    pub fn favorites_stream(
        &self,
        token: OAuthToken,
        id: &UserId,
        limit: PageLimit,
    ) -> Pin<Box<dyn Stream<Item = Result<Vec<Track>, ApiError>> + Send + '_>> {
        let first_url = api_url(
            &["users", id.as_str(), "track_likes"],
            &[("limit", "200"), ("linked_partitioning", "1")],
        );
        Box::pin(
            self.paginate::<serde_json::Value>(token, first_url, limit)
                .map(|res| res.map(extract_tracks)),
        )
    }

    /// Fetches waveform amplitude samples for a track.
    ///
    /// # Errors
    /// Returns [`ApiError`] on invalid waveform host, transport, or decoding failure.
    pub async fn waveform(&self, track: &Track) -> Result<Vec<u32>, ApiError> {
        let Some(raw_url) = &track.waveform_url else {
            return Ok(Vec::new());
        };
        let waveform: WaveformBody = self.get_json(validate_waveform_url(raw_url)?, None).await?;
        Ok(waveform.samples)
    }

    async fn fetch_comments_pages(
        &self,
        token: Option<&OAuthToken>,
        track_id: &str,
        client_id: &str,
    ) -> Result<Vec<Comment>, ApiError> {
        let first_url = api_url(
            &["tracks", track_id, "comments"],
            &[
                ("filter_replies", "0"),
                ("threaded", "1"),
                ("limit", "200"),
                ("client_id", client_id),
            ],
        )?;
        let limit = PageLimit {
            max_pages: 10,
            max_items: 1_000,
        };
        let mut comments = Vec::new();
        let mut next = Some(first_url);
        let mut visited = HashSet::new();
        let mut pages = 0_usize;
        while let Some(url) = next {
            if pages >= limit.max_pages || comments.len() >= limit.max_items {
                break;
            }
            if !visited.insert(url.as_str().to_owned()) {
                break;
            }
            let page: Page<serde_json::Value> = match self.get_json(url, token).await {
                Ok(page) => page,
                Err(_) if !comments.is_empty() => break,
                Err(error) => return Err(error),
            };
            pages = pages.saturating_add(1);
            let (raw_items, next_href) = page.into_parts();
            for value in raw_items {
                if comments.len() >= limit.max_items {
                    break;
                }
                if let Ok(mut comment) = serde_json::from_value::<Comment>(value) {
                    comment.normalize();
                    comments.push(comment);
                }
            }
            next = next_href
                .filter(|value| !value.is_empty())
                .and_then(|href| resolve_next_page_url(&href, Some(client_id), &visited).ok())
                .flatten();
        }
        Ok(comments)
    }

    /// Fetches comments for a track,
    /// dynamically discovering `SoundCloud`'s public web `client_id` once per session.
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport, authorization, or decoding failure.
    pub async fn comments(
        &self,
        token: &OAuthToken,
        track_id: &TrackId,
    ) -> Result<Vec<Comment>, ApiError> {
        let numeric_id = track_id
            .as_str()
            .strip_prefix("soundcloud:tracks:")
            .unwrap_or_else(|| track_id.as_str());
        let client_id = match self.current_client_id() {
            Some(cached) => cached,
            None => self.discover_client_id().await?,
        };
        match self
            .fetch_comments_pages(Some(token), numeric_id, &client_id)
            .await
        {
            Ok(comments) => Ok(comments),
            Err(ApiError::Unauthorized | ApiError::Forbidden) => {
                self.set_client_id(None);
                let fresh_id = self.discover_client_id().await?;
                match self
                    .fetch_comments_pages(Some(token), numeric_id, &fresh_id)
                    .await
                {
                    Ok(comments) => Ok(comments),
                    Err(ApiError::Unauthorized | ApiError::Forbidden) => {
                        self.fetch_comments_pages(None, numeric_id, &fresh_id).await
                    }
                    Err(error) => Err(error),
                }
            }
            Err(error) => Err(error),
        }
    }

    /// Resolves a transcoding endpoint into a playable [`AudioStream`] URL.
    ///
    /// # Errors
    /// Returns [`ApiError`] if the transcoding URL
    /// or resolved media URL is untrusted,
    /// or if the API request fails.
    pub async fn resolve_transcoding(
        &self,
        token: &OAuthToken,
        track: &Track,
        transcoding: &Transcoding,
    ) -> Result<AudioStream, ApiError> {
        let mut url = validate_api_url(&transcoding.url)?;
        if let Some(auth) = &track.authorization
            && !url.query_pairs().any(|(k, _)| k == "track_authorization")
        {
            url.query_pairs_mut()
                .append_pair("track_authorization", auth);
        }
        let resolved: StreamUrlBody = self.get_json(url, Some(token)).await?;
        let media_url = validate_media_url(&resolved.url)?;
        Ok(AudioStream {
            url: media_url.into(),
            protocol: transcoding.protocol,
            mime_type: transcoding.mime_type.clone(),
        })
    }

    /// Records a play event in `SoundCloud` listening history (never retried).
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport or authorization failure.
    pub async fn record_play(&self, token: &OAuthToken, track: &Track) -> Result<(), ApiError> {
        let urn = track.urn_or_synthetic();
        if urn.is_empty() {
            return Ok(());
        }
        let response = self
            .send_raw(
                Method::POST,
                api_url(&["me", "play-history"], &[])?,
                Some(Self::auth_header(token)?),
                None,
                Some(serde_json::json!({ "track_urn": urn })),
                Some(JSON_REQUEST_TIMEOUT),
            )
            .await?;
        let status = response.status().as_u16();
        if (200..300).contains(&status) {
            Ok(())
        } else {
            Err(map_status_error(
                status,
                parse_retry_after(response.headers()),
            ))
        }
    }
}

/// Returns supported playable transcodings sorted in priority order.
///
/// # Errors
/// Returns [`ApiError::NoPlayableStream`] if the track has no supported transcodings.
pub fn stream_candidates(track: &Track) -> Result<Vec<&Transcoding>, ApiError> {
    let mut candidates: Vec<&Transcoding> = track
        .transcodings
        .iter()
        .filter(|transcoding| transcoding.is_supported())
        .collect();
    if candidates.is_empty() {
        return Err(ApiError::NoPlayableStream);
    }
    candidates.sort_by_key(|transcoding| transcoding.priority_key());
    Ok(candidates)
}

#[cfg(test)]
mod tests {
    use super::super::types::{StreamProtocol, StreamQuality};
    use super::*;

    #[test]
    fn validates_media_api_waveform_and_redirect_urls_strictly() {
        assert!(validate_media_url("https://cf-hls-media.sndcdn.com/seg.m4s").is_ok());
        assert!(
            validate_media_url("https://playback.media-streaming.soundcloud.cloud/a.mp3").is_ok()
        );
        assert!(validate_media_url("http://cf-hls-media.sndcdn.com/seg.m4s").is_err());
        assert!(validate_media_url("https://evil.example/seg.m4s").is_err());
        assert!(validate_media_url("https://sndcdn.com.evil.example/seg.m4s").is_err());
        assert!(validate_media_url("https://127.0.0.1/seg.m4s").is_err());
        assert!(validate_media_url("https://user:pass@cf-hls-media.sndcdn.com/seg.m4s").is_err());
        assert!(validate_media_url("https://cf-hls-media.sndcdn.com:8443/seg.m4s").is_err());

        assert_eq!(
            validate_waveform_url("https://wave.sndcdn.com/abc.png")
                .ok()
                .map(String::from)
                .as_deref(),
            Some("https://wave.sndcdn.com/abc.json")
        );
        assert!(validate_waveform_url("https://wave.sndcdn.com/abc.json").is_ok());
        assert!(validate_waveform_url("https://evil.example/abc.json").is_err());

        assert!(validate_api_url("https://api-v2.soundcloud.com/tracks/1").is_ok());
        assert!(validate_api_url("https://evil.example/tracks/1").is_err());

        let html = r#"<script src="https://a-v2.sndcdn.com/assets/0-abc.js"></script><script src="https://evil.example/assets/1.js"></script>"#;
        let scripts = extract_asset_script_urls(html);
        assert_eq!(scripts.len(), 1);
        assert_eq!(
            scripts.first().map(Url::as_str),
            Some("https://a-v2.sndcdn.com/assets/0-abc.js")
        );
        assert_eq!(
            extract_client_id(r#"foo={client_id:"EIaYzZALUWVfppZ7Y5MXb70vtNM4b2D3",x:1}"#),
            Some("EIaYzZALUWVfppZ7Y5MXb70vtNM4b2D3".to_owned())
        );
        assert_eq!(extract_client_id(r#"client_id:"short""#), None);
    }

    #[test]
    fn transcodings_prefer_progressive_then_aac_hls() {
        let mut track = Track::default();
        track.id = TrackId::from("1");
        track.numeric_id = Some(1);
        track.title = "Test".into();
        track.transcodings = vec![
            Transcoding {
                url: "https://api-v2.soundcloud.com/opus".into(),
                protocol: StreamProtocol::Hls,
                mime_type: "audio/ogg; codecs=\"opus\"".into(),
                quality: StreamQuality::Standard,
            },
            Transcoding {
                url: "https://api-v2.soundcloud.com/hls-mp3".into(),
                protocol: StreamProtocol::Hls,
                mime_type: "audio/mpeg".into(),
                quality: StreamQuality::Standard,
            },
            Transcoding {
                url: "https://api-v2.soundcloud.com/hls-aac".into(),
                protocol: StreamProtocol::Hls,
                mime_type: "audio/mp4; codecs=\"mp4a.40.2\"".into(),
                quality: StreamQuality::High,
            },
            Transcoding {
                url: "https://api-v2.soundcloud.com/prog".into(),
                protocol: StreamProtocol::Progressive,
                mime_type: "audio/mpeg".into(),
                quality: StreamQuality::Standard,
            },
        ];
        let ordered: Vec<&str> = stream_candidates(&track)
            .ok()
            .unwrap_or_default()
            .into_iter()
            .map(|t| t.url.as_str())
            .collect();
        assert_eq!(
            ordered,
            vec![
                "https://api-v2.soundcloud.com/prog",
                "https://api-v2.soundcloud.com/hls-aac",
                "https://api-v2.soundcloud.com/hls-mp3",
            ]
        );
    }
}
