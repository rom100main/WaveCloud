//! Pure keyboard region/cursor state machine ([`KeyboardNavigation`])
//! and GPUI action bindings for [`WorkspaceView`].
use gpui_kit::{
    App, Context, Div, Focusable, InteractiveElement, KeyBinding, ScrollStrategy, Stateful, Window,
};

use super::catalog::ContentRow;
use super::playback::PlaybackController;
use super::{Page, WorkspaceView};
use crate::soundcloud::{Playlist, Track};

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
            MoveSelectionHome,
            MoveSelectionEnd,
            PageSelectionUp,
            PageSelectionDown,
            DismissSelection,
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
    ActivateSelection, DismissSelection, FocusContent, FocusQueue, FocusSearch, FocusSidebar,
    MoveSelectionDown, MoveSelectionEnd, MoveSelectionHome, MoveSelectionUp, NavigateBack,
    NavigateForward, NextTab, NextTrack, PageSelectionDown, PageSelectionUp, PlaySelection,
    PreviousTab, PreviousTrack, TogglePlayback,
};

pub(super) const SIDEBAR_NAV: &[(&str, Page)] = &[
    ("Home", Page::Home),
    ("Feed", Page::Feed),
    ("Search", Page::Search),
    ("Library", Page::Library),
];

/// Keyboard focus region in the workspace.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeyboardRegion {
    #[default]
    Content,
    Sidebar,
    Queue,
}

/// Current item counts for each keyboard-navigable region.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RegionCounts {
    pub sidebar: usize,
    pub content: usize,
    pub queue: usize,
}

/// Pure state machine tracking the active keyboard region, cursor visibility,
/// and per-region selection indices.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyboardNavigation {
    region: KeyboardRegion,
    visible: bool,
    sidebar_cursor: Option<usize>,
    content_cursor: Option<usize>,
    queue_cursor: Option<usize>,
}

impl KeyboardNavigation {
    #[must_use]
    pub const fn region(&self) -> KeyboardRegion {
        self.region
    }

    #[must_use]
    pub const fn is_visible(&self) -> bool {
        self.visible
    }

    #[must_use]
    pub const fn cursor(&self, region: KeyboardRegion) -> Option<usize> {
        match region {
            KeyboardRegion::Sidebar => self.sidebar_cursor,
            KeyboardRegion::Content => self.content_cursor,
            KeyboardRegion::Queue => self.queue_cursor,
        }
    }

    #[must_use]
    pub fn is_focused(&self, region: KeyboardRegion, index: usize) -> bool {
        self.visible && self.region == region && self.cursor(region) == Some(index)
    }

    pub const fn set_region(&mut self, region: KeyboardRegion) {
        self.region = region;
    }

    pub const fn hide(&mut self) {
        self.visible = false;
    }

    pub const fn clear_content_cursor(&mut self) {
        self.content_cursor = None;
    }

    pub fn focus_region(
        &mut self,
        region: KeyboardRegion,
        counts: RegionCounts,
        is_track_page: bool,
        queue_index: usize,
    ) -> Option<usize> {
        self.region = region;
        self.visible = true;
        match region {
            KeyboardRegion::Sidebar => {
                let target = counts
                    .sidebar
                    .checked_sub(1)
                    .map(|last| self.sidebar_cursor.unwrap_or(0).min(last));
                self.sidebar_cursor = target;
                target
            }
            KeyboardRegion::Content => {
                if is_track_page {
                    return None;
                }
                let target = counts
                    .content
                    .checked_sub(1)
                    .map(|last| self.content_cursor.unwrap_or(0).min(last));
                self.content_cursor = target;
                target
            }
            KeyboardRegion::Queue => {
                let target = counts
                    .queue
                    .checked_sub(1)
                    .map(|last| queue_index.min(last));
                self.queue_cursor = target;
                target
            }
        }
    }

    pub fn move_vertical(
        &mut self,
        down: bool,
        counts: RegionCounts,
        is_track_page: bool,
    ) -> Option<usize> {
        self.visible = true;
        match self.region {
            KeyboardRegion::Content if !is_track_page => {
                self.content_cursor = advance_selection(self.content_cursor, counts.content, down);
                self.content_cursor
            }
            KeyboardRegion::Sidebar => {
                self.sidebar_cursor = advance_selection(self.sidebar_cursor, counts.sidebar, down);
                self.sidebar_cursor
            }
            KeyboardRegion::Queue => {
                self.queue_cursor = advance_selection(self.queue_cursor, counts.queue, down);
                self.queue_cursor
            }
            KeyboardRegion::Content => None,
        }
    }

