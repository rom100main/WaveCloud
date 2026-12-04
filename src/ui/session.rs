use super::catalog::dedup_by_key;
use super::{BrowseState, SessionState, SoundCumulus};
use crate::auth::LoginView;
use crate::soundcloud::{self, ApiError, OAuthToken};
use gpui_kit::{Context, Window};

impl SoundCumulus {
    pub fn start_login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match LoginView::new(window, cx) {
            Ok(login) => self.login = Some(login),
            Err(error) => {
                self.session.status = Some(error.to_string());
                cx.notify();
                return;
            }
        }
        self.session.status = None;
        self.login_poll_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(2))
                    .await;
                let keep_polling = this
                    .update(cx, |this, cx| {
                        let Some(login) = &this.login else {
                            return false;
                        };
                        if !this.browse.loading
                            && let Some(token) = login.oauth_token(cx)
                        {
                            this.login = None;
                            this.login_poll_task = None;
                            this.connect(token, cx);
                            return false;
                        }
                        true
                    })
                    .unwrap_or(false);
                if !keep_polling {
                    break;
                }
            }
        }));
        cx.notify();
    }

    fn connect(&mut self, token: OAuthToken, cx: &mut Context<Self>) {
        let generation = self.auth_generation.bump();
        self.browse.loading = true;
        self.session.status = None;
        cx.notify();
        Self::spawn_bg(
            cx,
            move || {
                let user = soundcloud::me(&token)?;
                let playlists = soundcloud::playlists(&token)?;
                Ok::<_, ApiError>((token, user, playlists))
            },
            move |this, result, cx| {
                if this.auth_generation != generation {
                    return;
                }
                this.browse.loading = false;
                match result {
                    Ok((token, user, mut playlists)) => {
                        this.session.token = Some(token);
                        this.session.user = Some(user);
                        dedup_by_key(&mut playlists, |p| p.id.clone());
                        this.session.playlists = playlists;
                        this.session.status = None;
                        this.load_tracks("Your feed".into(), |token| soundcloud::feed(&token), cx);
                    }
                    Err(error) => this.session.status = Some(error.to_string()),
                }
                cx.notify();
            },
        );
    }

    pub(super) fn sign_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.login_poll_task = None;
        self.login = None;
        LoginView::clear_session(window, cx);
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
