use super::catalog::dedup_by_key;
use super::{BrowseState, SessionState, SoundCumulus};
use crate::api;
use crate::login::LoginView;
use gpui_kit::{Context, Window};

impl SoundCumulus {
    pub fn start_login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match LoginView::new(window, cx) {
            Ok(login) => self.login = Some(login),
            Err(error) => {
                self.session.status = Some(error);
                cx.notify();
                return;
            }
        }
        self.session.status = None;
        cx.spawn(async move |this, cx| {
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
        })
        .detach();
        cx.notify();
    }

    fn connect(&mut self, token: String, cx: &mut Context<Self>) {
        self.browse.loading = true;
        self.session.status = None;
        cx.notify();
        Self::spawn_bg(
            cx,
            move || {
                let user = api::me(&token)?;
                let playlists = api::playlists(&token)?;
                Ok::<_, String>((token, user, playlists))
            },
            |this, result, cx| {
                this.browse.loading = false;
                match result {
                    Ok((token, user, mut playlists)) => {
                        this.session.token = token;
                        this.session.user = Some(user);
                        dedup_by_key(&mut playlists, api::Playlist::key);
                        this.session.playlists = playlists;
                        this.session.status = None;
                        this.load_tracks("Your feed".into(), |token| api::feed(&token), cx);
                    }
                    Err(error) => this.session.status = Some(error),
                }
                cx.notify();
            },
        );
    }

    pub(super) fn sign_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.login = None;
        LoginView::clear_session(window, cx);
        self.player.stop();
        self.play_generation.bump();
        self.request_generation.bump();
        self.collection_generation.bump();
        self.view_generation.bump();
        self.browse = BrowseState::default();
        self.session = SessionState::default();
        cx.notify();
    }
}