    pub fn move_by_page(
        &mut self,
        down: bool,
        page_size: usize,
        counts: RegionCounts,
        is_track_page: bool,
    ) -> Option<usize> {
        self.visible = true;
        let step = |cursor: Option<usize>, len: usize| {
            let last = len.checked_sub(1)?;
            Some(match cursor {
                Some(ix) if down => ix.saturating_add(page_size).min(last),
                Some(ix) => ix.saturating_sub(page_size).min(last),
                None if down => 0,
                None => last,
            })
        };
        match self.region {
            KeyboardRegion::Content if !is_track_page => {
                self.content_cursor = step(self.content_cursor, counts.content);
                self.content_cursor
            }
            KeyboardRegion::Sidebar => {
                self.sidebar_cursor = step(self.sidebar_cursor, counts.sidebar);
                self.sidebar_cursor
            }
            KeyboardRegion::Queue => {
                self.queue_cursor = step(self.queue_cursor, counts.queue);
                self.queue_cursor
            }
            KeyboardRegion::Content => None,
        }
    }

    pub fn move_to_edge(
        &mut self,
        end: bool,
        counts: RegionCounts,
        is_track_page: bool,
    ) -> Option<usize> {
        self.visible = true;
        let target_for = |len: usize| {
            let last = len.checked_sub(1)?;
            Some(if end { last } else { 0 })
        };
        match self.region {
            KeyboardRegion::Content if !is_track_page => {
                self.content_cursor = target_for(counts.content);
                self.content_cursor
            }
            KeyboardRegion::Sidebar => {
                self.sidebar_cursor = target_for(counts.sidebar);
                self.sidebar_cursor
            }
            KeyboardRegion::Queue => {
                self.queue_cursor = target_for(counts.queue);
                self.queue_cursor
            }
            KeyboardRegion::Content => None,
        }
    }
}

