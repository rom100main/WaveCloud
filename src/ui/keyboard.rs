use super::{ContentRow, KeyboardRegion, Page, PlaylistSource, SoundCumulus};
use crate::api::{Playlist, Track};
use gpui_kit::{App, Context, KeyBinding, ScrollStrategy, Window};

// The gpui `actions!` macro generates unit structs deriving `PartialEq` without `Eq`;
// that lint can only be suppressed around the macro expansion.
#[allow(clippy::derive_partial_eq_without_eq)]
mod action_defs {
    gpui_kit::actions!(
        sound_cumulus,
        [
            TogglePlayback,
            MoveSelectionUp,
            MoveSelectionDown,
            ActivateSelection,
            PlaySelection,
            PreviousTrack,
            NextTrack,
            PreviousTab,
            NextTab,
            FocusSearch,
            NavigateBack,
            NavigateForward,
            FocusSidebar,
            FocusContent,
            FocusQueue
        ]
    );
}

pub use action_defs::{
    ActivateSelection, FocusContent, FocusQueue, FocusSearch, FocusSidebar, MoveSelectionDown,
    MoveSelectionUp, NavigateBack, NavigateForward, NextTab, NextTrack, PlaySelection, PreviousTab,
    PreviousTrack, TogglePlayback,
};

pub fn init_shortcuts(cx: &mut App) {
    let list = Some("SoundCumulus && !Input");
    let app = Some("SoundCumulus");
    let search = Some("SoundCumulus > Input");
    cx.bind_keys([
        KeyBinding::new("space", TogglePlayback, list),
        KeyBinding::new("up", MoveSelectionUp, list),
        KeyBinding::new("down", MoveSelectionDown, list),
        KeyBinding::new(
            "enter",
            ActivateSelection,
            Some("SoundCumulus && ListNavigation && !Input"),
        ),
        KeyBinding::new("cmd-enter", PlaySelection, list),
        KeyBinding::new("ctrl-enter", PlaySelection, list),
        KeyBinding::new("cmd-left", PreviousTrack, app),
        KeyBinding::new("ctrl-left", PreviousTrack, app),
        KeyBinding::new("cmd-right", NextTrack, app),
        KeyBinding::new("ctrl-right", NextTrack, app),
        KeyBinding::new("cmd-left", PreviousTrack, search),
        KeyBinding::new("ctrl-left", PreviousTrack, search),
        KeyBinding::new("cmd-right", NextTrack, search),
        KeyBinding::new("ctrl-right", NextTrack, search),
        KeyBinding::new("left", PreviousTab, list),
        KeyBinding::new("right", NextTab, list),
        KeyBinding::new("cmd-f", FocusSearch, app),
        KeyBinding::new("ctrl-f", FocusSearch, app),
        KeyBinding::new("alt-left", NavigateBack, app),
        KeyBinding::new("alt-right", NavigateForward, app),
        KeyBinding::new("alt-left", NavigateBack, search),
        KeyBinding::new("alt-right", NavigateForward, search),
        KeyBinding::new("cmd-1", FocusSidebar, app),
        KeyBinding::new("ctrl-1", FocusSidebar, app),
        KeyBinding::new("cmd-2", FocusContent, app),
        KeyBinding::new("ctrl-2", FocusContent, app),
        KeyBinding::new("cmd-3", FocusQueue, app),
        KeyBinding::new("ctrl-3", FocusQueue, app),
    ]);
}

pub(super) fn advance_selection(current: Option<usize>, len: usize, down: bool) -> Option<usize> {
    let last = len.checked_sub(1)?;
    Some(match current {
        Some(index) if down => index.saturating_add(1).min(last),
        Some(index) => index.saturating_sub(1).min(last),
        None if down => 0,
        None => last,
    })
}

impl SoundCumulus {
    pub(super) fn invalidate_content_selection(&self) {
        if self.keyboard_selection_visible
            && self.keyboard_region == KeyboardRegion::Content
            && let Some(index) = self.content_cursor
            && let Some(item_index) = index.checked_add(1)
            && item_index < self.content_scroll.item_count()
        {
            self.content_scroll
                .remeasure_items(item_index..item_index.saturating_add(1));
        }
    }

    pub(super) fn hide_keyboard_selection(&mut self) {
        self.invalidate_content_selection();
        self.keyboard_selection_visible = false;
    }

    pub(super) fn move_keyboard_selection(
        &mut self,
        down: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.invalidate_content_selection();
        self.keyboard_selection_visible = true;
        match self.keyboard_region {
            KeyboardRegion::Content if self.page != Page::Track => {
                self.content_cursor =
                    advance_selection(self.content_cursor, self.content_rows.len(), down);
                if let Some(index) = self.content_cursor {
                    self.content_scroll
                        .scroll_to_reveal_item(index.saturating_add(1));
                }
            }
            KeyboardRegion::Sidebar => {
                self.sidebar_cursor = advance_selection(
                    self.sidebar_cursor,
                    self.playlists.len().saturating_add(4),
                    down,
                );
                if let Some(playlist_index) =
                    self.sidebar_cursor.and_then(|index| index.checked_sub(4))
                {
                    self.sidebar_scroll
                        .scroll_to_item(playlist_index, ScrollStrategy::Nearest);
                }
            }
            KeyboardRegion::Queue => {
                self.queue_cursor = advance_selection(self.queue_cursor, self.queue.len(), down);
                if let Some(index) = self.queue_cursor {
                    self.queue_scroll
                        .scroll_to_item(index, ScrollStrategy::Nearest);
                }
            }
            KeyboardRegion::Content => {}
        }
        self.invalidate_content_selection();
        self.keyboard_focus.focus(window, cx);
        cx.notify();
    }

