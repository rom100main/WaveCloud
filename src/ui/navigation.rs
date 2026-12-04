use super::{NavigationSnapshot, Page, SoundCumulus};
use crate::api::{self, Playlist, Track, User};
use gpui_kit::{App, Context, ListOffset, Window};

impl SoundCumulus {
    fn snapshot(&self, cx: &App) -> NavigationSnapshot {
        NavigationSnapshot {
            page: self.page.clone(),
            viewed_track: self.viewed_track.clone(),
            viewed_favorites_generation: self.viewed_favorites_generation,
            library_tab: self.library_tab,
            search_tab: self.search_tab,
            artist_tab: self.artist_tab,
            query: if self.page == Page::Search && !self.submitted_query.is_empty() {
                self.submitted_query.clone()
            } else {
                self.search_input.read(cx).value().to_string()
            },
            title: self.title.clone(),
            tracks: self.tracks.clone(),
            artist_playlists: self.artist_playlists.clone(),
            following: self.following.clone(),
            search_users: self.search_users.clone(),
            search_playlists: self.search_playlists.clone(),
            loading: self.loading,
        }
    }

    pub(super) fn remember(&mut self, cx: &App) {
        self.back_stack.push(self.snapshot(cx));
        if self.back_stack.len() > 40 {
            self.back_stack.remove(0);
        }
        self.forward_stack.clear();
    }

    pub(super) fn history_step(
        &mut self,
        backward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = if backward {
            self.back_stack.pop()
        } else {
            self.forward_stack.pop()
        };
        let Some(target) = target else {
            return;
        };
        let current = self.snapshot(cx);
        if backward {
            self.forward_stack.push(current);
        } else {
            self.back_stack.push(current);
        }
        self.bump_request_generation();
        self.page = target.page;
        self.library_tab = target.library_tab;
        self.search_tab = target.search_tab;
        self.artist_tab = target.artist_tab;
        self.title = target.title;
        self.tracks = target.tracks;
        self.artist_playlists = target.artist_playlists;
        self.following = target.following;
        self.search_users = target.search_users;
        self.search_playlists = target.search_playlists;
        self.submitted_query = target.query.clone();
        self.search_input
            .update(cx, |input, cx| input.set_value(target.query, window, cx));
        if self.page == Page::Track
            && let Some(track) = target.viewed_track
        {
            self.viewed_favorites_generation = target.viewed_favorites_generation;
            self.set_viewed_track(track, cx);
        }
        self.loading = false;
        self.status = None;
        self.content_scroll.scroll_to(ListOffset::default());
        if target.loading {
            match self.page.clone() {
                Page::Home | Page::Feed => {
                    self.load_tracks("Feed".into(), |token| api::feed(&token), cx);
                }
                Page::Search => self.search(cx),
                Page::Library if self.library_tab == "Favorites" => {
                    self.load_favorites(cx);
                }
                Page::Library if self.library_tab == "History" => {
                    self.load_tracks("History".into(), |token| api::history(&token), cx);
                }
                Page::Library if self.library_tab == "Following" => self.load_following(cx),
                Page::Artist(_) => self.select_artist_tab(self.artist_tab, cx),
                Page::Playlist(id) => self.load_tracks(
                    self.title.clone(),
                    move |token| api::playlist(&token, &id).map(|playlist| playlist.tracks),
                    cx,
                ),
                _ => {}
            }
        }
        cx.notify();
    }

    pub(super) fn open_playlist(&mut self, playlist: Playlist, cx: &mut Context<Self>) {
        self.remember(cx);
        self.page = Page::Playlist(playlist.key());
        self.content_scroll.scroll_to(ListOffset::default());
        self.load_tracks(
            playlist.title.clone(),
            move |token| api::playlist(&token, &playlist.key()).map(|p| p.tracks),
            cx,
        );
    }

    pub(super) fn open_artist(&mut self, user: User, cx: &mut Context<Self>) {
        self.remember(cx);
        self.page = Page::Artist(user);
        self.content_scroll.scroll_to(ListOffset::default());
        self.select_artist_tab("All", cx);
    }

    pub(super) fn open_track(&mut self, track: Track, cx: &mut Context<Self>) {
        self.remember(cx);
        self.viewed_favorites_generation =
            (self.page == Page::Library && self.library_tab == "Favorites" && self.loading)
                .then_some(self.request_generation);
        self.page = Page::Track;
        self.content_scroll.scroll_to(ListOffset::default());
        self.set_viewed_track(track, cx);
    }

    pub(super) fn navigate_to(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.page == page {
            return;
        }
        self.remember(cx);
        self.page = page;
        self.content_scroll.scroll_to(ListOffset::default());
        self.status = None;
        self.bump_request_generation();
        self.loading = false;
        if self.page == Page::Feed || (self.page == Page::Home && self.user.is_some()) {
            self.load_tracks("Feed".into(), |token| api::feed(&token), cx);
        }
        if self.page == Page::Search && !self.search_input.read(cx).value().trim().is_empty() {
            self.search(cx);
        }
        if self.page == Page::Library && self.library_tab == "History" {
            self.load_tracks("History".into(), |token| api::history(&token), cx);
        }
        if self.page == Page::Library && self.library_tab == "Following" {
            self.load_following(cx);
        }
        if self.page == Page::Library && self.library_tab == "Favorites" {
            self.load_favorites(cx);
        }
        cx.notify();
    }

    pub(super) fn select_library_tab(&mut self, tab: &'static str, cx: &mut Context<Self>) {
        if self.library_tab != tab {
            self.remember(cx);
        }
        self.library_tab = tab;
        self.status = None;
        self.tracks.clear();
        self.bump_request_generation();
        self.loading = false;
        if tab == "Favorites" {
            self.load_favorites(cx);
        } else if tab == "Following" {
            self.load_following(cx);
        } else if tab == "History" {
            self.load_tracks("History".into(), |token| api::history(&token), cx);
        }
        cx.notify();
    }
}
