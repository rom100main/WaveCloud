use super::{Page, SoundCumulus};
use crate::api::{self, Track, User};
use futures::StreamExt;
use gpui_kit::*;

impl SoundCumulus {
    pub(super) fn load_tracks(
        &mut self,
        title: String,
        operation: impl FnOnce(String) -> Result<Vec<Track>, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.token.is_empty() {
            self.status = Some("Connect your SoundCloud account first.".into());
            cx.notify();
            return;
        }
        self.request_generation += 1;
        let generation = self.request_generation;
        self.loading = true;
        self.status = None;
        self.tracks.clear();
        self.title = title;
        let token = self.token.clone();
        let task = cx.background_spawn(async move { operation(token) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            _ = this.update(cx, |this, cx| {
                if this.request_generation != generation {
                    return;
                }
                this.loading = false;
                match result {
                    Ok(mut tracks) => {
                        if this.page == Page::Library && this.library_tab == "History" {
                            let mut recent = this.session_history.clone();
                            recent.append(&mut tracks);
                            tracks = recent;
                        }
                        let mut seen = std::collections::HashSet::new();
                        tracks.retain(|track| seen.insert(track.key()));
                        this.tracks = tracks;
                    }
                    Err(error) => this.status = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn load_favorites(&mut self, cx: &mut Context<Self>) {
        if self.token.is_empty() {
            self.status = Some("Connect your SoundCloud account first.".into());
            cx.notify();
            return;
        }
        self.request_generation += 1;
        let generation = self.request_generation;
        self.loading = true;
        self.status = None;
        self.title = "Favorites".into();
        self.tracks.clear();
        let token = self.token.clone();
        let user_id = self.user.as_ref().map(User::key).unwrap_or_default();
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
                        if this.request_generation != generation {
                            return false;
                        }
                        match result {
                            Ok(Some(tracks)) => {
                                let tracks: Vec<_> = tracks
                                    .into_iter()
                                    .filter(|track| seen.insert(track.key()))
                                    .collect();
                                if this.queue_favorites_generation == Some(generation) {
                                    this.queue.extend(tracks.iter().cloned());
                                }
                                this.tracks.extend(tracks);
                            }
                            Ok(None) => this.loading = false,
                            Err(error) => {
                                this.loading = false;
                                this.status = Some(error);
                            }
                        }
                        cx.notify();
                        this.loading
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
            self.status = Some("Enter a search term.".into());
            cx.notify();
            return;
        }
        if self.page != Page::Search
            || (!self.submitted_query.is_empty() && self.submitted_query != query)
        {
            self.remember(cx);
        }
        self.page = Page::Search;
        self.submitted_query = query.clone();
        if self.search_tab == "Tracks" {
            self.load_tracks(
                format!("Results for ‘{query}’"),
                move |token| api::search(&token, &query),
                cx,
            );
            return;
        }
        if self.token.is_empty() {
            self.status = Some("Connect your SoundCloud account first.".into());
            cx.notify();
            return;
        }
        self.request_generation += 1;
        let generation = self.request_generation;
        self.loading = true;
        self.status = None;
        self.search_users.clear();
        self.search_playlists.clear();
        self.title = format!("Results for ‘{query}’");
        let tab = self.search_tab;
        let token = self.token.clone();
        let task = cx.background_spawn(async move {
            if tab == "Artists" {
                api::search_users(&token, &query).map(|users| (users, Vec::new()))
            } else {
                api::search_playlists(&token, &query).map(|playlists| (Vec::new(), playlists))
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            _ = this.update(cx, |this, cx| {
                if this.request_generation != generation {
                    return;
                }
                this.loading = false;
                match result {
                    Ok((users, playlists)) => {
                        this.search_users = users;
                        this.search_playlists = playlists;
                    }
                    Err(error) => this.status = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn load_following(&mut self, cx: &mut Context<Self>) {
        let token = self.token.clone();
        let id = self.user.as_ref().map(User::key).unwrap_or_default();
        if token.is_empty() {
            self.status = Some("Connect your SoundCloud account first.".into());
            cx.notify();
            return;
        }
        self.request_generation += 1;
        let generation = self.request_generation;
        self.loading = true;
        let task = cx.background_spawn(async move { api::following(&token, &id) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            _ = this.update(cx, |this, cx| {
                if this.request_generation != generation {
                    return;
                }
                this.loading = false;
                match result {
                    Ok(users) => this.following = users,
                    Err(error) => this.status = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn select_artist_tab(&mut self, tab: &'static str, cx: &mut Context<Self>) {
        let Page::Artist(user) = self.page.clone() else {
            return;
        };
        self.artist_tab = tab;
        let id = user.key();
        if tab == "Albums" || tab == "Playlists" {
            self.request_generation += 1;
            let generation = self.request_generation;
            self.loading = true;
            self.artist_playlists.clear();
            self.status = None;
            let token = self.token.clone();
            let task = cx.background_spawn(async move { api::artist_playlists(&token, &id) });
            cx.spawn(async move |this, cx| {
                let result = task.await;
                _ = this.update(cx, |this, cx| {
                    if this.request_generation != generation {
                        return;
                    }
                    this.loading = false;
                    match result {
                        Ok(items) => this.artist_playlists = items,
                        Err(error) => this.status = Some(error),
                    }
                    cx.notify();
                });
            })
            .detach();
        } else if tab == "Reposts" || tab == "All" {
            self.request_generation += 1;
            let generation = self.request_generation;
            self.loading = true;
            self.artist_playlists.clear();
            self.tracks.clear();
            self.status = None;
            let token = self.token.clone();
            let task = cx
                .background_spawn(async move { api::artist_stream(&token, &id, tab == "Reposts") });
            cx.spawn(async move |this, cx| {
                let result = task.await;
                _ = this.update(cx, |this, cx| {
                    if this.request_generation != generation {
                        return;
                    }
                    this.loading = false;
                    match result {
                        Ok((mut tracks, mut playlists)) => {
                            let mut seen = std::collections::HashSet::new();
                            tracks.retain(|track| seen.insert(track.key()));
                            let mut seen = std::collections::HashSet::new();
                            playlists.retain(|playlist| seen.insert(playlist.key()));
                            this.tracks = tracks;
                            this.artist_playlists = playlists;
                        }
                        Err(error) => this.status = Some(error),
                    }
                    cx.notify();
                });
            })
            .detach();
        } else {
            self.load_tracks(
                user.username.clone(),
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
        cx.notify();
    }

    pub(super) fn set_viewed_track(&mut self, track: Track, cx: &mut Context<Self>) {
        self.viewed_track = Some(track.clone());
        self.viewed_waveform.clear();
        self.viewed_comments.clear();
        self.view_generation += 1;
        let generation = self.view_generation;
        self.view_loading = true;
        let token = self.token.clone();
        let task = cx.background_spawn(async move {
            let waveform = api::waveform(&track).unwrap_or_default();
            let comments = api::comments(&token, &track.key()).unwrap_or_default();
            (waveform, comments)
        });
        cx.spawn(async move |this, cx| {
            let (waveform, comments) = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.view_generation == generation {
                    this.viewed_waveform = waveform;
                    this.viewed_comments = comments;
                    this.view_loading = false;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
}
