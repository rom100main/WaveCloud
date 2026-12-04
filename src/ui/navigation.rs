use super::{ArtistTab, LibraryTab, NavigationSnapshot, Page, SoundCumulus};
use crate::soundcloud::{Playlist, Track, User};
use gpui_kit::{App, Context, ListOffset, Window};

impl SoundCumulus {
    fn snapshot(&self, cx: &App) -> NavigationSnapshot {
        NavigationSnapshot {
            browse: self.browse.clone(),
            query: if self.browse.page == Page::Search && !self.session.submitted_query.is_empty() {
                self.session.submitted_query.clone()
            } else {
                self.search_input.read(cx).value().to_string()
            },
        }
    }

    pub(super) fn remember(&mut self, cx: &App) {
        self.session.back_stack.push(self.snapshot(cx));
        if self.session.back_stack.len() > 40 {
            self.session.back_stack.remove(0);
        }
        self.session.forward_stack.clear();
    }

    fn load_library_tab(&mut self, cx: &mut Context<Self>) {
        match self.browse.library_tab {
            LibraryTab::Favorites => self.load_favorites(cx),
            LibraryTab::Following => self.load_following(cx),
            LibraryTab::History => {
                self.load_tracks(
                    "History".into(),
                    |client, token| async move { client.history(&token).await },
                    cx,
                );
            }
            LibraryTab::Playlists | LibraryTab::Albums | LibraryTab::Stations => {}
        }
    }

    fn load_current_page(&mut self, reload_collections: bool, cx: &mut Context<Self>) {
        match self.browse.page.clone() {
            Page::Feed => self.load_tracks(
                "Feed".into(),
                |client, token| async move { client.feed(&token).await },
                cx,
            ),
            Page::Home if self.session.user.is_some() => self.load_tracks(
                "Feed".into(),
                |client, token| async move { client.feed(&token).await },
                cx,
            ),
            Page::Search
                if reload_collections || !self.search_input.read(cx).value().trim().is_empty() =>
            {
                self.search(cx);
            }
            Page::Library => self.load_library_tab(cx),
            Page::Artist(_) if reload_collections => {
                self.select_artist_tab(self.browse.artist_tab, cx);
            }
            Page::Playlist(id) if reload_collections => {
                self.load_tracks(
                    self.browse.title.clone(),
                    move |client, token| async move {
                        client.playlist(&token, &id).await.map(|p| p.tracks)
                    },
                    cx,
                );
            }
            _ => {}
        }
    }

    pub(super) fn history_step(
        &mut self,
        backward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = if backward {
            self.session.back_stack.pop()
        } else {
            self.session.forward_stack.pop()
        };
        let Some(target) = target else {
            return;
        };
        let current = self.snapshot(cx);
        if backward {
            self.session.forward_stack.push(current);
        } else {
            self.session.back_stack.push(current);
        }
        self.request_generation.bump();
        self.browse_task = None;
        let reload = target.browse.loading;
        let viewed_track = target.browse.page.viewed_track().cloned();
        self.browse = target.browse;
        self.browse.loading = false;
        self.session.submitted_query.clone_from(&target.query);
        self.search_input
            .update(cx, |input, cx| input.set_value(target.query, window, cx));
        if let Some(track) = viewed_track {
            self.set_viewed_track(track, cx);
        }
        self.session.status = None;
        self.content_scroll.scroll_to(ListOffset::default());
        if reload {
            self.load_current_page(true, cx);
        }
        cx.notify();
    }

    pub(super) fn open_playlist(&mut self, playlist: Playlist, cx: &mut Context<Self>) {
        self.remember(cx);
        let id = playlist.id;
        self.browse.page = Page::Playlist(id.clone());
        self.content_scroll.scroll_to(ListOffset::default());
        self.load_tracks(
            playlist.title,
            move |client, token| async move {
                client.playlist(&token, &id).await.map(|p| p.tracks)
            },
            cx,
        );
    }

    pub(super) fn open_artist(&mut self, user: User, cx: &mut Context<Self>) {
        self.remember(cx);
        self.browse.page = Page::Artist(user);
        self.content_scroll.scroll_to(ListOffset::default());
        self.select_artist_tab(ArtistTab::All, cx);
    }

    pub(super) fn open_track(&mut self, track: Track, cx: &mut Context<Self>) {
        self.remember(cx);
        self.browse.viewed_favorites_generation = (self.browse.page == Page::Library
            && self.browse.library_tab == LibraryTab::Favorites
            && self.browse.loading)
            .then_some(self.request_generation);
        self.content_scroll.scroll_to(ListOffset::default());
        self.set_viewed_track(track, cx);
    }

    pub(super) fn navigate_to(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.browse.page == page {
            return;
        }
        self.remember(cx);
        self.browse.page = page;
        self.content_scroll.scroll_to(ListOffset::default());
        self.session.status = None;
        self.request_generation.bump();
        self.browse_task = None;
        self.browse.loading = false;
        self.load_current_page(false, cx);
        cx.notify();
    }

    pub(super) fn select_library_tab(&mut self, tab: LibraryTab, cx: &mut Context<Self>) {
        if self.browse.library_tab != tab {
            self.remember(cx);
        }
        self.browse.library_tab = tab;
        self.session.status = None;
        self.browse.tracks.clear();
        self.request_generation.bump();
        self.browse_task = None;
        self.browse.loading = false;
        self.load_library_tab(cx);
        cx.notify();
    }
}
