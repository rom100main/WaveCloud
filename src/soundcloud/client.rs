//! Deep async `SoundCloud` API client built over [`HttpTransport`].
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use http::Method;
use http::header::{AUTHORIZATION, HeaderValue};
use serde::de::DeserializeOwned;
use url::Url;

use super::transport::{
    HttpRequest, HttpResponse, HttpTransport, ReqwestTransport, is_safe_https_domain_url,
    sleep_abortable,
};
use super::types::{
    ApiError, AudioStream, Comment, OAuthToken, Playlist, PlaylistId, PlaylistKind, StreamProtocol,
    StreamQuality, Track, TrackId, Transcoding, User, UserId,
};

const API_HOST: &str = "api-v2.soundcloud.com";
const API_BASE: &str = "https://api-v2.soundcloud.com";
const WAVEFORM_HOST: &str = "wave.sndcdn.com";
const JSON_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const HYDRATE_BATCH_SIZE: usize = 50;

const ALLOWED_MEDIA_HOST_SUFFIXES: &[&str] = &[
    "sndcdn.com",
    "soundcloud.com",
    "soundcloud.cloud",
    "akamaized.net",
    "cloudfront.net",
];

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

/// Retry and backoff policy for idempotent `GET` requests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetryPolicy {
    pub max_retries: usize,
    pub base_delay: Duration,
    pub max_delay: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_retries: 2,
            base_delay: Duration::from_millis(250),
            max_delay: Duration::from_secs(10),
        }
    }
}

impl RetryPolicy {
    /// Policy with retries enabled but zero sleep delay (useful in tests).
    #[must_use]
    pub const fn immediate(max_retries: usize) -> Self {
        Self {
            max_retries,
            base_delay: Duration::ZERO,
            max_delay: Duration::ZERO,
        }
    }

    fn delay_for_attempt(&self, attempt: usize, retry_after: Option<Duration>) -> Duration {
        if let Some(after) = retry_after {
            return after.min(self.max_delay);
        }
        if self.base_delay.is_zero() || self.max_delay.is_zero() {
            return Duration::ZERO;
        }
        let multiplier = 1_u32
            .checked_shl(u32::try_from(attempt).unwrap_or(0))
            .unwrap_or(u32::MAX);
        let base_ms = u64::try_from(self.base_delay.as_millis()).unwrap_or(250);
        let scaled = base_ms.saturating_mul(u64::from(multiplier));
        let jitter = fastrand::u64(0..=scaled / 2);
        Duration::from_millis(scaled.saturating_add(jitter)).min(self.max_delay)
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
    let url = Url::parse(raw).map_err(|_| ApiError::ProtocolViolation("invalid waveform URL"))?;
    if !is_safe_https_domain_url(&url) || url.host_str() != Some(WAVEFORM_HOST) {
        return Err(ApiError::ProtocolViolation("untrusted waveform host"));
    }
    Ok(url)
}

fn default_api_base() -> Url {
    Url::parse(API_BASE).unwrap_or_else(|_| {
        // Unreachable for compile-time constant valid URL, but avoids expect/unwrap lints.
        Url::parse("https://api-v2.soundcloud.com/").unwrap_or_else(|_| unreachable_fallback_url())
    })
}

fn unreachable_fallback_url() -> Url {
    // Only invoked if a hardcoded valid URL ever failed to parse.
    let mut parts = String::from("https://");
    parts.push_str(API_HOST);
    Url::parse(&parts).unwrap_or_else(|_| std::process::abort())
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

const fn is_retryable_status(status: u16) -> bool {
    matches!(status, 429 | 502 | 503 | 504)
}

/// Async `SoundCloud` API client encapsulating transport, retries, pagination,
/// URL policy, and wire-DTO conversion.
#[derive(Clone)]
pub struct SoundCloudClient {
    transport: Arc<dyn HttpTransport>,
    api_base: Url,
    retry_policy: RetryPolicy,
    client_id: Arc<RwLock<Option<String>>>,
}

impl std::fmt::Debug for SoundCloudClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SoundCloudClient")
            .field("api_base", &self.api_base.as_str())
            .field("retry_policy", &self.retry_policy)
            .finish_non_exhaustive()
    }
}

