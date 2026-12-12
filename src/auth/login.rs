//! Ephemeral, locked-down `SoundCloud` sign-in hosted via `gpui-webview` (`Wry`).
use futures::channel::mpsc;
use gpui_kit::{App, AppContext as _, Entity, Window};
use gpui_webview::WebView;
use url::{Host, Url};
use wry::{NewWindowResponse, PageLoadEvent, Theme, WebContext, WebViewBuilder};

use super::LoginError;
use crate::soundcloud::OAuthToken;

const SIGNIN_URL: &str = "https://soundcloud.com/signin";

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

fn is_soundcloud_domain(domain: Option<&str>) -> bool {
    domain.is_some_and(|domain| {
        let trimmed = domain.trim_start_matches('.');
        host_matches_suffix(trimmed, "soundcloud.com")
    })
}

fn is_safe_https_url(raw: &str) -> bool {
    let Ok(url) = Url::parse(raw) else {
        return false;
    };
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(url.host(), Some(Host::Domain(host)) if !host.is_empty())
}

/// Validates whether a navigation inside the embedded sign-in `WebView` is permitted.
///
/// Allows HTTPS domain URLs plus internal frame URLs
/// (`about:blank`, `about:srcdoc`, `blob:https://...`)
/// so `SoundCloud`'s login widget, bot checks, and third-party OAuth iframes work
/// while blocking plaintext HTTP, local files, `javascript:`, IP literals, and external OS URI schemes.
#[must_use]
pub fn is_allowed_navigation_url(raw: &str) -> bool {
    if matches!(raw, "about:blank" | "about:srcdoc") {
        return true;
    }
    if let Some(inner) = raw.strip_prefix("blob:") {
        return is_safe_https_url(inner);
    }
    is_safe_https_url(raw)
}

fn is_allowed_popup_url(raw: &str) -> bool {
    raw == "about:blank" || is_safe_https_url(raw)
}

pub struct LoginView {
    view: Entity<WebView>,
    _web_context: WebContext,
    last_visible: Option<bool>,
}

impl LoginView {
    /// Creates an ephemeral, incognito `SoundCloud` sign-in webview
    /// with safe-scheme navigation, OAuth popup support, download blocking,
    /// and page-load notifications.
    ///
    /// # Errors
    /// Returns [`LoginError::WebViewInit`] if the platform webview fails to initialize.
    pub fn new(
        window: &mut Window,
        cx: &mut App,
    ) -> Result<(Self, mpsc::UnboundedReceiver<()>), LoginError> {
        let (tx, rx) = mpsc::unbounded();
        let mut web_context = WebContext::default();
        let builder = WebViewBuilder::new_with_web_context(&mut web_context)
            .with_incognito(true)
            .with_url(SIGNIN_URL)
            .with_navigation_handler(|url| is_allowed_navigation_url(&url))
            .with_download_started_handler(|_, _| false)
            .with_new_window_req_handler(|url, _| {
                if is_allowed_popup_url(&url) {
                    NewWindowResponse::Allow
                } else {
                    NewWindowResponse::Deny
                }
            })
            .with_on_page_load_handler(move |event, _| {
                if matches!(event, PageLoadEvent::Finished) {
                    let _ = tx.unbounded_send(());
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
    use super::{is_allowed_navigation_url, is_allowed_popup_url, is_soundcloud_domain};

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
    fn navigation_filter_permits_https_and_frames_and_blocks_unsafe_schemes() {
        assert!(is_allowed_navigation_url("about:blank"));
        assert!(is_allowed_navigation_url("about:srcdoc"));
        assert!(is_allowed_navigation_url(
            "blob:https://soundcloud.com/1234-5678"
        ));
        assert!(is_allowed_navigation_url("https://soundcloud.com/signin"));
        assert!(is_allowed_navigation_url(
            "https://geo.captcha-delivery.com/captcha/"
        ));
        assert!(is_allowed_navigation_url(
            "https://accounts.google.com/o/oauth2/auth"
        ));
        assert!(is_allowed_navigation_url(
            "https://appleid.apple.com/auth/authorize"
        ));

        assert!(!is_allowed_navigation_url("http://soundcloud.com/signin"));
        assert!(!is_allowed_navigation_url(
            "blob:http://soundcloud.com/1234"
        ));
        assert!(!is_allowed_navigation_url("file:///etc/passwd"));
        assert!(!is_allowed_navigation_url("javascript:alert(1)"));
        assert!(!is_allowed_navigation_url("mailto:test@example.com"));
        assert!(!is_allowed_navigation_url("https://127.0.0.1/signin"));
        assert!(!is_allowed_navigation_url(
            "https://user@soundcloud.com/signin"
        ));

        assert!(is_allowed_popup_url("about:blank"));
        assert!(is_allowed_popup_url(
            "https://accounts.google.com/o/oauth2/auth"
        ));
        assert!(!is_allowed_popup_url("about:srcdoc"));
        assert!(!is_allowed_popup_url("http://accounts.google.com/"));
        assert!(!is_allowed_popup_url("file:///etc/passwd"));
    }
}
