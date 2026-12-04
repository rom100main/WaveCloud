use super::content::{ARTIST_TABS, LIBRARY_TABS, SEARCH_TABS};
use super::{ContentRow, KeyboardRegion, Page, SoundCumulus};
use crate::api::{Playlist, Track};
use gpui_kit::{
    App, Context, Div, Focusable, InteractiveElement, KeyBinding, ScrollStrategy, Stateful, Window,
};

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

use action_defs::{
    ActivateSelection, FocusContent, FocusQueue, FocusSearch, FocusSidebar, MoveSelectionDown,
    MoveSelectionUp, NavigateBack, NavigateForward, NextTab, NextTrack, PlaySelection, PreviousTab,
    PreviousTrack, TogglePlayback,
};

pub(super) const SIDEBAR_NAV: &[(&str, Page)] = &[
    ("Home", Page::Home),
    ("Feed", Page::Feed),
    ("Search", Page::Search),
    ("Library", Page::Library),
];

pub(super) fn shortcut_bindings() -> Vec<KeyBinding> {
    let list = Some("SoundCumulus && !Input");
    let app = Some("SoundCumulus");
    let search = Some("SoundCumulus > Input");
    macro_rules! primary {
        ($key:literal, $action:expr, $ctx:expr) => {
            [
                KeyBinding::new(concat!("cmd-", $key), $action, $ctx),
                KeyBinding::new(concat!("ctrl-", $key), $action, $ctx),
            ]
        };
    }
    let mut bindings = vec![
        KeyBinding::new("space", TogglePlayback, list),
        KeyBinding::new("up", MoveSelectionUp, list),
        KeyBinding::new("down", MoveSelectionDown, list),
        KeyBinding::new(
            "enter",
            ActivateSelection,
            Some("SoundCumulus && ListNavigation && !Input"),
        ),
        KeyBinding::new("left", PreviousTab, list),
        KeyBinding::new("right", NextTab, list),
        KeyBinding::new("alt-left", NavigateBack, app),
        KeyBinding::new("alt-right", NavigateForward, app),
        KeyBinding::new("alt-left", NavigateBack, search),
        KeyBinding::new("alt-right", NavigateForward, search),
    ];
    bindings.extend(primary!("enter", PlaySelection, list));
    bindings.extend(primary!("left", PreviousTrack, app));
    bindings.extend(primary!("right", NextTrack, app));
    bindings.extend(primary!("left", PreviousTrack, search));
    bindings.extend(primary!("right", NextTrack, search));
    bindings.extend(primary!("f", FocusSearch, app));
    bindings.extend(primary!("1", FocusSidebar, app));
    bindings.extend(primary!("2", FocusContent, app));
    bindings.extend(primary!("3", FocusQueue, app));
    bindings
}

