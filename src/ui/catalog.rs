use super::{Generation, Page, SoundCumulus};
use crate::api::{self, Comment, Track, User};
use futures::StreamExt;
use gpui_kit::{AppContext as _, Context};

pub(super) fn dedup_by_key<T>(items: &mut Vec<T>, key: impl Fn(&T) -> String) {
    let mut seen = std::collections::HashSet::new();
    items.retain(|item| seen.insert(key(item)));
}

pub(super) fn fetch_track_details(token: &str, track: &Track) -> (Vec<u32>, Vec<Comment>) {
    let waveform = api::waveform(track).unwrap_or_default();
    let comments = api::comments(token, &track.key()).unwrap_or_default();
    (waveform, comments)
}

impl SoundCumulus {
    pub(super) fn spawn_bg<T: Send + 'static>(
        cx: &Context<Self>,
        work: impl FnOnce() -> T + Send + 'static,
        apply: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        let task = cx.background_spawn(async move { work() });
        cx.spawn(async move |this, cx| {
            let value = task.await;
            let _ = this.update(cx, |this, cx| apply(this, value, cx));
        })
        .detach();
    }

    fn require_token(&mut self, cx: &mut Context<Self>) -> Option<String> {
        if self.session.token.is_empty() {
            self.session.status = Some("Connect your SoundCloud account first.".into());
            cx.notify();
            return None;
        }
        Some(self.session.token.clone())
    }

    fn run_request<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(String) -> Result<T, String> + Send + 'static,
        apply: impl FnOnce(&mut Self, T) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(token) = self.require_token(cx) else {
            return;
        };
        let generation = self.request_generation.bump();
        self.browse.loading = true;
        self.session.status = None;
        Self::spawn_bg(
            cx,
            move || work(token),
            move |this, result, cx| {
                if this.request_generation != generation {
                    return;
                }
                this.browse.loading = false;
                match result {
                    Ok(value) => apply(this, value),
                    Err(error) => this.session.status = Some(error),
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    pub(super) fn load_tracks(
        &mut self,
        title: String,
        operation: impl FnOnce(String) -> Result<Vec<Track>, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.session.token.is_empty() {
            let _ = self.require_token(cx);
            return;
        }
        self.browse.tracks.clear();
        self.browse.title = title;
        self.run_request(
            operation,
            |this, mut tracks| {
                if this.browse.page == Page::Library && this.browse.library_tab == "History" {
                    let mut recent = this.session.session_history.clone();
                    recent.append(&mut tracks);
                    tracks = recent;
                }
                dedup_by_key(&mut tracks, Track::key);
                this.browse.tracks = tracks;
            },
            cx,
        );
    }

    fn apply_favorites_page(
        &mut self,
        generation: Generation,
        result: Result<Option<Vec<Track>>, String>,
        seen: &mut std::collections::HashSet<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.request_generation != generation {
            return false;
        }
        match result {
            Ok(Some(tracks)) => {
                let tracks: Vec<_> = tracks
                    .into_iter()
                    .filter(|track| seen.insert(track.key()))
                    .collect();
                if self.session.queue_favorites_generation == Some(generation) {
                    self.session.queue.extend(tracks.iter().cloned());
                }
                self.browse.tracks.extend(tracks);
            }
            Ok(None) => self.browse.loading = false,
            Err(error) => {
                self.browse.loading = false;
                self.session.status = Some(error);
            }
        }
        cx.notify();
        self.browse.loading
    }

    pub(super) fn load_favorites(&mut self, cx: &mut Context<Self>) {
        let Some(token) = self.require_token(cx) else {
            return;
        };
        let generation = self.request_generation.bump();
        self.browse.loading = true;
        self.session.status = None;
        self.browse.title = "Favorites".into();
        self.browse.tracks.clear();
        let user_id = self
            .session
            .user
            .as_ref()
            .map_or_else(String::new, User::key);
        let (sender, mut receiver) = futures::channel::mpsc::unbounded();
        cx.background_spawn(async move {
            let result = api::favorites_pages(&token, &user_id, |tracks| {
                sender.unbounded_send(Ok(Some(tracks))).is_ok()
            });
            let _ = sender.unbounded_send(result.map(|()| None));
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let mut seen = std::collections::HashSet::new();
            while let Some(result) = receiver.next().await {
                let keep_receiving = this
                    .update(cx, |this, cx| {
                        this.apply_favorites_page(generation, result, &mut seen, cx)
                    })
                    .unwrap_or(false);
                if !keep_receiving {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    pub(super) fn search(&mut self, cx: &mut Context<Self>) {
        let query = self.search_input.read(cx).value().trim().to_owned();
        if query.is_empty() {
            self.session.status = Some("Enter a search term.".into());
            cx.notify();
            return;
        }
        if self.browse.page != Page::Search
            || (!self.session.submitted_query.is_empty() && self.session.submitted_query != query)
        {
            self.remember(cx);
        }
        self.browse.page = Page::Search;
        self.session.submitted_query.clone_from(&query);
        let title = format!("Results for ‘{query}’");
        if self.browse.search_tab == "Tracks" {
            self.load_tracks(title, move |token| api::search(&token, &query), cx);
            return;
        }
        if self.session.token.is_empty() {
            let _ = self.require_token(cx);
            return;
        }
        self.browse.search_users.clear();
        self.browse.search_playlists.clear();
        self.browse.title = title;
        if self.browse.search_tab == "Artists" {
            self.run_request(
                move |token| api::search_users(&token, &query),
                |this, mut users| {
                    dedup_by_key(&mut users, User::key);
                    this.browse.search_users = users;
                },
                cx,
            );
        } else {
            self.run_request(
                move |token| api::search_playlists(&token, &query),
                |this, mut playlists| {
                    dedup_by_key(&mut playlists, api::Playlist::key);
                    this.browse.search_playlists = playlists;
                },
                cx,
            );
        }
    }

    pub(super) fn load_following(&mut self, cx: &mut Context<Self>) {
        let id = self
            .session
            .user
            .as_ref()
            .map_or_else(String::new, User::key);
        self.run_request(
            move |token| api::following(&token, &id),
            |this, mut users| {
                dedup_by_key(&mut users, User::key);
                this.browse.following = users;
            },
            cx,
        );
    }

    pub(super) fn select_artist_tab(&mut self, tab: &'static str, cx: &mut Context<Self>) {
        let Page::Artist(user) = self.browse.page.clone() else {
            return;
        };
        self.browse.artist_tab = tab;
        let id = user.key();
        if tab == "Albums" || tab == "Playlists" {
            self.browse.artist_playlists.clear();
            self.run_request(
                move |token| api::artist_playlists(&token, &id),
                |this, mut items| {
                    dedup_by_key(&mut items, api::Playlist::key);
                    this.browse.artist_playlists = items;
                },
                cx,
            );
        } else if tab == "Reposts" || tab == "All" {
            self.browse.artist_playlists.clear();
            self.browse.tracks.clear();
            self.run_request(
                move |token| api::artist_stream(&token, &id, tab == "Reposts"),
                |this, (mut tracks, mut playlists)| {
                    dedup_by_key(&mut tracks, Track::key);
                    dedup_by_key(&mut playlists, crate::api::Playlist::key);
                    this.browse.tracks = tracks;
                    this.browse.artist_playlists = playlists;
                },
                cx,
            );
        } else {
            self.load_tracks(
                user.username,
                move |token| {
                    let mut tracks = api::artist_tracks(&token, &id)?;
                    if tab == "Popular tracks" {
                        tracks.sort_by_key(|track| {
                            std::cmp::Reverse(track.playback_count.unwrap_or(0))
                        });
                    }
                    Ok(tracks)
                },
                cx,
            );
        }
    }

    pub(super) fn set_viewed_track(&mut self, track: Track, cx: &mut Context<Self>) {
        self.browse.viewed_track = Some(track.clone());
        self.session.viewed_waveform.clear();
        self.session.viewed_comments.clear();
        let generation = self.view_generation.bump();
        self.session.view_loading = true;
        let token = self.session.token.clone();
        Self::spawn_bg(
            cx,
            move || fetch_track_details(&token, &track),
            move |this, (waveform, comments), cx| {
                if this.view_generation == generation {
                    this.session.viewed_waveform = waveform;
                    this.session.viewed_comments = comments;
                    this.session.view_loading = false;
                    cx.notify();
                }
            },
        );
        cx.notify();
    }
}
