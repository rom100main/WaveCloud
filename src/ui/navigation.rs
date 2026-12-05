//! Pure bounded [`NavigationHistory`] ring buffer (with O(1) `Arc<[T]>`
//! snapshots) and `WorkspaceView` page navigation commands.
use std::collections::VecDeque;

use gpui_kit::{App, Context, ListOffset, Window};

use super::{ArtistTab, BrowseSnapshot, LibraryTab, Page, WorkspaceView};
use crate::soundcloud::{Playlist, Track, User};

const DEFAULT_HISTORY_CAPACITY: usize = 40;

/// Snapshot of browse view state and search input query pushed onto history.
#[derive(Clone)]
pub struct NavigationSnapshot {
    pub(super) browse: BrowseSnapshot,
    pub(super) query: String,
}

/// Pure, bounded back/forward navigation stack.
#[derive(Clone, Debug)]
pub struct NavigationHistory<T> {
    back: VecDeque<T>,
    forward: VecDeque<T>,
    capacity: usize,
}

impl<T> Default for NavigationHistory<T> {
    fn default() -> Self {
        Self::with_capacity(DEFAULT_HISTORY_CAPACITY)
    }
}

impl<T> NavigationHistory<T> {
    #[must_use]
    pub const fn with_capacity(capacity: usize) -> Self {
        Self {
            back: VecDeque::new(),
            forward: VecDeque::new(),
            capacity,
        }
    }

    pub fn push(&mut self, snapshot: T) {
        if self.capacity == 0 {
            return;
        }
        if self.back.len() >= self.capacity {
            let _ = self.back.pop_front();
        }
        self.back.push_back(snapshot);
        self.forward.clear();
    }

    pub fn step_back(&mut self, current: T) -> Option<T> {
        let target = self.back.pop_back()?;
        self.forward.push_back(current);
        Some(target)
    }

    pub fn step_forward(&mut self, current: T) -> Option<T> {
        let target = self.forward.pop_back()?;
        if self.back.len() >= self.capacity {
            let _ = self.back.pop_front();
        }
        self.back.push_back(current);
        Some(target)
    }

    #[must_use]
    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    #[must_use]
    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    #[cfg(test)]
    #[must_use]
    pub fn back_len(&self) -> usize {
        self.back.len()
    }

    pub fn clear(&mut self) {
        self.back.clear();
        self.forward.clear();
    }
}

impl WorkspaceView {
    fn snapshot(&self, cx: &App) -> NavigationSnapshot {
        NavigationSnapshot {
            browse: self.browse.snapshot(),
            query: if self.browse.page == Page::Search && !self.browse.submitted_query.is_empty() {
                self.browse.submitted_query.clone()
            } else {
                self.search_input.read(cx).value().to_string()
            },
        }
    }

    pub(super) fn remember(&mut self, cx: &App) {
        self.history.push(self.snapshot(cx));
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
            Page::Home if self.auth.user.is_some() => self.load_tracks(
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
        let current = self.snapshot(cx);
        let target = if backward {
            self.history.step_back(current)
        } else {
            self.history.step_forward(current)
        };
        let Some(target) = target else {
            return;
        };
        self.browse.request_generation.advance();
        self.browse.browse_task = None;
        let reload = target.browse.loading;
        let viewed_track = target.browse.page.viewed_track().cloned();
        self.browse.restore_snapshot(target.browse);
        self.browse.submitted_query.clone_from(&target.query);
        self.search_input
            .update(cx, |input, cx| input.set_value(target.query, window, cx));
        if let Some(track) = viewed_track {
            self.set_viewed_track(track, cx);
        } else {
            self.detail_waveform
                .update(cx, |detail, cx| detail.set_track(None, cx));
        }
        self.browse.status = None;
        self.content_scroll.scroll_to(ListOffset::default());
        if reload {
            self.load_current_page(true, cx);
        }
        self.sync_login_visibility(cx);
        cx.notify();
    }

    pub(super) fn open_playlist(&mut self, playlist: Playlist, cx: &mut Context<Self>) {
        self.remember(cx);
        let id = playlist.id;
        self.browse.page = Page::Playlist(id.clone());
        self.content_scroll.scroll_to(ListOffset::default());
        self.sync_login_visibility(cx);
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
        self.sync_login_visibility(cx);
        self.select_artist_tab(ArtistTab::All, cx);
    }

    pub(super) fn open_track(&mut self, track: Track, cx: &mut Context<Self>) {
        self.remember(cx);
        self.browse.viewed_favorites_generation = (self.browse.page == Page::Library
            && self.browse.library_tab == LibraryTab::Favorites
            && self.browse.loading)
            .then_some(self.browse.request_generation);
        self.content_scroll.scroll_to(ListOffset::default());
        self.set_viewed_track(track, cx);
        self.sync_login_visibility(cx);
    }

    pub(super) fn navigate_to(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.browse.page == page {
            return;
        }
        self.remember(cx);
        self.browse.page = page;
        self.content_scroll.scroll_to(ListOffset::default());
        self.browse.status = None;
        self.browse.request_generation.advance();
        self.browse.browse_task = None;
        self.browse.loading = false;
        self.load_current_page(false, cx);
        self.sync_login_visibility(cx);
        cx.notify();
    }

    pub(super) fn select_library_tab(&mut self, tab: LibraryTab, cx: &mut Context<Self>) {
        if self.browse.library_tab != tab {
            self.remember(cx);
        }
        self.browse.library_tab = tab;
        self.browse.status = None;
        self.browse.tracks = std::sync::Arc::from([]);
        self.browse.request_generation.advance();
        self.browse.browse_task = None;
        self.browse.loading = false;
        self.load_library_tab(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::NavigationHistory;

    #[test]
    fn ring_cap_and_back_forward_preserve_arc_pointers() {
        let mut history = NavigationHistory::with_capacity(3);
        let shared: Arc<[u32]> = Arc::from([1, 2, 3]);
        history.push(Arc::clone(&shared));
        history.push(Arc::from([4_u32]));
        history.push(Arc::from([5_u32]));
        history.push(Arc::from([6_u32])); // evicts `shared`

        assert_eq!(history.back_len(), 3);
        assert!(history.can_go_back());
        assert!(!history.can_go_forward());

        let current: Arc<[u32]> = Arc::from([99_u32]);
        let back1 = history.step_back(Arc::clone(&current));
        assert_eq!(back1.as_deref(), Some([6_u32].as_slice()));
        assert!(history.can_go_forward());

        let forward = history.step_forward(Arc::from([6_u32]));
        assert!(
            forward
                .as_ref()
                .is_some_and(|item| Arc::ptr_eq(item, &current))
        );

        // Pushing clears forward stack
        let _ = history.step_back(Arc::clone(&current));
        assert!(history.can_go_forward());
        history.push(Arc::clone(&shared));
        assert!(!history.can_go_forward());
        let popped = history.step_back(Arc::from([0_u32]));
        assert!(
            popped
                .as_ref()
                .is_some_and(|item| Arc::ptr_eq(item, &shared))
        );
    }
}