pub fn init_shortcuts(cx: &mut App) {
    cx.bind_keys(shortcut_bindings());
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
    pub(super) fn bind_keyboard_actions(root: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        root.on_action(cx.listener(|this, _: &TogglePlayback, _, cx| this.toggle_playback(cx)))
            .on_action(cx.listener(|this, _: &MoveSelectionUp, window, cx| {
                this.move_keyboard_selection(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &MoveSelectionDown, window, cx| {
                this.move_keyboard_selection(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ActivateSelection, window, cx| {
                this.activate_keyboard_selection(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &PlaySelection, window, cx| {
                this.activate_keyboard_selection(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &PreviousTrack, _, cx| {
                this.shift_queue(false, false, cx);
            }))
            .on_action(cx.listener(|this, _: &NextTrack, _, cx| {
                this.shift_queue(true, false, cx);
            }))
            .on_action(cx.listener(|this, _: &PreviousTab, _, cx| {
                this.change_tab_from_keyboard(false, cx);
            }))
            .on_action(
                cx.listener(|this, _: &NextTab, _, cx| this.change_tab_from_keyboard(true, cx)),
            )
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                this.search_input
                    .read(cx)
                    .focus_handle(cx)
                    .focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &NavigateBack, window, cx| {
                this.keyboard_region = KeyboardRegion::Content;
                this.history_step(true, window, cx);
                this.keyboard_focus.focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &NavigateForward, window, cx| {
                this.keyboard_region = KeyboardRegion::Content;
                this.history_step(false, window, cx);
                this.keyboard_focus.focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusSidebar, window, cx| {
                this.focus_keyboard_region(KeyboardRegion::Sidebar, window, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusContent, window, cx| {
                this.focus_keyboard_region(KeyboardRegion::Content, window, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusQueue, window, cx| {
                this.focus_keyboard_region(KeyboardRegion::Queue, window, cx);
            }))
    }

    fn focus_keyboard_region(
        &mut self,
        region: KeyboardRegion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.hide_keyboard_selection();
        self.keyboard_region = region;
        self.keyboard_selection_visible = true;
        match region {
            KeyboardRegion::Sidebar => {
                let last = self
                    .session
                    .playlists
                    .len()
                    .saturating_add(SIDEBAR_NAV.len().saturating_sub(1));
                self.sidebar_cursor = Some(self.sidebar_cursor.unwrap_or(0).min(last));
            }
            KeyboardRegion::Content => {
                if self.browse.page != Page::Track && !self.content_rows.is_empty() {
                    let index = self
                        .content_cursor
                        .unwrap_or(0)
                        .min(self.content_rows.len().saturating_sub(1));
                    self.content_cursor = Some(index);
                    self.content_scroll
                        .scroll_to_reveal_item(index.saturating_add(1));
                }
                self.invalidate_content_selection();
            }
            KeyboardRegion::Queue => {
                self.queue_cursor = (!self.session.queue.is_empty()).then_some(
                    self.session
                        .queue_index
                        .min(self.session.queue.len().saturating_sub(1)),
                );
                if let Some(index) = self.queue_cursor {
                    self.queue_scroll
                        .scroll_to_item(index, ScrollStrategy::Nearest);
                }
            }
        }
        self.keyboard_focus.focus(window, cx);
        cx.notify();
    }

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

    fn move_keyboard_selection(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.invalidate_content_selection();
        self.keyboard_selection_visible = true;
        match self.keyboard_region {
            KeyboardRegion::Content if self.browse.page != Page::Track => {
                self.content_cursor =
                    advance_selection(self.content_cursor, self.content_rows.len(), down);
                if let Some(index) = self.content_cursor {
                    self.content_scroll
                        .scroll_to_reveal_item(index.saturating_add(1));
                }
            }
            KeyboardRegion::Sidebar => {
                let nav_len = SIDEBAR_NAV.len();
                self.sidebar_cursor = advance_selection(
                    self.sidebar_cursor,
                    self.session.playlists.len().saturating_add(nav_len),
                    down,
                );
                if let Some(playlist_index) = self
                    .sidebar_cursor
                    .and_then(|index| index.checked_sub(nav_len))
                {
                    self.sidebar_scroll
                        .scroll_to_item(playlist_index, ScrollStrategy::Nearest);
                }
            }
            KeyboardRegion::Queue => {
                self.queue_cursor =
                    advance_selection(self.queue_cursor, self.session.queue.len(), down);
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
        if let Page::Playlist(id) = &self.browse.page
            && let Some(index) = self
                .browse
                .tracks
                .iter()
                .position(|item| item.key() == track.key())
        {
            self.session.queue = self.browse.tracks.clone();
            self.session.queue_collection = Some(id.clone());
            self.session.queue_favorites_generation = None;
            self.select_queue_track(index, track, true, cx);
            cx.notify();
        } else if !self.track_is_active(&track) {
            self.play_from_list(track, cx);
        }
    }

    fn start_playlist_from_keyboard(&mut self, playlist: &Playlist, cx: &mut Context<Self>) {
        let key = playlist.key();
        if self.session.pending_collection.as_deref() == Some(key.as_str())
            || (self.session.queue_collection.as_deref() == Some(key.as_str())
                && self.session.playback.is_active())
        {
            return;
        }
        self.toggle_playlist(&key, cx);
    }

    fn activate_content_selection(&mut self, play: bool, cx: &mut Context<Self>) {
        if self.browse.page == Page::Track {
            if let Some(track) = self.browse.viewed_track.clone() {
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
                if let Some(track) = self.browse.tracks.get(index).cloned() {
                    if play {
                        self.start_track_from_keyboard(track, cx);
                    } else {
                        self.open_track(track, cx);
                    }
                }
            }
            ContentRow::Playlist(source, index) => {
                if let Some(playlist) = self.playlist_at(source, index).cloned() {
                    if play {
                        self.start_playlist_from_keyboard(&playlist, cx);
                    } else {
                        self.open_playlist(playlist, cx);
                    }
                }
            }
            ContentRow::Artist(following, index) if !play => {
                if let Some(user) = self.artist_at(following, index).cloned() {
                    self.open_artist(user, cx);
                }
            }
            _ => {}
        }
    }

    fn activate_keyboard_selection(
        &mut self,
        play: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.keyboard_selection_visible
            && (self.keyboard_region != KeyboardRegion::Content || self.browse.page != Page::Track)
        {
            return;
        }
        match self.keyboard_region {
            KeyboardRegion::Sidebar => {
                let Some(index) = self.sidebar_cursor else {
                    return;
                };
                if let Some((_, page)) = SIDEBAR_NAV.get(index) {
                    self.navigate_to(page.clone(), cx);
                    self.keyboard_region = KeyboardRegion::Content;
                } else if let Some(playlist) = index
                    .checked_sub(SIDEBAR_NAV.len())
                    .and_then(|ix| self.session.playlists.get(ix))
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
                    && let Some(track) = self.session.queue.get(index).cloned()
                {
                    self.select_queue_track(index, track, true, cx);
                }
            }
            KeyboardRegion::Content => {
                self.activate_content_selection(play, cx);
                if self.browse.page == Page::Track {
                    return;
                }
            }
        }
        self.keyboard_focus.focus(window, cx);
        cx.notify();
    }

    fn change_tab_from_keyboard(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.keyboard_region != KeyboardRegion::Content {
            return;
        }
        let (tabs, selected) = match self.browse.page {
            Page::Library => (LIBRARY_TABS, self.browse.library_tab),
            Page::Artist(_) => (ARTIST_TABS, self.browse.artist_tab),
            Page::Search => (SEARCH_TABS, self.browse.search_tab),
            _ => return,
        };
        let current = tabs.iter().position(|tab| *tab == selected).unwrap_or(0);
        let next = if forward {
            current.saturating_add(1).min(tabs.len().saturating_sub(1))
        } else {
            current.saturating_sub(1)
        };
        if current == next {
            return;
        }
        let Some(&tab) = tabs.get(next) else {
            return;
        };
        match self.browse.page {
            Page::Library => self.select_library_tab(tab, cx),
            Page::Artist(_) => {
                self.remember(cx);
                self.select_artist_tab(tab, cx);
            }
            Page::Search => {
                self.remember(cx);
                self.browse.search_tab = tab;
                self.search(cx);
            }
            _ => {}
        }
    }
}
