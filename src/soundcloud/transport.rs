//! Async HTTP transport seam (`HttpTransport`), production `ReqwestTransport`,
//! and deterministic `FakeTransport` for offline testing.
use std::collections::VecDeque;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Mutex, OnceLock};
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use futures::{Stream, StreamExt as _};
use http::Method;
use http::header::{HeaderName, HeaderValue};
use url::{Host, Url};

use super::types::{ApiError, TransportErrorKind};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const READ_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_REDIRECT_HOPS: usize = 5;
const MAX_RETRY_AFTER: Duration = Duration::from_secs(10);
const STREAM_CHANNEL_CAPACITY: usize = 16;

/// Boxed async byte stream returned by streaming HTTP responses.
pub type ByteStream = Pin<Box<dyn Stream<Item = Result<Bytes, TransportError>> + Send>>;

/// Boxed future returned by [`HttpTransport::send`].
pub type TransportFuture<'a> =
    Pin<Box<dyn Future<Output = Result<HttpResponse, TransportError>> + Send + 'a>>;

/// Structured error produced by an [`HttpTransport`] implementation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransportError {
    pub kind: TransportErrorKind,
    pub message: String,
}

impl TransportError {
    #[must_use]
    pub fn new(kind: TransportErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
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
        let sanitized = error.to_string();
        Self {
            kind,
            message: sanitized,
        }
    }
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for TransportError {}

impl From<TransportError> for ApiError {
    fn from(error: TransportError) -> Self {
        Self::Network(error.kind)
    }
}

/// Transport-agnostic HTTP request.
#[derive(Clone, Debug)]
pub struct HttpRequest {
    pub method: Method,
    pub url: Url,
    pub headers: Vec<(HeaderName, HeaderValue)>,
    pub json_body: Option<serde_json::Value>,
    pub timeout: Option<Duration>,
}

impl HttpRequest {
    #[must_use]
    pub const fn get(url: Url) -> Self {
        Self {
            method: Method::GET,
            url,
            headers: Vec::new(),
            json_body: None,
            timeout: None,
        }
    }

    #[must_use]
    pub const fn post_json(url: Url, body: serde_json::Value) -> Self {
        Self {
            method: Method::POST,
            url,
            headers: Vec::new(),
            json_body: Some(body),
            timeout: None,
        }
    }

    #[must_use]
    pub fn with_header(mut self, name: HeaderName, value: HeaderValue) -> Self {
        self.headers.push((name, value));
        self
    }

    #[must_use]
    pub const fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }
}

/// Response body that can be buffered or streamed incrementally.
pub enum HttpBody {
    Bytes(Bytes),
    Stream(ByteStream),
}

impl fmt::Debug for HttpBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bytes(bytes) => f
                .debug_tuple("HttpBody::Bytes")
                .field(&bytes.len())
                .finish(),
            Self::Stream(_) => f.write_str("HttpBody::Stream(..)"),
        }
    }
}

impl HttpBody {
    /// Collects the entire body into memory.
    ///
    /// # Errors
    /// Returns [`TransportError`] if streaming the response fails.
    pub async fn into_bytes(self) -> Result<Bytes, TransportError> {
        match self {
            Self::Bytes(bytes) => Ok(bytes),
            Self::Stream(mut stream) => {
                let mut out = Vec::new();
                while let Some(chunk) = stream.next().await {
                    let bytes = chunk?;
                    out.extend_from_slice(&bytes);
                }
                Ok(Bytes::from(out))
            }
        }
    }

    /// Converts the body into an async stream of chunks.
    pub fn into_stream(self) -> ByteStream {
        match self {
            Self::Bytes(bytes) => {
                if bytes.is_empty() {
                    Box::pin(futures::stream::empty())
                } else {
                    Box::pin(futures::stream::once(async move { Ok(bytes) }))
                }
            }
            Self::Stream(stream) => stream,
        }
    }
}

/// Transport-agnostic HTTP response.
#[derive(Debug)]
pub struct HttpResponse {
    pub status: u16,
    pub final_url: Url,
    pub content_length: Option<u64>,
    pub accept_ranges: bool,
    pub retry_after: Option<Duration>,
    pub body: HttpBody,
}

