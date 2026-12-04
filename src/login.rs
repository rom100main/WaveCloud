//! Cross-platform `SoundCloud` sign-in hosted via `gpui-webview` (`Wry`).
use std::path::PathBuf;

use gpui_kit::{App, AppContext as _, Entity, Window};
use gpui_webview::WebView;
use wry::{Theme, WebContext, WebViewBuilder};

const SIGNIN_URL: &str = "https://soundcloud.com/signin";

fn webview_data_dir() -> Option<PathBuf> {
    let dir = dirs::data_local_dir()?.join("SoundCumulus").join("webview");
    if std::fs::create_dir_all(&dir).is_err() {
        return None;
    }
    Some(dir)
}

fn is_soundcloud_domain(domain: Option<&str>) -> bool {
    domain.is_some_and(|domain| {
        let trimmed = domain.trim_start_matches('.');
        trimmed.eq_ignore_ascii_case("soundcloud.com")
            || trimmed.to_ascii_lowercase().ends_with(".soundcloud.com")
    })
}

pub struct LoginView {
    pub view: Entity<WebView>,
    _web_context: WebContext,
}

impl LoginView {
    pub fn new(window: &mut Window, cx: &mut App) -> Result<Self, String> {
        let mut web_context = WebContext::new(webview_data_dir());
        let builder = WebViewBuilder::new_with_web_context(&mut web_context).with_url(SIGNIN_URL);
        let webview = WebView::build(builder, window, cx)
            .map_err(|error| format!("Couldn’t open sign-in: {error}"))?;
        let _ = webview.set_theme(Theme::Dark);
        let view = cx.new(|_| webview);
        Ok(Self {
            view,
            _web_context: web_context,
        })
    }

    pub fn oauth_token(&self, cx: &App) -> Option<String> {
        let cookies = self.view.read(cx).raw().cookies().ok()?;
        cookies.into_iter().find_map(|cookie| {
            let value = cookie.value();
            (cookie.name() == "oauth_token"
                && !value.is_empty()
                && is_soundcloud_domain(cookie.domain()))
            .then(|| value.to_owned())
        })
    }

    pub fn set_visible(&self, visible: bool, cx: &App) {
        let _ = self.view.read(cx).set_visible(visible);
    }

    pub fn clear_session(window: &mut Window, cx: &mut App) {
        let mut web_context = WebContext::new(webview_data_dir());
        let builder = WebViewBuilder::new_with_web_context(&mut web_context)
            .with_visible(false)
            .with_url("about:blank");
        let Ok(webview) = WebView::build(builder, window, cx) else {
            return;
        };
        if let Ok(cookies) = webview.raw().cookies() {
            for cookie in cookies {
                if is_soundcloud_domain(cookie.domain()) {
                    let _ = webview.raw().delete_cookie(&cookie);
                }
            }
        }
        drop(webview);
    }
}

#[cfg(test)]
mod tests {
    use super::is_soundcloud_domain;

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
}
