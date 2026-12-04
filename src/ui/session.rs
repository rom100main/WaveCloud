use super::{Page, PlaybackState, SoundCumulus};
use crate::api;
use crate::login::LoginView;
use gpui_kit::{AppContext as _, Context, Window};

impl SoundCumulus {
    pub fn start_login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match LoginView::new(window, cx) {
            Ok(login) => self.login = Some(login),
            Err(error) => {
                self.status = Some(error);
                cx.notify();
                return;
            }
        }
        self.status = None;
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
                        if !this.loading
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
        self.loading = true;
        self.status = None;
        cx.notify();
        let task = cx.background_spawn(async move {
            let user = api::me(&token)?;
            let playlists = api::playlists(&token)?;
            Ok::<_, String>((token, user, playlists))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            _ = this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok((token, user, playlists)) => {
                        this.token = token;
                        this.user = Some(user);
                        let mut seen = std::collections::HashSet::new();
                        this.playlists = playlists
                            .into_iter()
                            .filter(|playlist| seen.insert(playlist.key()))
                            .collect();
                        this.status = None;
                        this.load_tracks("Your feed".into(), |token| api::feed(&token), cx);
                    }
                    Err(error) => this.status = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn sign_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.login = None;
        LoginView::clear_session(window, cx);
        self.player.stop();
        self.playback = PlaybackState::Idle;
        self.bump_play_generation();
        self.bump_request_generation();
        self.token.clear();
        self.user = None;
        self.back_stack.clear();
        self.forward_stack.clear();
        self.submitted_query.clear();
        self.playlists.clear();
        self.tracks.clear();
        self.queue.clear();
        self.play_order.reset(0, 0);
        self.queue_collection = None;
        self.pending_collection = None;
        self.bump_collection_generation();
        self.queue_favorites_generation = None;
        self.session_history.clear();
        self.selected = None;
        self.viewed_track = None;
        self.viewed_favorites_generation = None;
        self.viewed_comments.clear();
        self.viewed_waveform.clear();
        self.bump_view_generation();
        self.view_loading = false;
        self.comments.clear();
        self.waveform.clear();
        self.position = 0.;
        self.page = Page::Home;
        self.status = None;
        self.loading = false;
        cx.notify();
    }
}