    fn start_track_from_keyboard(&mut self, track: Track, cx: &mut Context<Self>) {
        if let Page::Playlist(id) = &self.page
            && let Some(index) = self
                .tracks
                .iter()
                .position(|item| item.key() == track.key())
        {
            let id = id.clone();
            let already_playing = self.track_is_active(&track);
            self.bump_collection_generation();
            self.pending_collection = None;
            self.queue = self.tracks.clone();
            self.queue_index = index;
            self.queue_collection = Some(id);
            self.queue_favorites_generation = None;
            self.play_order.reset(self.queue.len(), index);
            if !already_playing {
                if self.track_is_selected(&track) {
                    self.toggle_playback(cx);
                } else {
                    self.play_track(track, cx);
                }
            }
            cx.notify();
        } else if !self.track_is_active(&track) {
            self.play_from_list(track, cx);
        }
    }

    fn start_playlist_from_keyboard(&mut self, playlist: &Playlist, cx: &mut Context<Self>) {
        let key = playlist.key();
        if self.pending_collection.as_deref() == Some(key.as_str()) {
            return;
        }
        if self.queue_collection.as_deref() == Some(key.as_str()) && self.playback.is_active() {
            return;
        }
        self.toggle_playlist(&key, cx);
    }

    fn activate_content_selection(&mut self, play: bool, cx: &mut Context<Self>) {
        if self.page == Page::Track {
            if let Some(track) = self.viewed_track.clone() {
                self.start_track_from_keyboard(track, cx);
            }
            return;
        }
        let Some(row) = self
            .content_cursor
            .and_then(|index| self.content_rows.get(index))
            .copied()
        else {
            return;
        };
        match row {
            ContentRow::Track(index) => {
                if let Some(track) = self.tracks.get(index).cloned() {
                    if play {
                        self.start_track_from_keyboard(track, cx);
                    } else {
                        self.open_track(track, cx);
                    }
                }
            }
            ContentRow::Playlist(source, index) => {
                let playlist = match source {
                    PlaylistSource::Library => self.playlists.get(index),
                    PlaylistSource::Search => self.search_playlists.get(index),
                    PlaylistSource::Artist => self.artist_playlists.get(index),
                }
                .cloned();
                if let Some(playlist) = playlist {
                    if play {
                        self.start_playlist_from_keyboard(&playlist, cx);
                    } else {
                        self.open_playlist(playlist, cx);
                    }
                }
            }
            ContentRow::Artist(following, index) if !play => {
                let user = if following {
                    self.following.get(index)
                } else {
                    self.search_users.get(index)
                }
                .cloned();
                if let Some(user) = user {
                    self.open_artist(user, cx);
                }
            }
            _ => {}
        }
    }

    pub(super) fn activate_keyboard_selection(
        &mut self,
        play: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.keyboard_selection_visible
            && (self.keyboard_region != KeyboardRegion::Content || self.page != Page::Track)
        {
            return;
        }
        match self.keyboard_region {
            KeyboardRegion::Sidebar => {
                let Some(index) = self.sidebar_cursor else {
                    return;
                };
                if let Some(page) = [Page::Home, Page::Feed, Page::Search, Page::Library]
                    .get(index)
                    .cloned()
                {
                    self.navigate_to(page, cx);
                    self.keyboard_region = KeyboardRegion::Content;
                } else if let Some(playlist) = index
                    .checked_sub(4)
                    .and_then(|playlist_index| self.playlists.get(playlist_index))
                    .cloned()
                {
                    if play {
                        self.start_playlist_from_keyboard(&playlist, cx);
                    } else {
                        self.open_playlist(playlist, cx);
                        self.keyboard_region = KeyboardRegion::Content;
                    }
                }
            }
            KeyboardRegion::Queue => {
                if let Some(index) = self.queue_cursor
                    && let Some(track) = self.queue.get(index).cloned()
                {
                    self.bump_collection_generation();
                    self.pending_collection = None;
                    self.queue_index = index;
                    self.play_order.reset(self.queue.len(), index);
                    if !self.track_is_active(&track) {
                        if self.track_is_selected(&track) {
                            self.toggle_playback(cx);
                        } else {
                            self.play_track(track, cx);
                        }
                    }
                    cx.notify();
                }
            }
            KeyboardRegion::Content => {
                self.activate_content_selection(play, cx);
                if self.page == Page::Track {
                    return;
                }
            }
        }
        self.keyboard_focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn change_tab_from_keyboard(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.keyboard_region != KeyboardRegion::Content {
            return;
        }
        let (tabs, selected): (&[&'static str], &str) = match self.page {
            Page::Library => (
                &[
                    "Favorites",
                    "Playlists",
                    "Albums",
                    "Stations",
                    "Following",
                    "History",
                ],
                self.library_tab,
            ),
            Page::Artist(_) => (
                &[
                    "All",
                    "Popular tracks",
                    "Tracks",
                    "Albums",
                    "Playlists",
                    "Reposts",
                ],
                self.artist_tab,
            ),
            Page::Search => (&["Tracks", "Artists", "Playlists"], self.search_tab),
            _ => return,
        };
        let current = tabs.iter().position(|tab| *tab == selected).unwrap_or(0);
        let last = tabs.len().saturating_sub(1);
        let next = if forward {
            current.saturating_add(1).min(last)
        } else {
            current.saturating_sub(1)
        };
        if current == next {
            return;
        }
        let Some(&tab) = tabs.get(next) else {
            return;
        };
        match self.page {
            Page::Library => self.select_library_tab(tab, cx),
            Page::Artist(_) => {
                self.remember(cx);
                self.select_artist_tab(tab, cx);
            }
            Page::Search => {
                self.remember(cx);
                self.search_tab = tab;
                self.search(cx);
            }
            _ => {}
        }
    }
}