impl SoundCloudClient {
    /// Creates a client backed by the provided [`HttpTransport`].
    #[must_use]
    pub fn new(transport: Arc<dyn HttpTransport>) -> Self {
        Self {
            transport,
            api_base: default_api_base(),
            retry_policy: RetryPolicy::default(),
            client_id: Arc::new(RwLock::new(None)),
        }
    }

    /// Creates a production client backed by [`ReqwestTransport`].
    ///
    /// # Errors
    /// Returns [`ApiError::Transport`] if the HTTP client cannot be initialized.
    pub fn default_live() -> Result<Self, ApiError> {
        let transport = ReqwestTransport::new()?;
        Ok(Self::new(Arc::new(transport)))
    }

    #[must_use]
    pub const fn with_retry_policy(mut self, policy: RetryPolicy) -> Self {
        self.retry_policy = policy;
        self
    }

    /// Returns a handle to the underlying transport for audio media streaming.
    #[must_use]
    pub fn transport(&self) -> Arc<dyn HttpTransport> {
        Arc::clone(&self.transport)
    }

    /// Stores an optional session-derived `client_id` used only if an endpoint
    /// rejects an OAuth-header-only request.
    pub fn set_client_id(&self, client_id: Option<String>) {
        if let Ok(mut guard) = self.client_id.write() {
            *guard = client_id.filter(|id| !id.trim().is_empty());
        }
    }

    fn current_client_id(&self) -> Option<String> {
        self.client_id.read().ok().and_then(|guard| guard.clone())
    }

