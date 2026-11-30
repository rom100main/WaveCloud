use super::{Page, SoundCumulus};
use crate::api;
#[cfg(target_os = "macos")]
use crate::login::LoginView;
#[cfg(target_os = "macos")]
use futures::StreamExt;
use gpui_kit::*;

impl SoundCumulus {
    #[cfg(target_os = "macos")]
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
        let (sender, mut receiver) = futures::channel::mpsc::unbounded();
        cx.spawn(async move |this, cx| {
            while let Some(token) = receiver.next().await {
                let _ = this.update(cx, |this, cx| {
                    if this.login.is_some() && !this.loading {
                        this.login = None;
                        this.connect(token, cx);
                    }
                });
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(2))
                    .await;
                let active = this
                    .update(cx, |this, _| {
                        if let Some(login) = &this.login {
                            login.scan_cookies(sender.clone());
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or(false);
                if !active {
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

    #[cfg(target_os = "macos")]
    pub(super) fn sign_out(&mut self, cx: &mut Context<Self>) {
        LoginView::clear_session();
        self.player.pause();
        self.playing = false;
        self.play_generation += 1;
        self.request_generation += 1;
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
        self.collection_generation += 1;
        self.queue_favorites_generation = None;
        self.session_history.clear();
        self.selected = None;
        self.viewed_track = None;
        self.viewed_favorites_generation = None;
        self.viewed_comments.clear();
        self.viewed_waveform.clear();
        self.view_generation += 1;
        self.view_loading = false;
        self.comments.clear();
        self.waveform.clear();
        self.position = 0.;
        self.page = Page::Home;
        self.status = None;
        self.loading = false;
        self.player_loading = false;
        self.stream_ready = false;
        cx.notify();
    }
}