#[must_use]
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
    let nav_list = Some("SoundCumulus && ListNavigation && !Input");
    let mut bindings = vec![
        KeyBinding::new("space", TogglePlayback, list),
        KeyBinding::new("up", MoveSelectionUp, list),
        KeyBinding::new("down", MoveSelectionDown, list),
        KeyBinding::new("home", MoveSelectionHome, nav_list),
        KeyBinding::new("end", MoveSelectionEnd, nav_list),
        KeyBinding::new("pageup", PageSelectionUp, nav_list),
        KeyBinding::new("pagedown", PageSelectionDown, nav_list),
        KeyBinding::new("escape", DismissSelection, app),
        KeyBinding::new("escape", DismissSelection, search),
        KeyBinding::new("enter", ActivateSelection, nav_list),
        KeyBinding::new("left", PreviousTab, nav_list),
        KeyBinding::new("right", NextTab, nav_list),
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

#[must_use]
pub(super) fn advance_selection(current: Option<usize>, len: usize, down: bool) -> Option<usize> {
    let last = len.checked_sub(1)?;
    Some(match current {
        Some(index) if down => index.saturating_add(1).min(last),
        Some(index) => index.saturating_sub(1).min(last),
        None if down => 0,
        None => last,
    })
}

impl WorkspaceView {
    fn region_counts(&self, cx: &App) -> RegionCounts {
        RegionCounts {
            sidebar: SIDEBAR_NAV.len().saturating_add(self.auth.playlists.len()),
            content: self.projection.rows().len(),
            queue: self.playback.read(cx).queue().len(),
        }
    }

    pub(super) fn bind_keyboard_actions(root: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        root.on_action(cx.listener(|this, _: &TogglePlayback, _, cx| {
            this.playback
                .update(cx, PlaybackController::toggle_playback);
        }))
        .on_action(cx.listener(|this, _: &MoveSelectionUp, window, cx| {
            this.move_keyboard_selection(false, window, cx);
        }))
        .on_action(cx.listener(|this, _: &MoveSelectionDown, window, cx| {
            this.move_keyboard_selection(true, window, cx);
        }))
        .on_action(cx.listener(|this, _: &MoveSelectionHome, window, cx| {
            this.move_keyboard_edge(false, window, cx);
        }))
        .on_action(cx.listener(|this, _: &MoveSelectionEnd, window, cx| {
            this.move_keyboard_edge(true, window, cx);
        }))
        .on_action(cx.listener(|this, _: &PageSelectionUp, window, cx| {
            this.move_keyboard_page(false, window, cx);
        }))
        .on_action(cx.listener(|this, _: &PageSelectionDown, window, cx| {
            this.move_keyboard_page(true, window, cx);
        }))
        .on_action(cx.listener(|this, _: &DismissSelection, window, cx| {
            this.hide_keyboard_selection();
            this.keyboard_focus.focus(window, cx);
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &ActivateSelection, window, cx| {
            this.activate_keyboard_selection(false, window, cx);
        }))
        .on_action(cx.listener(|this, _: &PlaySelection, window, cx| {
            this.activate_keyboard_selection(true, window, cx);
        }))
        .on_action(cx.listener(|this, _: &PreviousTrack, _, cx| {
            this.playback.update(cx, |p, cx| {
                let _ = p.shift_queue(false, false, cx);
            });
        }))
        .on_action(cx.listener(|this, _: &NextTrack, _, cx| {
            this.playback.update(cx, |p, cx| {
                let _ = p.shift_queue(true, false, cx);
            });
        }))
        .on_action(cx.listener(|this, _: &PreviousTab, _, cx| {
            this.change_tab_from_keyboard(false, cx);
        }))
        .on_action(cx.listener(|this, _: &NextTab, _, cx| this.change_tab_from_keyboard(true, cx)))
        .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
            this.search_input
                .read(cx)
                .focus_handle(cx)
                .focus(window, cx);
        }))
        .on_action(cx.listener(|this, _: &NavigateBack, window, cx| {
            this.keyboard.set_region(KeyboardRegion::Content);
            this.history_step(true, window, cx);
            this.keyboard_focus.focus(window, cx);
        }))
        .on_action(cx.listener(|this, _: &NavigateForward, window, cx| {
            this.keyboard.set_region(KeyboardRegion::Content);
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
        let counts = self.region_counts(cx);
        let is_track_page = matches!(self.browse.page, Page::Track(_));
        let queue_index = self.playback.read(cx).queue_index();
        let target = self
            .keyboard
            .focus_region(region, counts, is_track_page, queue_index);
        match region {
            KeyboardRegion::Content => {
                if let Some(index) = target {
                    self.content_scroll
                        .scroll_to_reveal_item(index.saturating_add(1));
                }
                self.invalidate_content_selection();
            }
            KeyboardRegion::Queue => {
                if let Some(index) = target {
                    self.queue_scroll
                        .scroll_to_item(index, ScrollStrategy::Nearest);
                }
            }
            KeyboardRegion::Sidebar => {}
        }
        self.keyboard_focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn invalidate_content_selection(&self) {
        if self.keyboard.is_visible()
            && self.keyboard.region() == KeyboardRegion::Content
            && let Some(index) = self.keyboard.cursor(KeyboardRegion::Content)
            && let Some(item_index) = index.checked_add(1)
            && item_index < self.content_scroll.item_count()
        {
            self.content_scroll
                .remeasure_items(item_index..item_index.saturating_add(1));
        }
    }

    pub(super) fn hide_keyboard_selection(&mut self) {
        self.invalidate_content_selection();
        self.keyboard.hide();
    }

    fn reveal_active_cursor(&self, cursor: Option<usize>, is_track_page: bool) {
        match self.keyboard.region() {
            KeyboardRegion::Content if !is_track_page => {
                if let Some(index) = cursor {
                    self.content_scroll
                        .scroll_to_reveal_item(index.saturating_add(1));
                }
            }
            KeyboardRegion::Sidebar => {
                if let Some(playlist_index) =
                    cursor.and_then(|index| index.checked_sub(SIDEBAR_NAV.len()))
                {
                    self.sidebar_scroll
                        .scroll_to_item(playlist_index, ScrollStrategy::Nearest);
                }
            }
            KeyboardRegion::Queue => {
                if let Some(index) = cursor {
                    self.queue_scroll
                        .scroll_to_item(index, ScrollStrategy::Nearest);
                }
            }
            KeyboardRegion::Content => {}
        }
    }

    fn move_keyboard_selection(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.invalidate_content_selection();
        let counts = self.region_counts(cx);
        let is_track_page = matches!(self.browse.page, Page::Track(_));
        let cursor = self.keyboard.move_vertical(down, counts, is_track_page);
        self.reveal_active_cursor(cursor, is_track_page);
        self.invalidate_content_selection();
        self.keyboard_focus.focus(window, cx);
        cx.notify();
    }

    fn move_keyboard_edge(&mut self, end: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.invalidate_content_selection();
        let counts = self.region_counts(cx);
        let is_track_page = matches!(self.browse.page, Page::Track(_));
        let cursor = self.keyboard.move_to_edge(end, counts, is_track_page);
        self.reveal_active_cursor(cursor, is_track_page);
        self.invalidate_content_selection();
        self.keyboard_focus.focus(window, cx);
        cx.notify();
    }

    fn move_keyboard_page(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        const PAGE_STEP: usize = 8;
        self.invalidate_content_selection();
        let counts = self.region_counts(cx);
        let is_track_page = matches!(self.browse.page, Page::Track(_));
        let cursor = self
            .keyboard
            .move_by_page(down, PAGE_STEP, counts, is_track_page);
        self.reveal_active_cursor(cursor, is_track_page);
        self.invalidate_content_selection();
        self.keyboard_focus.focus(window, cx);
        cx.notify();
    }

    fn start_track_from_keyboard(&self, track: Track, cx: &mut Context<Self>) {
        if let Page::Playlist(id) = &self.browse.page {
            let playlist_id = id.clone();
            let tracks = self.browse.tracks.clone();
            self.playback.update(cx, |playback, cx| {
                playback.play_from_playlist(playlist_id, &tracks, track, cx);
            });
            cx.notify();
        } else if !self.playback.read(cx).is_track_active(&track.id) {
            self.play_track_from_browse(track, cx);
        }
    }

    fn start_playlist_from_keyboard(&self, playlist: &Playlist, cx: &mut Context<Self>) {
        if self.playback.read(cx).is_collection_active(&playlist.id) {
            return;
        }
        let id = playlist.id.clone();
        self.playback
            .update(cx, |playback, cx| playback.toggle_playlist(&id, cx));
    }

    fn activate_content_selection(&mut self, play: bool, cx: &mut Context<Self>) {
        if let Some(track) = self.browse.page.viewed_track().cloned() {
            self.start_track_from_keyboard(track, cx);
            return;
        }
        let Some(row) = self
            .keyboard
            .cursor(KeyboardRegion::Content)
            .and_then(|index| self.projection.rows().get(index))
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
            ContentRow::Artist(source, index) if !play => {
                if let Some(user) = self.artist_at(source, index).cloned() {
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
        let is_track_page = matches!(self.browse.page, Page::Track(_));
        if !self.keyboard.is_visible()
            && (self.keyboard.region() != KeyboardRegion::Content || !is_track_page)
        {
            return;
        }
        match self.keyboard.region() {
            KeyboardRegion::Sidebar => {
                let Some(index) = self.keyboard.cursor(KeyboardRegion::Sidebar) else {
                    return;
                };
                if let Some((_, page)) = SIDEBAR_NAV.get(index) {
                    self.navigate_to(page.clone(), cx);
                    self.keyboard.set_region(KeyboardRegion::Content);
                } else if let Some(playlist) = index
                    .checked_sub(SIDEBAR_NAV.len())
                    .and_then(|ix| self.auth.playlists.get(ix))
                    .cloned()
                {
                    if play {
                        self.start_playlist_from_keyboard(&playlist, cx);
                    } else {
                        self.open_playlist(playlist, cx);
                        self.keyboard.set_region(KeyboardRegion::Content);
                    }
                }
            }
            KeyboardRegion::Queue => {
                if let Some(index) = self.keyboard.cursor(KeyboardRegion::Queue) {
                    self.playback.update(cx, |playback, cx| {
                        playback.select_queue_entry(index, true, cx);
                    });
                }
            }
            KeyboardRegion::Content => {
                self.activate_content_selection(play, cx);
                if matches!(self.browse.page, Page::Track(_)) {
                    return;
                }
            }
        }
        self.keyboard_focus.focus(window, cx);
        cx.notify();
    }

    fn change_tab_from_keyboard(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.keyboard.region() != KeyboardRegion::Content {
            return;
        }
        match self.browse.page {
            Page::Library => {
                if let Some(tab) = self.browse.library_tab.step(forward) {
                    self.select_library_tab(tab, cx);
                }
            }
            Page::Artist(_) => {
                if let Some(tab) = self.browse.artist_tab.step(forward) {
                    self.remember(cx);
                    self.select_artist_tab(tab, cx);
                }
            }
            Page::Search => {
                if let Some(tab) = self.browse.search_tab.step(forward) {
                    self.remember(cx);
                    self.browse.search_tab = tab;
                    self.search(cx);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_bindings_parse_cleanly() {
        assert!(!shortcut_bindings().is_empty());
    }

    #[test]
    fn keyboard_navigation_switches_regions_clamps_and_moves_to_edges() {
        let mut nav = KeyboardNavigation::default();
        let counts = RegionCounts {
            sidebar: 6,
            content: 10,
            queue: 4,
        };
        assert_eq!(
            nav.focus_region(KeyboardRegion::Sidebar, counts, false, 0),
            Some(0)
        );
        assert!(nav.is_focused(KeyboardRegion::Sidebar, 0));

        assert_eq!(nav.move_vertical(true, counts, false), Some(1));
        assert_eq!(nav.move_to_edge(true, counts, false), Some(5));
        assert_eq!(nav.move_to_edge(false, counts, false), Some(0));

        assert_eq!(
            nav.focus_region(KeyboardRegion::Queue, counts, false, 2),
            Some(2)
        );
        assert!(nav.is_focused(KeyboardRegion::Queue, 2));

        // Shrinking list clamps cursor cleanly
        let shrunk = RegionCounts {
            sidebar: 2,
            content: 0,
            queue: 1,
        };
        assert_eq!(nav.move_vertical(true, shrunk, false), Some(0));
        nav.hide();
        assert!(!nav.is_focused(KeyboardRegion::Queue, 0));
    }
}
