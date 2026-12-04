use std::collections::HashSet;
use std::future::Future;
use std::hash::Hash;

use super::{ArtistTab, Generation, LibraryTab, Page, SearchTab, SoundCumulus};
use crate::soundcloud::{
    ApiError, Comment, OAuthToken, PageLimit, SoundCloudClient, Track, TrackId,
};
use futures::StreamExt as _;
use gpui_kit::Context;

pub(super) fn dedup_by_key<T, K: Eq + Hash>(items: &mut Vec<T>, key: impl Fn(&T) -> K) {
    let mut seen = HashSet::new();
    items.retain(|item| seen.insert(key(item)));
}

pub(super) async fn fetch_track_details(
    client: SoundCloudClient,
    token: OAuthToken,
    track: Track,
) -> (Vec<u32>, Vec<Comment>) {
    let (waveform, comments) =
        futures::join!(client.waveform(&track), client.comments(&token, &track.id),);
    (waveform.unwrap_or_default(), comments.unwrap_or_default())
}

impl SoundCumulus {
    pub(super) fn require_token(&mut self, cx: &mut Context<Self>) -> Option<OAuthToken> {
        let token = self
            .session
            .token
            .as_ref()
            .filter(|t| !t.is_empty())
            .cloned();
        if token.is_none() {
            self.session.status = Some("Connect your SoundCloud account first.".into());
            cx.notify();
        }
        token
    }