impl HttpResponse {
    /// Constructs a buffered HTTP response (convenient for tests).
    #[must_use]
    pub fn buffered(status: u16, final_url: Url, body: impl Into<Bytes>) -> Self {
        let bytes = body.into();
        let content_length = u64::try_from(bytes.len()).ok();
        Self {
            status,
            final_url,
            content_length,
            accept_ranges: false,
            retry_after: None,
            body: HttpBody::Bytes(bytes),
        }
    }

    #[must_use]
    pub const fn with_retry_after(mut self, retry_after: Duration) -> Self {
        self.retry_after = Some(retry_after);
        self
    }

    #[must_use]
    pub const fn with_accept_ranges(mut self, accept_ranges: bool) -> Self {
        self.accept_ranges = accept_ranges;
        self
    }
}

/// Async HTTP transport abstraction isolating network I/O from domain logic.
pub trait HttpTransport: Send + Sync {
    fn send(&self, request: HttpRequest) -> TransportFuture<'_>;
}

/// Validates that a redirect target uses `https`, has no userinfo or explicit
/// port, and points to a domain name rather than a raw IP literal.
#[must_use]
pub fn is_safe_https_domain_url(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && matches!(url.host(), Some(Host::Domain(domain)) if !domain.is_empty())
}

fn parse_retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let raw = headers.get(reqwest::header::RETRY_AFTER)?.to_str().ok()?;
    let seconds = raw.trim().parse::<u64>().ok()?;
    Some(Duration::from_secs(seconds).min(MAX_RETRY_AFTER))
}

fn header_accepts_byte_ranges(headers: &reqwest::header::HeaderMap) -> bool {
    headers
        .get(reqwest::header::ACCEPT_RANGES)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("bytes"))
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

fn shared_tokio_runtime() -> Result<&'static tokio::runtime::Runtime, TransportError> {
    static RUNTIME: OnceLock<Result<tokio::runtime::Runtime, String>> = OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("soundcumulus-net")
                .enable_all()
                .build()
                .map_err(|error| error.to_string())
        })
        .as_ref()
        .map_err(|message| TransportError::new(TransportErrorKind::Other, message.clone()))
}

/// Sleeps for `duration` using the shared Tokio timer so it works on any async
/// executor (including GPUI's `smol` executor) and aborts cleanly when dropped.
pub(crate) async fn sleep_abortable(duration: Duration) {
    if duration.is_zero() {
        return;
    }
    if let Ok(runtime) = shared_tokio_runtime() {
        let _ = AbortOnDrop(runtime.handle().spawn(tokio::time::sleep(duration))).await;
    }
}

/// Production [`HttpTransport`] backed by async `reqwest` on a shared Tokio
/// reactor with abort-on-drop cancellation.
#[derive(Clone, Debug)]
pub struct ReqwestTransport {
    client: reqwest::Client,
}

impl ReqwestTransport {
    /// Creates a new `ReqwestTransport` configured with connect/read timeouts
    /// and a strict HTTPS-only domain redirect policy.
    ///
    /// # Errors
    /// Returns [`TransportError`] if the underlying HTTP client or Tokio
    /// runtime cannot be initialized.
    pub fn new() -> Result<Self, TransportError> {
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
        let client = reqwest::Client::builder()
            .user_agent("SoundCumulus/0.1")
            .connect_timeout(CONNECT_TIMEOUT)
            .read_timeout(READ_TIMEOUT)
            .redirect(redirect_policy)
            .build()
            .map_err(|error| TransportError::from_reqwest(&error.without_url()))?;
        Ok(Self { client })
    }
}

async fn pump_response_stream(
    response: reqwest::Response,
    tx: tokio::sync::mpsc::Sender<Result<Bytes, TransportError>>,
) {
    let mut stream = response.bytes_stream();
    while let Some(item) = stream.next().await {
        let mapped = item.map_err(|error| TransportError::from_reqwest(&error.without_url()));
        if tx.send(mapped).await.is_err() {
            break;
        }
    }
}

