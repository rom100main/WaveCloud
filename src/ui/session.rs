use std::time::Duration;

use futures::StreamExt as _;
use gpui_kit::{Context, Window};

use super::catalog::dedup_by_key;
use super::{BrowseState, SessionState, SoundCumulus};
use crate::auth::{LoginView, LoginWebEvent, is_soundcloud_page_url};
use crate::soundcloud::{ApiError, OAuthToken};

impl SoundCumulus {
    /// Attempts to restore a previously saved session from [`TokenStore`]
    /// without instantiating an embedded `WebView`. Returns `true` if a saved
    /// token was found and connection started.
    pub fn restore_saved_session(&mut self, cx: &mut Context<Self>) -> bool {
        if let Ok(Some(token)) = self.token_store.load() {
            self.connect(token, cx);
            true
        } else {
            false
        }
    }

    fn handle_login_event(&mut self, event: LoginWebEvent, cx: &mut Context<Self>) -> bool {
        let Some(login) = &self.login else {
            return false;
        };
        match event {
            LoginWebEvent::RedirectInPlace(url) => {
                login.load_url(&url, cx);
                false
            }
            LoginWebEvent::PageFinished(url) => {
                if !is_soundcloud_page_url(&url) || self.browse.loading {
                    return false;
                }
                if let Some(token) = login.oauth_token(cx) {
                    self.finish_login_with_token(token, cx);
                    return false;
                }
                !url.contains("/signin")
            }
        }
    }

    fn check_deferred_login_token(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(login) = &self.login else {
            return true;
        };
        if !self.browse.loading
            && let Some(token) = login.oauth_token(cx)
        {
            self.finish_login_with_token(token, cx);
            return true;
        }
        false
    }

    pub fn start_login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (login, mut events) = match LoginView::new(window, cx) {
            Ok(pair) => pair,
            Err(error) => {
                self.session.status = Some(error.to_string());
                cx.notify();
                return;
            }
        };
        self.login = Some(login);
        self.session.status = None;
        self.login_poll_task = Some(cx.spawn(async move |this, cx| {
            while let Some(event) = events.next().await {
                let schedule_recheck = this
                    .update(cx, |this, cx| this.handle_login_event(event, cx))
                    .unwrap_or(false);
                if schedule_recheck {
                    cx.background_executor()
                        .timer(Duration::from_millis(500))
                        .await;
                    let done = this
                        .update(cx, Self::check_deferred_login_token)
                        .unwrap_or(true);
                    if done {
                        break;
                    }
                }
            }
        }));
        cx.notify();
    }

    fn finish_login_with_token(&mut self, token: OAuthToken, cx: &mut Context<Self>) {
        self.login = None;
        self.login_poll_task = None;
        self.connect(token, cx);
    }

    pub(super) fn connect(&mut self, token: OAuthToken, cx: &mut Context<Self>) {
        let generation = self.auth_generation.bump();
        self.browse.loading = true;
        self.session.status = None;
        cx.notify();
        let client = self.client.clone();
        self.auth_task = Some(cx.spawn(async move |this, cx| {
            let result = async {
                let user = client.current_user(&token).await?;
                let playlists = client.playlists(&token).await?;
                Ok::<_, ApiError>((token, user, playlists))
            }
            .await;
            let _ = this.update(cx, |this, cx| {
                if this.auth_generation != generation {
                    return;
                }
                this.browse.loading = false;
                match result {
                    Ok((token, user, mut playlists)) => {
                        let _ = this.token_store.save(&token);
                        this.session.token = Some(token);
                        this.session.user = Some(user);
                        dedup_by_key(&mut playlists, |p| p.id.clone());
                        this.session.playlists = playlists;
                        this.session.status = None;
                        this.load_tracks(
                            "Your feed".into(),
                            |client, token| async move { client.feed(&token).await },
                            cx,
                        );
                    }
                    Err(error) => {
                        if error.requires_reauth() {
                            let _ = this.token_store.clear();
                        }
                        this.session.status = Some(error.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn sign_out(&mut self, cx: &mut Context<Self>) {
        self.login_poll_task = None;
        self.auth_task = None;
        self.browse_task = None;
        self.details_task = None;
        self.collection_task = None;
        self.play_task = None;
        self.play_details_task = None;
        self.play_history_task = None;
        self.login = None;
        let _ = self.token_store.clear();
        self.player.stop();
        self.auth_generation.bump();
        self.play_generation.bump();
        self.request_generation.bump();
        self.collection_generation.bump();
        self.view_generation.bump();
        self.browse = BrowseState::default();
        self.session = SessionState::default();
        cx.notify();
    }
}