    fn api_url(&self, segments: &[&str], query: &[(&str, &str)]) -> Result<Url, ApiError> {
        let mut url = self.api_base.clone();
        {
            let mut path = url
                .path_segments_mut()
                .map_err(|()| ApiError::ProtocolViolation("API base cannot be a base URL"))?;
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

    fn validate_api_url(&self, raw: &str) -> Result<Url, ApiError> {
        let url = Url::parse(raw).map_err(|_| ApiError::ProtocolViolation("invalid API URL"))?;
        if !is_safe_https_domain_url(&url) || url.host_str() != self.api_base.host_str() {
            return Err(ApiError::ProtocolViolation("untrusted API host"));
        }
        Ok(url)
    }

    fn auth_header(token: &OAuthToken) -> Result<HeaderValue, ApiError> {
        HeaderValue::from_str(&format!("OAuth {}", token.as_str()))
            .map_err(|_| ApiError::ProtocolViolation("invalid OAuth token header"))
    }

    async fn send_request(&self, request: HttpRequest) -> Result<HttpResponse, ApiError> {
        let retryable_method = request.method == Method::GET;
        let max_attempts = if retryable_method {
            self.retry_policy.max_retries.saturating_add(1)
        } else {
            1
        };

        for attempt in 0..max_attempts {
            let response = self.transport.send(request.clone()).await?;
            if (200..300).contains(&response.status) {
                return Ok(response);
            }
            let has_more_attempts = attempt.saturating_add(1) < max_attempts;
            if retryable_method && has_more_attempts && is_retryable_status(response.status) {
                let delay = self
                    .retry_policy
                    .delay_for_attempt(attempt, response.retry_after);
                sleep_abortable(delay).await;
                continue;
            }
            return Err(map_status_error(response.status, response.retry_after));
        }

        Err(ApiError::ProtocolViolation("exhausted retry loop"))
    }

    async fn get_json<T: DeserializeOwned>(
        &self,
        url: Url,
        token: Option<&OAuthToken>,
    ) -> Result<T, ApiError> {
        let mut request = HttpRequest::get(url).with_timeout(JSON_REQUEST_TIMEOUT);
        if let Some(token) = token {
            request = request.with_header(AUTHORIZATION, Self::auth_header(token)?);
        }
        let response = self.send_request(request).await?;
        let bytes = response.body.into_bytes().await?;
        serde_json::from_slice(&bytes).map_err(|_| ApiError::Decode)
    }

    async fn visit_pages<T, F>(
        &self,
        token: &OAuthToken,
        first_url: Url,
        limit: PageLimit,
        mut on_page: F,
    ) -> Result<(), ApiError>
    where
        T: DeserializeOwned,
        F: FnMut(Vec<T>) -> bool,
    {
        let mut visited = HashSet::new();
        let mut next = Some(first_url);
        let mut pages_fetched = 0_usize;
        let mut items_fetched = 0_usize;

        while let Some(url) = next.take() {
            if pages_fetched >= limit.max_pages || items_fetched >= limit.max_items {
                break;
            }
            if !visited.insert(url.as_str().to_owned()) {
                return Err(ApiError::ProtocolViolation("pagination loop detected"));
            }
            let page: wire::Page<T> = self.get_json(url, Some(token)).await?;
            pages_fetched = pages_fetched.saturating_add(1);
            let next_href = page.next_href().map(ToOwned::to_owned);
            let mut items = page.items();
            let remaining = limit.max_items.saturating_sub(items_fetched);
            if items.len() > remaining {
                items.truncate(remaining);
            }
            items_fetched = items_fetched.saturating_add(items.len());
            let should_continue = on_page(items);
            if !should_continue
                || pages_fetched >= limit.max_pages
                || items_fetched >= limit.max_items
            {
                break;
            }
            if let Some(href) = next_href {
                let next_url = self.validate_api_url(&href)?;
                if visited.contains(next_url.as_str()) {
                    return Err(ApiError::ProtocolViolation("pagination loop detected"));
                }
                next = Some(next_url);
            }
        }
        Ok(())
    }

    async fn all_pages<T: DeserializeOwned>(
        &self,
        token: &OAuthToken,
        first_url: Url,
        limit: PageLimit,
    ) -> Result<Vec<T>, ApiError> {
        let mut items = Vec::new();
        self.visit_pages(token, first_url, limit, |mut page: Vec<T>| {
            items.append(&mut page);
            true
        })
        .await?;
        Ok(items)
    }

    /// Fetches the authenticated user's profile.
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport, authorization, or decoding failure.
    pub async fn current_user(&self, token: &OAuthToken) -> Result<User, ApiError> {
        let url = self.api_url(&["me"], &[])?;
        let wire: wire::WireUser = self.get_json(url, Some(token)).await?;
        Ok(wire.into())
    }

    /// Fetches tracks from the authenticated user's stream feed.
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport, authorization, or decoding failure.
    pub async fn feed(&self, token: &OAuthToken) -> Result<Vec<Track>, ApiError> {
        let url = self.api_url(&["stream"], &[("limit", "40")])?;
        let page: wire::Page<wire::FeedItem> = self.get_json(url, Some(token)).await?;
        Ok(page
            .items()
            .into_iter()
            .filter_map(|item| item.track.map(Track::from))
            .collect())
    }

    /// Searches `SoundCloud` tracks.
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport, authorization, or decoding failure.
    pub async fn search(&self, token: &OAuthToken, query: &str) -> Result<Vec<Track>, ApiError> {
        let url = self.api_url(&["search", "tracks"], &[("q", query), ("limit", "30")])?;
        let page: wire::Page<wire::WireTrack> = self.get_json(url, Some(token)).await?;
        Ok(page.items().into_iter().map(Track::from).collect())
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
        let url = self.api_url(&["search", "users"], &[("q", query), ("limit", "30")])?;
        let page: wire::Page<wire::WireUser> = self.get_json(url, Some(token)).await?;
        Ok(page.items().into_iter().map(User::from).collect())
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
        let url = self.api_url(
            &["search", "playlists_without_albums"],
            &[("q", query), ("limit", "30")],
        )?;
        let page: wire::Page<wire::WirePlaylist> = self.get_json(url, Some(token)).await?;
        Ok(page.items().into_iter().map(Playlist::from).collect())
    }

    /// Fetches all playlists, albums, and stations in the user's library.
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport, authorization, or decoding failure.
    pub async fn playlists(&self, token: &OAuthToken) -> Result<Vec<Playlist>, ApiError> {
        let url = self.api_url(&["me", "library", "all"], &[("limit", "200")])?;
        let items: Vec<wire::LibraryItem> =
            self.all_pages(token, url, PageLimit::default()).await?;
        Ok(items
            .into_iter()
            .filter_map(wire::LibraryItem::into_playlist)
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
            let url = self.api_url(&["tracks"], &[("ids", &joined)])?;
            let batch: Vec<wire::WireTrack> = self.get_json(url, Some(token)).await?;
            tracks.extend(batch.into_iter().map(Track::from));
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
        let url = self.api_url(&["playlists", id.as_str()], &[("representation", "full")])?;
        let raw: wire::WirePlaylist = self.get_json(url, Some(token)).await?;
        let missing_ids: Vec<u64> = raw
            .tracks
            .iter()
            .filter_map(wire::WireTrack::missing_id)
            .collect();
        let mut by_id = HashMap::new();
        if !missing_ids.is_empty() {
            for track in self.fetch_tracks_by_ids(token, &missing_ids).await? {
                if let Some(num) = track.hydration_numeric_id() {
                    by_id.insert(num, track);
                }
            }
        }
        Ok(raw.into_hydrated_playlist(&by_id))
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
        let url = self.api_url(
            &["users", id.as_str(), "tracks"],
            &[("limit", "200"), ("representation", "")],
        )?;
        let raw: Vec<wire::WireTrack> = self.all_pages(token, url, PageLimit::default()).await?;
        Ok(raw.into_iter().map(Track::from).collect())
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
        let url = self.api_url(&["users", id.as_str(), "playlists"], &[("limit", "200")])?;
        let raw: Vec<wire::WirePlaylist> = self.all_pages(token, url, PageLimit::default()).await?;
        Ok(raw.into_iter().map(Playlist::from).collect())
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
        let url = if reposts_only {
            self.api_url(
                &["stream", "users", id.as_str(), "reposts"],
                &[("limit", "200")],
            )?
        } else {
            self.api_url(&["stream", "users", id.as_str()], &[("limit", "200")])?
        };
        let items: Vec<wire::FeedItem> = self.all_pages(token, url, PageLimit::default()).await?;
        let mut tracks = Vec::new();
        let mut playlists = Vec::new();
        for item in items {
            if let Some(track) = item.track {
                tracks.push(track.into());
            }
            if let Some(playlist) = item.playlist {
                playlists.push(playlist.into());
            }
        }
        Ok((tracks, playlists))
    }

    /// Fetches the user's listening history.
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport, authorization, or decoding failure.
    pub async fn history(&self, token: &OAuthToken) -> Result<Vec<Track>, ApiError> {
        let url = self.api_url(&["me", "play-history", "tracks"], &[("limit", "200")])?;
        let items: Vec<wire::FeedItem> = self.all_pages(token, url, PageLimit::default()).await?;
        Ok(items
            .into_iter()
            .filter_map(|item| item.track.map(Track::from))
            .collect())
    }

    /// Fetches the accounts followed by a user.
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport, authorization, or decoding failure.
    pub async fn following(&self, token: &OAuthToken, id: &UserId) -> Result<Vec<User>, ApiError> {
        let url = self.api_url(&["users", id.as_str(), "followings"], &[("limit", "200")])?;
        let raw: Vec<wire::WireUser> = self.all_pages(token, url, PageLimit::default()).await?;
        Ok(raw.into_iter().map(User::from).collect())
    }

    /// Returns an async stream yielding pages of favorited tracks. Dropping the
    /// stream immediately cancels any in-flight page request.
    pub fn favorites_stream(
        &self,
        token: OAuthToken,
        id: &UserId,
        limit: PageLimit,
    ) -> std::pin::Pin<Box<dyn futures::Stream<Item = Result<Vec<Track>, ApiError>> + Send + '_>>
    {
        let first_url = self.api_url(
            &["users", id.as_str(), "track_likes"],
            &[("limit", "200"), ("linked_partitioning", "1")],
        );
        let state = (first_url.map(Some), HashSet::new(), 0_usize, 0_usize);
        Box::pin(futures::stream::unfold(
            state,
            move |(next_res, mut visited, mut pages_fetched, mut items_fetched)| {
                let token = token.clone();
                async move {
                    let next_url = match next_res {
                        Ok(Some(url)) => url,
                        Ok(None) => return None,
                        Err(err) => {
                            return Some((
                                Err(err),
                                (Ok(None), visited, pages_fetched, items_fetched),
                            ));
                        }
                    };
                    if pages_fetched >= limit.max_pages || items_fetched >= limit.max_items {
                        return None;
                    }
                    if !visited.insert(next_url.as_str().to_owned()) {
                        return Some((
                            Err(ApiError::ProtocolViolation("pagination loop detected")),
                            (Ok(None), visited, pages_fetched, items_fetched),
                        ));
                    }
                    let page: wire::Page<wire::FeedItem> =
                        match self.get_json(next_url, Some(&token)).await {
                            Ok(page) => page,
                            Err(err) => {
                                return Some((
                                    Err(err),
                                    (Ok(None), visited, pages_fetched, items_fetched),
                                ));
                            }
                        };
                    pages_fetched = pages_fetched.saturating_add(1);
                    let next_href = page.next_href().map(ToOwned::to_owned);
                    let mut tracks: Vec<Track> = page
                        .items()
                        .into_iter()
                        .filter_map(|item| item.track.map(Track::from))
                        .collect();
                    let remaining = limit.max_items.saturating_sub(items_fetched);
                    if tracks.len() > remaining {
                        tracks.truncate(remaining);
                    }
                    items_fetched = items_fetched.saturating_add(tracks.len());
                    let next =
                        if pages_fetched >= limit.max_pages || items_fetched >= limit.max_items {
                            Ok(None)
                        } else if let Some(href) = next_href {
                            match self.validate_api_url(&href) {
                                Ok(url) if visited.contains(url.as_str()) => {
                                    Err(ApiError::ProtocolViolation("pagination loop detected"))
                                }
                                Ok(url) => Ok(Some(url)),
                                Err(err) => Err(err),
                            }
                        } else {
                            Ok(None)
                        };
                    Some((Ok(tracks), (next, visited, pages_fetched, items_fetched)))
                }
            },
        ))
    }

    /// Streams pages of favorited tracks to `on_page` until exhausted, capped by
    /// `limit`, or stopped early when `on_page` returns `false`.
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport, authorization, protocol, or decoding failure.
    pub async fn favorites_pages(
        &self,
        token: &OAuthToken,
        id: &UserId,
        limit: PageLimit,
        mut on_page: impl FnMut(Vec<Track>) -> bool,
    ) -> Result<(), ApiError> {
        let url = self.api_url(
            &["users", id.as_str(), "track_likes"],
            &[("limit", "200"), ("linked_partitioning", "1")],
        )?;
        self.visit_pages(token, url, limit, |items: Vec<wire::FeedItem>| {
            let tracks: Vec<Track> = items
                .into_iter()
                .filter_map(|item| item.track.map(Track::from))
                .collect();
            tracks.is_empty() || on_page(tracks)
        })
        .await
    }

    /// Fetches waveform amplitude samples for a track.
    ///
    /// # Errors
    /// Returns [`ApiError`] on invalid waveform host, transport, or decoding failure.
    pub async fn waveform(&self, track: &Track) -> Result<Vec<u32>, ApiError> {
        let Some(raw_url) = &track.waveform_url else {
            return Ok(Vec::new());
        };
        let url = validate_waveform_url(raw_url)?;
        let waveform: wire::WireWaveform = self.get_json(url, None).await?;
        Ok(waveform.samples)
    }

    /// Fetches comments for a track using the OAuth header first, falling back
    /// to a session-configured `client_id` only if authorization requires it.
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport, authorization, or decoding failure.
    pub async fn comments(
        &self,
        token: &OAuthToken,
        track_id: &TrackId,
    ) -> Result<Vec<Comment>, ApiError> {
        let url = self.api_url(
            &["tracks", track_id.as_str(), "comments"],
            &[("filter_replies", "0"), ("threaded", "1")],
        )?;
        let result: Result<wire::Page<wire::WireComment>, ApiError> =
            self.get_json(url, Some(token)).await;
        let page = match result {
            Ok(page) => page,
            Err(ApiError::Unauthorized | ApiError::Forbidden) => {
                let Some(client_id) = self.current_client_id() else {
                    return Err(ApiError::Forbidden);
                };
                let fallback_url = self.api_url(
                    &["tracks", track_id.as_str(), "comments"],
                    &[
                        ("filter_replies", "0"),
                        ("threaded", "1"),
                        ("client_id", &client_id),
                    ],
                )?;
                self.get_json(fallback_url, Some(token)).await?
            }
            Err(error) => return Err(error),
        };
        Ok(page.items().into_iter().map(Comment::from).collect())
    }

    /// Resolves a transcoding endpoint into a playable [`AudioStream`] URL.
    ///
    /// # Errors
    /// Returns [`ApiError`] if the transcoding URL or resolved media URL is
    /// untrusted, or if the API request fails.
    pub async fn resolve_transcoding(
        &self,
        token: &OAuthToken,
        track: &Track,
        transcoding: &Transcoding,
    ) -> Result<AudioStream, ApiError> {
        let mut url = self.validate_api_url(&transcoding.url)?;
        if let Some(auth) = &track.authorization
            && !url.query_pairs().any(|(k, _)| k == "track_authorization")
        {
            url.query_pairs_mut()
                .append_pair("track_authorization", auth);
        }
        let resolved: wire::WireStreamUrl = self.get_json(url, Some(token)).await?;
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
        let url = self.api_url(&["me", "play-history"], &[])?;
        let request = HttpRequest::post_json(url, serde_json::json!({ "track_urn": urn }))
            .with_header(AUTHORIZATION, Self::auth_header(token)?)
            .with_timeout(JSON_REQUEST_TIMEOUT);
        let _ = self.send_request(request).await?;
        Ok(())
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

mod wire {
    use super::{
        Comment, HashMap, Playlist, PlaylistId, PlaylistKind, StreamProtocol, StreamQuality, Track,
        TrackId, Transcoding, User, UserId,
    };
    use serde::Deserialize;

    fn canonical_key(id: Option<u64>, urn: Option<&str>) -> String {
        urn.map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| id.map(|value| value.to_string()))
            .unwrap_or_default()
    }

    #[derive(Clone, Debug, Default, Deserialize)]
    pub(super) struct WireUser {
        pub(super) id: Option<u64>,
        pub(super) urn: Option<String>,
        #[serde(default)]
        pub(super) username: String,
        pub(super) avatar_url: Option<String>,
        pub(super) followers_count: Option<u64>,
        pub(super) followings_count: Option<u64>,
        pub(super) track_count: Option<u64>,
    }

    impl From<WireUser> for User {
        fn from(wire: WireUser) -> Self {
            Self {
                id: UserId::from(canonical_key(wire.id, wire.urn.as_deref())),
                username: wire.username,
                avatar_url: wire.avatar_url,
                followers_count: wire.followers_count,
                followings_count: wire.followings_count,
                track_count: wire.track_count,
            }
        }
    }

    #[derive(Clone, Debug, Deserialize)]
    pub(super) struct WireFormat {
        #[serde(default)]
        pub(super) protocol: String,
        #[serde(default)]
        pub(super) mime_type: String,
    }

    #[derive(Clone, Debug, Deserialize)]
    pub(super) struct WireTranscoding {
        pub(super) url: String,
        pub(super) format: WireFormat,
        #[serde(default)]
        pub(super) quality: Option<String>,
    }

    impl TryFrom<WireTranscoding> for Transcoding {
        type Error = ();

        fn try_from(wire: WireTranscoding) -> Result<Self, Self::Error> {
            let protocol = match wire.format.protocol.as_str() {
                "progressive" => StreamProtocol::Progressive,
                "hls" => StreamProtocol::Hls,
                _ => return Err(()),
            };
            let quality = match wire.quality.as_deref() {
                Some("hq") => StreamQuality::High,
                _ => StreamQuality::Standard,
            };
            Ok(Self {
                url: wire.url,
                protocol,
                mime_type: wire.format.mime_type,
                quality,
            })
        }
    }

    #[derive(Clone, Debug, Default, Deserialize)]
    pub(super) struct WireMedia {
        #[serde(default)]
        pub(super) transcodings: Vec<WireTranscoding>,
    }

    #[derive(Clone, Debug, Deserialize)]
    pub(super) struct WireTrack {
        pub(super) id: Option<u64>,
        pub(super) urn: Option<String>,
        #[serde(default)]
        pub(super) title: String,
        #[serde(default)]
        pub(super) user: WireUser,
        pub(super) duration: Option<u64>,
        pub(super) artwork_url: Option<String>,
        pub(super) description: Option<String>,
        pub(super) genre: Option<String>,
        pub(super) playback_count: Option<u64>,
        pub(super) likes_count: Option<u64>,
        pub(super) reposts_count: Option<u64>,
        pub(super) comment_count: Option<u64>,
        pub(super) waveform_url: Option<String>,
        pub(super) track_authorization: Option<String>,
        pub(super) media: Option<WireMedia>,
    }

    impl WireTrack {
        pub(super) fn missing_id(&self) -> Option<u64> {
            (self.title.is_empty() && self.media.is_none())
                .then_some(self.id)
                .flatten()
        }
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
                id: TrackId::from(canonical_key(wire.id, wire.urn.as_deref())),
                numeric_id: wire.id,
                urn: wire.urn.unwrap_or_default(),
                title: wire.title,
                user: wire.user.into(),
                duration: wire.duration,
                artwork_url: wire.artwork_url,
                description: wire.description,
                genre: wire.genre,
                playback_count: wire.playback_count,
                likes_count: wire.likes_count,
                reposts_count: wire.reposts_count,
                comment_count: wire.comment_count,
                waveform_url: wire.waveform_url,
                authorization: wire.track_authorization,
                transcodings,
            }
        }
    }

    #[derive(Clone, Debug, Deserialize)]
    pub(super) struct WirePlaylist {
        pub(super) id: Option<u64>,
        pub(super) urn: Option<String>,
        #[serde(default)]
        pub(super) title: String,
        pub(super) user: Option<WireUser>,
        pub(super) artwork_url: Option<String>,
        pub(super) calculated_artwork_url: Option<String>,
        pub(super) track_count: Option<u64>,
        pub(super) is_album: Option<bool>,
        pub(super) kind: Option<String>,
        #[serde(default)]
        pub(super) tracks: Vec<WireTrack>,
    }

    impl WirePlaylist {
        fn classify_kind(kind: Option<&str>, is_album: Option<bool>) -> PlaylistKind {
            if kind == Some("system-playlist") {
                PlaylistKind::SystemPlaylist
            } else if is_album.unwrap_or(false) {
                PlaylistKind::Album
            } else {
                PlaylistKind::Playlist
            }
        }

        pub(super) fn into_hydrated_playlist(self, by_id: &HashMap<u64, Track>) -> Playlist {
            let kind = Self::classify_kind(self.kind.as_deref(), self.is_album);
            let tracks = self
                .tracks
                .into_iter()
                .filter_map(|raw| {
                    if let Some(id) = raw.missing_id() {
                        by_id.get(&id).cloned()
                    } else if raw.title.is_empty() && raw.media.is_none() {
                        None
                    } else {
                        Some(raw.into())
                    }
                })
                .collect();
            Playlist {
                id: PlaylistId::from(canonical_key(self.id, self.urn.as_deref())),
                title: self.title,
                user: self.user.map(User::from),
                artwork_url: self.artwork_url,
                calculated_artwork_url: self.calculated_artwork_url,
                track_count: self.track_count,
                kind,
                tracks,
            }
        }
    }

    impl From<WirePlaylist> for Playlist {
        fn from(wire: WirePlaylist) -> Self {
            let kind = WirePlaylist::classify_kind(wire.kind.as_deref(), wire.is_album);
            let tracks = wire
                .tracks
                .into_iter()
                .filter(|t| !t.title.is_empty() || t.media.is_some())
                .map(Track::from)
                .collect();
            Self {
                id: PlaylistId::from(canonical_key(wire.id, wire.urn.as_deref())),
                title: wire.title,
                user: wire.user.map(User::from),
                artwork_url: wire.artwork_url,
                calculated_artwork_url: wire.calculated_artwork_url,
                track_count: wire.track_count,
                kind,
                tracks,
            }
        }
    }

    #[derive(Clone, Debug, Deserialize)]
    pub(super) struct WireComment {
        pub(super) id: Option<u64>,
        #[serde(default)]
        pub(super) body: String,
        pub(super) timestamp: Option<u64>,
        #[serde(default)]
        pub(super) user: WireUser,
    }

    impl From<WireComment> for Comment {
        fn from(wire: WireComment) -> Self {
            Self {
                id: wire.id,
                body: wire.body,
                timestamp: wire.timestamp,
                user: wire.user.into(),
            }
        }
    }

    #[derive(Deserialize)]
    #[serde(untagged)]
    pub(super) enum Page<T> {
        Paginated {
            collection: Vec<T>,
            next_href: Option<String>,
        },
        Direct(Vec<T>),
    }

    impl<T> Page<T> {
        pub(super) fn items(self) -> Vec<T> {
            match self {
                Self::Paginated { collection, .. } | Self::Direct(collection) => collection,
            }
        }

        pub(super) fn next_href(&self) -> Option<&str> {
            match self {
                Self::Paginated { next_href, .. } => next_href.as_deref(),
                Self::Direct(_) => None,
            }
        }
    }

    #[derive(Deserialize)]
    pub(super) struct FeedItem {
        pub(super) track: Option<WireTrack>,
        pub(super) playlist: Option<WirePlaylist>,
    }

    #[derive(Deserialize)]
    pub(super) struct LibraryItem {
        pub(super) playlist: Option<WirePlaylist>,
        pub(super) system_playlist: Option<WirePlaylist>,
    }

    impl LibraryItem {
        pub(super) fn into_playlist(self) -> Option<Playlist> {
            if let Some(playlist) = self.playlist {
                return Some(playlist.into());
            }
            let mut system = self.system_playlist?;
            system.kind = Some("system-playlist".into());
            Some(system.into())
        }
    }

    #[derive(Deserialize)]
    pub(super) struct WireWaveform {
        #[serde(default)]
        pub(super) samples: Vec<u32>,
    }

    #[derive(Deserialize)]
    pub(super) struct WireStreamUrl {
        pub(super) url: String,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_media_and_waveform_hosts_strictly() {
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

        assert!(validate_waveform_url("https://wave.sndcdn.com/abc.json").is_ok());
        assert!(validate_waveform_url("https://evil.example/abc.json").is_err());
    }

    #[test]
    fn transcodings_prefer_progressive_then_aac_hls() {
        let track = Track {
            id: TrackId::from("1"),
            numeric_id: Some(1),
            urn: String::new(),
            title: "Test".into(),
            user: User {
                id: UserId::from("1"),
                username: "artist".into(),
                avatar_url: None,
                followers_count: None,
                followings_count: None,
                track_count: None,
            },
            duration: None,
            artwork_url: None,
            description: None,
            genre: None,
            playback_count: None,
            likes_count: None,
            reposts_count: None,
            comment_count: None,
            waveform_url: None,
            authorization: None,
            transcodings: vec![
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
            ],
        };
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