impl HttpTransport for ReqwestTransport {
    fn send(&self, request: HttpRequest) -> TransportFuture<'_> {
        let client = self.client.clone();
        Box::pin(async move {
            let runtime = shared_tokio_runtime()?;
            let handle = runtime.handle().clone();
            let join = AbortOnDrop(handle.spawn(async move {
                let mut builder = client.request(request.method, request.url);
                for (name, value) in request.headers {
                    builder = builder.header(name, value);
                }
                if let Some(json_body) = request.json_body {
                    builder = builder.json(&json_body);
                }
                if let Some(timeout) = request.timeout {
                    builder = builder.timeout(timeout);
                }
                let response = builder
                    .send()
                    .await
                    .map_err(|error| TransportError::from_reqwest(&error.without_url()))?;
                let status = response.status().as_u16();
                let final_url = response.url().clone();
                let content_length = response.content_length();
                let accept_ranges = header_accepts_byte_ranges(response.headers());
                let retry_after = parse_retry_after(response.headers());
                let (tx, rx) = tokio::sync::mpsc::channel(STREAM_CHANNEL_CAPACITY);
                let pump = tokio::spawn(pump_response_stream(response, tx));
                let body_stream: ByteStream = Box::pin(futures::stream::unfold(
                    (rx, StreamPumpGuard(pump)),
                    |(mut rx, guard)| async move {
                        let item = rx.recv().await?;
                        Some((item, (rx, guard)))
                    },
                ));
                Ok(HttpResponse {
                    status,
                    final_url,
                    content_length,
                    accept_ranges,
                    retry_after,
                    body: HttpBody::Stream(body_stream),
                })
            }));
            join.await.unwrap_or_else(|_| {
                Err(TransportError::new(
                    TransportErrorKind::Other,
                    "network request cancelled",
                ))
            })
        })
    }
}

/// Recorded request metadata captured by [`FakeTransport`] for test assertions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedRequest {
    pub method: Method,
    pub url: Url,
    pub headers: Vec<(String, String)>,
    pub json_body: Option<serde_json::Value>,
}

impl RecordedRequest {
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

type FakeHandler = Box<dyn Fn(&HttpRequest) -> Result<HttpResponse, TransportError> + Send + Sync>;

/// Deterministic in-memory [`HttpTransport`] for offline tests.
pub struct FakeTransport {
    responses: Mutex<VecDeque<Result<HttpResponse, TransportError>>>,
    handler: Option<FakeHandler>,
    recorded: Mutex<Vec<RecordedRequest>>,
}

impl Default for FakeTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeTransport {
    #[must_use]
    pub fn new() -> Self {
        Self {
            responses: Mutex::new(VecDeque::new()),
            handler: None,
            recorded: Mutex::new(Vec::new()),
        }
    }

    #[must_use]
    pub fn with_handler(
        handler: impl Fn(&HttpRequest) -> Result<HttpResponse, TransportError> + Send + Sync + 'static,
    ) -> Self {
        Self {
            responses: Mutex::new(VecDeque::new()),
            handler: Some(Box::new(handler)),
            recorded: Mutex::new(Vec::new()),
        }
    }

    pub fn push(&self, response: Result<HttpResponse, TransportError>) {
        if let Ok(mut queue) = self.responses.lock() {
            queue.push_back(response);
        }
    }

    pub fn push_json(&self, url: &str, status: u16, json: &str) {
        if let Ok(parsed) = Url::parse(url) {
            self.push(Ok(HttpResponse::buffered(
                status,
                parsed,
                Bytes::copy_from_slice(json.as_bytes()),
            )));
        }
    }

    #[must_use]
    pub fn recorded_requests(&self) -> Vec<RecordedRequest> {
        self.recorded.lock().map_or_default(|log| log.clone())
    }

    #[must_use]
    pub fn request_count(&self) -> usize {
        self.recorded.lock().map_or(0, |log| log.len())
    }
}

impl HttpTransport for FakeTransport {
    fn send(&self, request: HttpRequest) -> TransportFuture<'_> {
        let recorded = RecordedRequest {
            method: request.method.clone(),
            url: request.url.clone(),
            headers: request
                .headers
                .iter()
                .map(|(k, v)| (k.as_str().to_owned(), v.to_str().unwrap_or("").to_owned()))
                .collect(),
            json_body: request.json_body.clone(),
        };
        if let Ok(mut log) = self.recorded.lock() {
            log.push(recorded);
        }
        let outcome = self.handler.as_ref().map_or_else(
            || {
                self.responses.lock().map_or_else(
                    |_| {
                        Err(TransportError::new(
                            TransportErrorKind::Other,
                            "fake transport mutex poisoned",
                        ))
                    },
                    |mut queue| {
                        queue.pop_front().unwrap_or_else(|| {
                            Err(TransportError::new(
                                TransportErrorKind::Other,
                                format!("unexpected request to {}", request.url),
                            ))
                        })
                    },
                )
            },
            |handler| handler(&request),
        );
        Box::pin(async move { outcome })
    }
}
