//! Ephemeral, locked-down `SoundCloud` sign-in hosted via `gpui-webview` (`Wry`).
use futures::channel::mpsc;
use gpui_kit::{App, AppContext as _, Entity, Window};
use gpui_webview::WebView;
use url::{Host, Url};
use wry::{NewWindowResponse, PageLoadEvent, Theme, WebContext, WebViewBuilder};

use super::LoginError;
use crate::soundcloud::OAuthToken;

const SIGNIN_URL: &str = "https://soundcloud.com/signin";

const ALLOWED_LOGIN_HOST_SUFFIXES: &[&str] = &[
    "soundcloud.com",
    "sndcdn.com",
    "accounts.google.com",
    "appleid.apple.com",
    "facebook.com",
    "fbcdn.net",
    "challenges.cloudflare.com",
    "hcaptcha.com",
    "recaptcha.net",
    "gstatic.com",
    "datadome.co",
];

/// Events pushed from the embedded sign-in `WebView` without main-thread polling.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoginWebEvent {
    PageFinished(String),
    RedirectInPlace(String),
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

pub(crate) fn is_soundcloud_domain(domain: Option<&str>) -> bool {
    domain.is_some_and(|domain| {
        let trimmed = domain.trim_start_matches('.');
        host_matches_suffix(trimmed, "soundcloud.com")
    })
}

/// Checks whether a URL is a `SoundCloud` HTTPS page.
#[must_use]
pub fn is_soundcloud_page_url(raw: &str) -> bool {
    Url::parse(raw).is_ok_and(|url| url.scheme() == "https" && is_soundcloud_domain(url.host_str()))
}

/// Validates whether top-level navigation or popup redirection is permitted inside
/// the embedded sign-in `WebView`.
#[must_use]
pub fn is_allowed_navigation_url(raw: &str) -> bool {
    if raw == "about:blank" {
        return true;
    }
    let Ok(url) = Url::parse(raw) else {
        return false;
    };
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return false;
    }
    let Some(Host::Domain(host)) = url.host() else {
        return false;
    };
    ALLOWED_LOGIN_HOST_SUFFIXES
        .iter()
        .any(|suffix| host_matches_suffix(host, suffix))
}

pub struct LoginView {
    view: Entity<WebView>,
    _web_context: WebContext,
    last_visible: Option<bool>,
}

impl LoginView {
    /// Creates an ephemeral, incognito `SoundCloud` sign-in webview with
    /// navigation, popup, and download restrictions plus event-driven page load
    /// notifications.
    ///
    /// # Errors
    /// Returns [`LoginError::WebViewInit`] if the platform webview fails to initialize.
    pub fn new(
        window: &mut Window,
        cx: &mut App,
    ) -> Result<(Self, mpsc::UnboundedReceiver<LoginWebEvent>), LoginError> {
        let (tx, rx) = mpsc::unbounded();
        let load_tx = tx.clone();
        let popup_tx = tx;
        let mut web_context = WebContext::default();
        let builder = WebViewBuilder::new_with_web_context(&mut web_context)
            .with_incognito(true)
            .with_url(SIGNIN_URL)
            .with_navigation_handler(|url| is_allowed_navigation_url(&url))
            .with_download_started_handler(|_, _| false)
            .with_new_window_req_handler(move |url, _| {
                if is_allowed_navigation_url(&url) {
                    let _ = popup_tx.unbounded_send(LoginWebEvent::RedirectInPlace(url));
                }
                NewWindowResponse::Deny
            })
            .with_on_page_load_handler(move |event, url| {
                if matches!(event, PageLoadEvent::Finished) {
                    let _ = load_tx.unbounded_send(LoginWebEvent::PageFinished(url));
                }
            });
        let webview = WebView::build(builder, window, cx)
            .map_err(|error| LoginError::WebViewInit(error.to_string()))?;
        let _ = webview.set_theme(Theme::Dark);
        let view = cx.new(|_| webview);
        Ok((
            Self {
                view,
                _web_context: web_context,
                last_visible: Some(true),
            },
            rx,
        ))
    }

    #[must_use]
    pub fn view(&self) -> Entity<WebView> {
        self.view.clone()
    }

    pub fn load_url(&self, url: &str, cx: &App) {
        if is_allowed_navigation_url(url) {
            let _ = self.view.read(cx).raw().load_url(url);
        }
    }

    #[must_use]
    pub fn oauth_token(&self, cx: &App) -> Option<OAuthToken> {
        let cookies = self.view.read(cx).raw().cookies().ok()?;
        cookies.into_iter().find_map(|cookie| {
            let value = cookie.value();
            (cookie.name() == "oauth_token"
                && !value.is_empty()
                && is_soundcloud_domain(cookie.domain()))
            .then(|| OAuthToken::from(value.to_owned()))
        })
    }

    pub fn set_visible(&mut self, visible: bool, cx: &App) {
        if self.last_visible == Some(visible) {
            return;
        }
        self.last_visible = Some(visible);
        let _ = self.view.read(cx).set_visible(visible);
    }
}

#[cfg(test)]
mod tests {
    use super::{is_allowed_navigation_url, is_soundcloud_domain, is_soundcloud_page_url};

    #[test]
    fn matches_only_soundcloud_cookie_domains() {
        assert!(is_soundcloud_domain(Some("soundcloud.com")));
        assert!(is_soundcloud_domain(Some(".soundcloud.com")));
        assert!(is_soundcloud_domain(Some("api-v2.soundcloud.com")));
        assert!(is_soundcloud_domain(Some(".SoundCloud.COM")));
        assert!(!is_soundcloud_domain(Some("evilsoundcloud.com")));
        assert!(!is_soundcloud_domain(Some("soundcloud.com.evil.test")));
        assert!(!is_soundcloud_domain(None));
    }

    #[test]
    fn navigation_allowlist_permits_soundcloud_and_idps_and_blocks_unsafe_urls() {
        assert!(is_allowed_navigation_url("about:blank"));
        assert!(is_allowed_navigation_url("https://soundcloud.com/signin"));
        assert!(is_allowed_navigation_url(
            "https://secure.soundcloud.com/connect"
        ));
        assert!(is_allowed_navigation_url(
            "https://accounts.google.com/o/oauth2/auth"
        ));
        assert!(is_allowed_navigation_url(
            "https://appleid.apple.com/auth/authorize"
        ));
        assert!(is_allowed_navigation_url(
            "https://challenges.cloudflare.com/turnstile"
        ));

        assert!(!is_allowed_navigation_url("http://soundcloud.com/signin"));
        assert!(!is_allowed_navigation_url("file:///etc/passwd"));
        assert!(!is_allowed_navigation_url("javascript:alert(1)"));
        assert!(!is_allowed_navigation_url("https://evilsoundcloud.com/"));
        assert!(!is_allowed_navigation_url(
            "https://soundcloud.com.evil.test/"
        ));
        assert!(!is_allowed_navigation_url("https://127.0.0.1/signin"));
        assert!(!is_allowed_navigation_url(
            "https://user@soundcloud.com/signin"
        ));
        assert!(!is_allowed_navigation_url(
            "https://soundcloud.com:8443/signin"
        ));

        assert!(is_soundcloud_page_url("https://soundcloud.com/discover"));
        assert!(!is_soundcloud_page_url("https://accounts.google.com/"));
    }
}