    fn run_request<T, Fut>(
        &mut self,
        work: impl FnOnce(SoundCloudClient, OAuthToken) -> Fut + 'static,
        apply: impl FnOnce(&mut Self, T) + 'static,
        cx: &mut Context<Self>,
    ) where
        T: 'static,
        Fut: Future<Output = Result<T, ApiError>> + 'static,
    {
        let Some(token) = self.require_token(cx) else {
            return;
        };
        let generation = self.request_generation.bump();
        self.browse.loading = true;
        self.session.status = None;
        let client = self.client.clone();
        self.browse_task = Some(cx.spawn(async move |this, cx| {
            let result = work(client, token).await;
            let _ = this.update(cx, |this, cx| {
                if this.request_generation != generation {
                    return;
                }
                this.browse.loading = false;
                match result {
                    Ok(value) => apply(this, value),
                    Err(error) => this.session.status = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn load_tracks<Fut>(
        &mut self,
        title: String,
        operation: impl FnOnce(SoundCloudClient, OAuthToken) -> Fut + 'static,
        cx: &mut Context<Self>,
    ) where
        Fut: Future<Output = Result<Vec<Track>, ApiError>> + 'static,
    {
        if self.session.token.is_none() {
            let _ = self.require_token(cx);
            return;
        }
        self.browse.tracks.clear();
        self.browse.title = title;
        self.run_request(
            operation,
            |this, mut tracks| {
                if this.browse.page == Page::Library
                    && this.browse.library_tab == LibraryTab::History
                {
                    let mut recent = this.session.session_history.clone();
                    recent.append(&mut tracks);
                    tracks = recent;
                }
                dedup_by_key(&mut tracks, |t| t.id.clone());
                this.browse.tracks = tracks;
            },
            cx,
        );
    }

    fn apply_favorites_page(
        &mut self,
        generation: Generation,
        result: Result<Option<Vec<Track>>, ApiError>,
        seen: &mut HashSet<TrackId>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.request_generation != generation {
            return false;
        }
        match result {
            Ok(Some(tracks)) => {
                let tracks: Vec<_> = tracks
                    .into_iter()
                    .filter(|track| seen.insert(track.id.clone()))
                    .collect();
                if self.session.queue_favorites_generation == Some(generation) {
                    self.session.queue.extend(tracks.iter().cloned());
                }
                self.browse.tracks.extend(tracks);
            }
            Ok(None) => self.browse.loading = false,
            Err(error) => {
                self.browse.loading = false;
                self.session.status = Some(error.to_string());
            }
        }
        cx.notify();
        self.browse.loading
    }

    pub(super) fn load_favorites(&mut self, cx: &mut Context<Self>) {
        let Some(token) = self.require_token(cx) else {
            return;
        };
        let Some(user_id) = self.session.user.as_ref().map(|u| u.id.clone()) else {
            return;
        };
        let generation = self.request_generation.bump();
        self.browse.loading = true;
        self.session.status = None;
        self.browse.title = "Favorites".into();
        self.browse.tracks.clear();
        let client = self.client.clone();
        self.browse_task = Some(cx.spawn(async move |this, cx| {
            let mut seen = HashSet::new();
            let mut pages = client.favorites_stream(token, &user_id, PageLimit::default());
            while let Some(page) = pages.next().await {
                let event = page.map(Some);
                let keep_receiving = this
                    .update(cx, |this, cx| {
                        this.apply_favorites_page(generation, event, &mut seen, cx)
                    })
                    .unwrap_or(false);
                if !keep_receiving {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.apply_favorites_page(generation, Ok(None), &mut seen, cx);
            });
        }));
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
        if self.browse.search_tab == SearchTab::Tracks {
            self.load_tracks(
                title,
                move |client, token| async move { client.search(&token, &query).await },
                cx,
            );
            return;
        }
        if self.session.token.is_none() {
            let _ = self.require_token(cx);
            return;
        }
        self.browse.search_users.clear();
        self.browse.search_playlists.clear();
        self.browse.title = title;
        match self.browse.search_tab {
            SearchTab::Artists => self.run_request(
                move |client, token| async move { client.search_users(&token, &query).await },
                |this, mut users| {
                    dedup_by_key(&mut users, |u| u.id.clone());
                    this.browse.search_users = users;
                },
                cx,
            ),
            SearchTab::Playlists => self.run_request(
                move |client, token| async move { client.search_playlists(&token, &query).await },
                |this, mut playlists| {
                    dedup_by_key(&mut playlists, |p| p.id.clone());
                    this.browse.search_playlists = playlists;
                },
                cx,
            ),
            SearchTab::Tracks => {}
        }
    }

    pub(super) fn load_following(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.session.user.as_ref().map(|u| u.id.clone()) else {
            let _ = self.require_token(cx);
            return;
        };
        self.run_request(
            move |client, token| async move { client.following(&token, &id).await },
            |this, mut users| {
                dedup_by_key(&mut users, |u| u.id.clone());
                this.browse.following = users;
            },
            cx,
        );
    }

    pub(super) fn select_artist_tab(&mut self, tab: ArtistTab, cx: &mut Context<Self>) {
        let Page::Artist(user) = self.browse.page.clone() else {
            return;
        };
        self.browse.artist_tab = tab;
        let id = user.id;
        match tab {
            ArtistTab::Albums | ArtistTab::Playlists => {
                self.browse.artist_playlists.clear();
                self.run_request(
                    move |client, token| async move { client.artist_playlists(&token, &id).await },
                    |this, mut items| {
                        dedup_by_key(&mut items, |p| p.id.clone());
                        this.browse.artist_playlists = items;
                    },
                    cx,
                );
            }
            ArtistTab::Reposts | ArtistTab::All => {
                self.browse.artist_playlists.clear();
                self.browse.tracks.clear();
                let reposts_only = tab == ArtistTab::Reposts;
                self.run_request(
                    move |client, token| async move {
                        client.artist_stream(&token, &id, reposts_only).await
                    },
                    |this, (mut tracks, mut playlists)| {
                        dedup_by_key(&mut tracks, |t| t.id.clone());
                        dedup_by_key(&mut playlists, |p| p.id.clone());
                        this.browse.tracks = tracks;
                        this.browse.artist_playlists = playlists;
                    },
                    cx,
                );
            }
            ArtistTab::PopularTracks | ArtistTab::Tracks => {
                let popular = tab == ArtistTab::PopularTracks;
                self.load_tracks(
                    user.username,
                    move |client, token| async move {
                        let mut tracks = client.artist_tracks(&token, &id).await?;
                        if popular {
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
    }

    pub(super) fn set_viewed_track(&mut self, track: Track, cx: &mut Context<Self>) {
        self.browse.page = Page::Track(Box::new(track.clone()));
        self.session.viewed_waveform.clear();
        self.session.viewed_comments.clear();
        let generation = self.view_generation.bump();
        self.session.view_loading = true;
        let Some(token) = self.session.token.clone() else {
            self.details_task = None;
            self.session.view_loading = false;
            cx.notify();
            return;
        };
        let client = self.client.clone();
        self.details_task = Some(cx.spawn(async move |this, cx| {
            let (waveform, comments) = fetch_track_details(client, token, track).await;
            let _ = this.update(cx, |this, cx| {
                if this.view_generation == generation {
                    this.session.viewed_waveform = waveform;
                    this.session.viewed_comments = comments;
                    this.session.view_loading = false;
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }
}
