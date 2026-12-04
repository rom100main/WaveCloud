mod catalog;
mod collections;
mod components;
mod content;
mod keyboard;
mod navigation;
mod playback;
mod player_controls;
mod session;
mod shell;

pub use keyboard::init_shortcuts;

use crate::api::{Comment, Playlist, Track, User};
use crate::comment_timeline::CommentTimeline;
use crate::login::LoginView;
use crate::play_order::PlayOrder;
use crate::player::Player;
use gpui_kit::component::{
    input::{InputEvent, InputState},
    slider::{SliderEvent, SliderState},
};
use gpui_kit::{
    App, AppContext, Context, Entity, FocusHandle, ListAlignment, ListOffset, ListState,
    Subscription, Task, UniformListScrollHandle, Window, px,
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Generation(u64);

impl Generation {
    const fn bump(&mut self) -> Self {
        self.0 = self.0.wrapping_add(1);
        *self
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum PlaybackState {
    #[default]
    Idle,
    Loading {
        play_when_ready: bool,
    },
    Playing,
    Paused,
}

impl PlaybackState {
    const fn is_playing(self) -> bool {
        matches!(self, Self::Playing)
    }

    const fn is_loading(self) -> bool {
        matches!(self, Self::Loading { .. })
    }

    const fn is_active(self) -> bool {
        matches!(
            self,
            Self::Playing
                | Self::Loading {
                    play_when_ready: true
                }
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum KeyboardRegion {
    Content,
    Sidebar,
    Queue,
}

#[derive(Clone, PartialEq)]
enum Page {
    Home,
    Feed,
    Search,
    Library,
    Playlist(String),
    Artist(User),
    Track,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ContentRow {
    Track(usize),
    Playlist(PlaylistSource, usize),
    Artist(bool, usize),
    Comment(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PlaylistSource {
    Library,
    Search,
    Artist,
}

#[derive(Clone, PartialEq)]
struct ContentRevision {
    page: Page,
    library_tab: &'static str,
    search_tab: &'static str,
    artist_tab: &'static str,
    request_generation: Generation,
    view_generation: Generation,
    view_loading: bool,
    loading: bool,
    signed_in: bool,
    status: Option<String>,
    lengths: [usize; 7],
}

impl ContentRevision {
    fn same_view(&self, other: &Self) -> bool {
        self.page == other.page
            && self.library_tab == other.library_tab
            && self.search_tab == other.search_tab
            && self.artist_tab == other.artist_tab
            && self.request_generation == other.request_generation
    }
}

fn update_content_list(
    state: &ListState,
    previous: Option<&ContentRevision>,
    revision: &ContentRevision,
    old_rows: &[ContentRow],
    rows: &[ContentRow],
) {
    let append = previous.is_some_and(|previous| {
        previous.same_view(revision)
            && previous.view_generation == revision.view_generation
            && previous.signed_in == revision.signed_in
            && rows.starts_with(old_rows)
    });
    if append {
        let old_count = old_rows.len();
        if previous.is_some_and(|old| {
            old.loading != revision.loading
                || old.view_loading != revision.view_loading
                || old.status != revision.status
        }) || (old_count == 0 && !rows.is_empty())
        {
            state.splice(0..1, 1);
        }
        if rows.len() > old_count {
            let insert_at = old_count.saturating_add(1);
            state.splice(insert_at..insert_at, rows.len().saturating_sub(old_count));
        }
    } else {
        state.reset_with_uniform_height(rows.len().saturating_add(1), px(80.));
    }
}

#[derive(Clone)]
struct BrowseState {
    page: Page,
    viewed_track: Option<Track>,
    viewed_favorites_generation: Option<Generation>,
    library_tab: &'static str,
    search_tab: &'static str,
    artist_tab: &'static str,
    title: String,
    tracks: Vec<Track>,
    artist_playlists: Vec<Playlist>,
    following: Vec<User>,
    search_users: Vec<User>,
    search_playlists: Vec<Playlist>,
    loading: bool,
}

impl Default for BrowseState {
    fn default() -> Self {
        Self {
            page: Page::Home,
            viewed_track: None,
            viewed_favorites_generation: None,
            library_tab: "Favorites",
            search_tab: "Tracks",
            artist_tab: "All",
            title: String::new(),
            tracks: Vec::new(),
            artist_playlists: Vec::new(),
            following: Vec::new(),
            search_users: Vec::new(),
            search_playlists: Vec::new(),
            loading: false,
        }
    }
}

#[derive(Clone)]
struct NavigationSnapshot {
    browse: BrowseState,
    query: String,
}

#[derive(Default)]
struct SessionState {
    token: String,
    user: Option<User>,
    playlists: Vec<Playlist>,
    back_stack: Vec<NavigationSnapshot>,
    forward_stack: Vec<NavigationSnapshot>,
    submitted_query: String,
    selected: Option<Track>,
    viewed_waveform: Vec<u32>,
    viewed_comments: Vec<Comment>,
    view_loading: bool,
    queue: Vec<Track>,
    queue_collection: Option<String>,
    pending_collection: Option<String>,
    queue_favorites_generation: Option<Generation>,
    session_history: Vec<Track>,
    queue_index: usize,
    play_order: PlayOrder,
    waveform: Vec<u32>,
    playback: PlaybackState,
    position: f64,
    pending_seek: Option<u64>,
    comments: Vec<Comment>,
    status: Option<String>,
}

pub struct SoundCumulus {
    keyboard_focus: FocusHandle,
    keyboard_region: KeyboardRegion,
    keyboard_selection_visible: bool,
    content_cursor: Option<usize>,
    sidebar_cursor: Option<usize>,
    queue_cursor: Option<usize>,
    sidebar_scroll: UniformListScrollHandle,
    queue_scroll: UniformListScrollHandle,
    content_scroll: ListState,
    content_rows: Vec<ContentRow>,
    content_revision: Option<ContentRevision>,
    _content_subscription: Subscription,
    _focus_lost_subscription: Subscription,
    login: Option<LoginView>,
    login_poll_task: Option<Task<()>>,
    search_input: Entity<InputState>,
    _search_subscription: Subscription,
    seek_slider: Entity<SliderState>,
    detail_seek_slider: Entity<SliderState>,
    _detail_seek_subscription: Subscription,
    player_seek_focus: FocusHandle,
    detail_seek_focus: FocusHandle,
    comment_timeline: CommentTimeline,
    timeline_epoch: std::time::Instant,
    volume_slider: Entity<SliderState>,
    _volume_subscription: Subscription,
    _seek_subscription: Subscription,
    player: Player,
    browse: BrowseState,
    session: SessionState,
    request_generation: Generation,
    collection_generation: Generation,
    play_generation: Generation,
    view_generation: Generation,
    auth_generation: Generation,
}

impl SoundCumulus {
    fn playlist_at(&self, source: PlaylistSource, index: usize) -> Option<&Playlist> {
        match source {
            PlaylistSource::Library => self.session.playlists.get(index),
            PlaylistSource::Search => self.browse.search_playlists.get(index),
            PlaylistSource::Artist => self.browse.artist_playlists.get(index),
        }
    }

    fn artist_at(&self, following: bool, index: usize) -> Option<&User> {
        if following {
            self.browse.following.get(index)
        } else {
            self.browse.search_users.get(index)
        }
    }

    fn handle_search_focus(&mut self, cx: &mut Context<Self>) {
        self.hide_keyboard_selection();
        self.keyboard_region = KeyboardRegion::Content;
        if self.browse.page != Page::Search {
            self.remember(cx);
            self.browse.page = Page::Search;
            self.session.status = None;
            self.request_generation.bump();
            self.browse.loading = false;
            self.content_scroll.scroll_to(ListOffset::default());
            let query = self.search_input.read(cx).value().trim().to_string();
            if query.is_empty() {
                self.browse.tracks.clear();
                self.browse.search_users.clear();
                self.browse.search_playlists.clear();
                self.browse.title.clear();
            } else {
                self.session.submitted_query = query;
                self.search(cx);
            }
        }
        cx.notify();
    }

    fn subscribe_search_input(
        search_input: &Entity<InputState>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        cx.subscribe_in(
            search_input,
            window,
            |this, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } => {
                    this.search(cx);
                    this.keyboard_region = KeyboardRegion::Content;
                    this.keyboard_focus.focus(window, cx);
                }
                InputEvent::Focus => this.handle_search_focus(cx),
                _ => {}
            },
        )
    }

    fn subscribe_sliders(
        seek_slider: &Entity<SliderState>,
        detail_seek_slider: &Entity<SliderState>,
        volume_slider: &Entity<SliderState>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> (Subscription, Subscription, Subscription) {
        let detail_seek_subscription =
            cx.subscribe_in(detail_seek_slider, window, |this, _, event, window, cx| {
                if let SliderEvent::Change(value) = event {
                    this.ensure_viewed_track_playing(cx);
                    this.seek_fraction(value.end(), cx);
                    this.seek_slider
                        .update(cx, |slider, cx| slider.set_value(value.end(), window, cx));
                }
            });
        let volume_subscription = cx.subscribe_in(volume_slider, window, |this, _, event, _, _| {
            if let SliderEvent::Change(value) = event {
                this.player.set_volume(value.end());
            }
        });
        let seek_subscription =
            cx.subscribe_in(seek_slider, window, |this, _, event, window, cx| {
                if let SliderEvent::Change(value) = event {
                    this.seek_fraction(value.end(), cx);
                    if this.viewed_is_selected() {
                        this.detail_seek_slider
                            .update(cx, |slider, cx| slider.set_value(value.end(), window, cx));
                    }
                }
            });
        (
            seek_subscription,
            detail_seek_subscription,
            volume_subscription,
        )
    }

    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let keyboard_focus = cx.focus_handle();
        keyboard_focus.focus(window, cx);
        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search for artists, tracks and more")
        });
        let search_subscription = Self::subscribe_search_input(&search_input, window, cx);
        let seek_slider = cx.new(|_| SliderState::new().min(0.).max(1.).step(0.001));
        let detail_seek_slider = cx.new(|_| SliderState::new().min(0.).max(1.).step(0.001));
        let volume_slider = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(1.)
                .step(0.01)
                .default_value(0.8)
        });
        let (seek_subscription, detail_seek_subscription, volume_subscription) =
            Self::subscribe_sliders(
                &seek_slider,
                &detail_seek_slider,
                &volume_slider,
                window,
                cx,
            );
        let content_subscription = cx.observe_self(|this, cx| {
            this.sync_content_rows();
            this.sync_login_visibility(cx);
        });
        let focus_lost_subscription = cx.on_focus_lost(window, |this, window, cx| {
            let target = window
                .focus_lost_restore_target(cx)
                .unwrap_or_else(|| this.keyboard_focus.clone());
            target.focus(window, cx);
        });
        Self {
            keyboard_focus,
            keyboard_region: KeyboardRegion::Content,
            keyboard_selection_visible: false,
            content_cursor: None,
            sidebar_cursor: None,
            queue_cursor: None,
            sidebar_scroll: UniformListScrollHandle::new(),
            queue_scroll: UniformListScrollHandle::new(),
            content_scroll: ListState::new(1, ListAlignment::Top, px(300.)),
            content_rows: Vec::new(),
            content_revision: None,
            _content_subscription: content_subscription,
            _focus_lost_subscription: focus_lost_subscription,
            login: None,
            login_poll_task: None,
            search_input,
            _search_subscription: search_subscription,
            seek_slider,
            detail_seek_slider,
            _detail_seek_subscription: detail_seek_subscription,
            player_seek_focus: cx.focus_handle().tab_stop(true),
            detail_seek_focus: cx.focus_handle().tab_stop(true),
            comment_timeline: CommentTimeline::default(),
            timeline_epoch: std::time::Instant::now(),
            volume_slider,
            _volume_subscription: volume_subscription,
            _seek_subscription: seek_subscription,
            player: Player::new(),
            browse: BrowseState::default(),
            session: SessionState::default(),
            request_generation: Generation::default(),
            collection_generation: Generation::default(),
            play_generation: Generation::default(),
            view_generation: Generation::default(),
            auth_generation: Generation::default(),
        }
    }

    fn build_content_rows(&self) -> Vec<ContentRow> {
        let mut rows = Vec::new();
        match &self.browse.page {
            Page::Home if self.session.user.is_none() => {}
            Page::Home | Page::Feed | Page::Playlist(_) => {
                if !self.browse.loading {
                    rows.extend((0..self.browse.tracks.len()).map(ContentRow::Track));
                }
            }
            Page::Search if self.browse.search_tab == "Tracks" => {
                if !self.browse.loading {
                    rows.extend((0..self.browse.tracks.len()).map(ContentRow::Track));
                }
            }
            Page::Search if self.browse.search_tab == "Artists" => {
                rows.extend(
                    (0..self.browse.search_users.len()).map(|ix| ContentRow::Artist(false, ix)),
                );
            }
            Page::Search => rows.extend(
                (0..self.browse.search_playlists.len())
                    .map(|ix| ContentRow::Playlist(PlaylistSource::Search, ix)),
            ),
            Page::Library if matches!(self.browse.library_tab, "Favorites" | "History") => {
                if !self.browse.loading || self.browse.library_tab == "Favorites" {
                    rows.extend((0..self.browse.tracks.len()).map(ContentRow::Track));
                }
            }
            Page::Library if self.browse.library_tab == "Following" => {
                rows.extend(
                    (0..self.browse.following.len()).map(|ix| ContentRow::Artist(true, ix)),
                );
            }
            Page::Library => rows.extend(
                self.session
                    .playlists
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| match self.browse.library_tab {
                        "Albums" => item.is_album,
                        "Stations" => item.kind == "system-playlist",
                        _ => !item.is_album && item.kind != "system-playlist",
                    })
                    .map(|(ix, _)| ContentRow::Playlist(PlaylistSource::Library, ix)),
            ),
            Page::Artist(_) => {
                rows.extend(
                    self.browse
                        .artist_playlists
                        .iter()
                        .enumerate()
                        .filter(|(_, item)| match self.browse.artist_tab {
                            "Albums" => item.is_album,
                            "Playlists" => !item.is_album,
                            "All" | "Reposts" => true,
                            _ => false,
                        })
                        .map(|(ix, _)| ContentRow::Playlist(PlaylistSource::Artist, ix)),
                );
                if !matches!(self.browse.artist_tab, "Albums" | "Playlists") && !self.browse.loading
                {
                    rows.extend((0..self.browse.tracks.len()).map(ContentRow::Track));
                }
            }
            Page::Track => {
                rows.extend((0..self.session.viewed_comments.len()).map(ContentRow::Comment));
            }
        }
        rows
    }

    fn sync_content_rows(&mut self) {
        let revision = ContentRevision {
            page: self.browse.page.clone(),
            library_tab: self.browse.library_tab,
            search_tab: self.browse.search_tab,
            artist_tab: self.browse.artist_tab,
            request_generation: self.request_generation,
            view_generation: self.view_generation,
            view_loading: self.session.view_loading,
            loading: self.browse.loading,
            signed_in: self.session.user.is_some(),
            status: self.session.status.clone(),
            lengths: [
                self.browse.tracks.len(),
                self.session.playlists.len(),
                self.browse.artist_playlists.len(),
                self.browse.following.len(),
                self.browse.search_users.len(),
                self.browse.search_playlists.len(),
                self.session.viewed_comments.len(),
            ],
        };
        if self.content_revision.as_ref() == Some(&revision) {
            return;
        }
        if self
            .content_revision
            .as_ref()
            .is_some_and(|previous| !previous.same_view(&revision))
        {
            self.content_cursor = None;
        }
        let rows = self.build_content_rows();
        update_content_list(
            &self.content_scroll,
            self.content_revision.as_ref(),
            &revision,
            &self.content_rows,
            &rows,
        );
        self.content_rows = rows;
        self.content_revision = Some(revision);
    }

    fn sync_login_visibility(&self, cx: &App) {
        if let Some(login) = &self.login {
            login.set_visible(
                self.browse.page == Page::Home && self.session.user.is_none(),
                cx,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::keyboard::{advance_selection, shortcut_bindings};
    use super::{ContentRevision, ContentRow, Generation, Page, update_content_list};
    use gpui_kit::{ListAlignment, ListOffset, ListState, px};

    #[test]
    fn shortcut_bindings_parse_cleanly() {
        assert!(!shortcut_bindings().is_empty());
    }

    #[test]
    fn keyboard_selection_handles_empty_lists_and_list_changes() {
        assert_eq!(advance_selection(None, 0, true), None);
        assert_eq!(advance_selection(None, 3, true), Some(0));
        assert_eq!(advance_selection(None, 3, false), Some(2));
        assert_eq!(advance_selection(Some(0), 3, false), Some(0));
        assert_eq!(advance_selection(Some(2), 3, true), Some(2));
        assert_eq!(advance_selection(Some(9), 3, true), Some(2));
        assert_eq!(advance_selection(Some(9), 3, false), Some(2));
    }

    #[test]
    fn appending_favorites_preserves_scroll_and_new_search_resets_it() {
        let revision = ContentRevision {
            page: Page::Library,
            library_tab: "Favorites",
            search_tab: "Tracks",
            artist_tab: "All",
            request_generation: Generation(4),
            view_generation: Generation(0),
            view_loading: false,
            loading: true,
            signed_in: true,
            status: None,
            lengths: [150, 0, 0, 0, 0, 0, 0],
        };
        let original: Vec<_> = (0..150).map(ContentRow::Track).collect();
        let more: Vec<_> = (0..300).map(ContentRow::Track).collect();
        let state =
            ListState::new(151, ListAlignment::Top, px(300.)).with_uniform_item_height(px(80.));
        state.scroll_to(ListOffset {
            item_ix: 50,
            offset_in_item: px(12.),
        });

        let mut appended = revision.clone();
        appended.lengths[0] = 300;
        appended.loading = false;
        update_content_list(&state, Some(&revision), &appended, &original, &more);
        assert_eq!(state.item_count(), 301);
        assert_eq!(state.logical_scroll_top().item_ix, 50);
        assert_eq!(state.logical_scroll_top().offset_in_item, px(12.));

        let mut new_request = appended.clone();
        new_request.request_generation.bump();
        update_content_list(&state, Some(&appended), &new_request, &more, &original);
        assert_eq!(state.item_count(), 151);
        assert_eq!(state.logical_scroll_top().item_ix, 0);
    }
}
