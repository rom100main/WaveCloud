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

use std::sync::Arc;

use crate::audio::{PlayOrder, Player};
use crate::auth::{FileTokenStore, InMemoryTokenStore, LoginView, TokenStore};
use crate::comment_timeline::CommentTimeline;
use crate::soundcloud::{
    Comment, FakeTransport, OAuthToken, Playlist, PlaylistId, PlaylistKind, SoundCloudClient,
    Track, TransportError, TransportErrorKind, User,
};
use gpui_kit::component::{
    input::{InputEvent, InputState},
    slider::{SliderEvent, SliderState},
};
use gpui_kit::{
    App, AppContext, Context, Entity, FocusHandle, ListAlignment, ListOffset, ListState,
    Subscription, Task, UniformListScrollHandle, Window, px,
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Generation(pub(super) u64);

impl Generation {
    pub(super) const fn bump(&mut self) -> Self {
        self.0 = self.0.wrapping_add(1);
        *self
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum LibraryTab {
    #[default]
    Favorites,
    Playlists,
    Albums,
    Stations,
    Following,
    History,
}

impl LibraryTab {
    pub(super) const ALL: &[Self] = &[
        Self::Favorites,
        Self::Playlists,
        Self::Albums,
        Self::Stations,
        Self::Following,
        Self::History,
    ];

    pub(super) const fn id(self) -> &'static str {
        match self {
            Self::Favorites => "favorites",
            Self::Playlists => "playlists",
            Self::Albums => "albums",
            Self::Stations => "stations",
            Self::Following => "following",
            Self::History => "history",
        }
    }

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Favorites => "Favorites",
            Self::Playlists => "Playlists",
            Self::Albums => "Albums",
            Self::Stations => "Stations",
            Self::Following => "Following",
            Self::History => "History",
        }
    }

    pub(super) fn step(self, forward: bool) -> Option<Self> {
        step_slice(Self::ALL, self, forward)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum SearchTab {
    #[default]
    Tracks,
    Artists,
    Playlists,
}

impl SearchTab {
    pub(super) const ALL: &[Self] = &[Self::Tracks, Self::Artists, Self::Playlists];

    pub(super) const fn id(self) -> &'static str {
        match self {
            Self::Tracks => "tracks",
            Self::Artists => "artists",
            Self::Playlists => "playlists",
        }
    }

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Tracks => "Tracks",
            Self::Artists => "Artists",
            Self::Playlists => "Playlists",
        }
    }

    pub(super) fn step(self, forward: bool) -> Option<Self> {
        step_slice(Self::ALL, self, forward)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ArtistTab {
    #[default]
    All,
    PopularTracks,
    Tracks,
    Albums,
    Playlists,
    Reposts,
}

impl ArtistTab {
    pub(super) const ALL: &[Self] = &[
        Self::All,
        Self::PopularTracks,
        Self::Tracks,
        Self::Albums,
        Self::Playlists,
        Self::Reposts,
    ];

    pub(super) const fn id(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::PopularTracks => "popular-tracks",
            Self::Tracks => "tracks",
            Self::Albums => "albums",
            Self::Playlists => "playlists",
            Self::Reposts => "reposts",
        }
    }

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::PopularTracks => "Popular tracks",
            Self::Tracks => "Tracks",
            Self::Albums => "Albums",
            Self::Playlists => "Playlists",
            Self::Reposts => "Reposts",
        }
    }

    pub(super) fn step(self, forward: bool) -> Option<Self> {
        step_slice(Self::ALL, self, forward)
    }
}

fn step_slice<T: Copy + PartialEq>(items: &[T], current: T, forward: bool) -> Option<T> {
    let index = items.iter().position(|&item| item == current).unwrap_or(0);
    let next = if forward {
        index.saturating_add(1).min(items.len().saturating_sub(1))
    } else {
        index.saturating_sub(1)
    };
    (next != index).then(|| items.get(next).copied()).flatten()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ArtistSource {
    Following,
    Search,
}

impl ArtistSource {
    pub(super) const fn namespace(self) -> &'static str {
        match self {
            Self::Following => "following",
            Self::Search => "search-artist",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CommentSurface {
    Detail,
    Popup,
}

impl CommentSurface {
    pub(super) const fn prefix(self) -> &'static str {
        match self {
            Self::Detail => "detail",
            Self::Popup => "popup",
        }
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

#[derive(Clone)]
enum Page {
    Home,
    Feed,
    Search,
    Library,
    Playlist(PlaylistId),
    Artist(User),
    Track(Box<Track>),
}

impl Page {
    fn same_route(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Home, Self::Home)
            | (Self::Feed, Self::Feed)
            | (Self::Search, Self::Search)
            | (Self::Library, Self::Library) => true,
            (Self::Playlist(a), Self::Playlist(b)) => a == b,
            (Self::Artist(a), Self::Artist(b)) => a.id == b.id,
            (Self::Track(a), Self::Track(b)) => a.id == b.id,
            _ => false,
        }
    }

    fn viewed_track(&self) -> Option<&Track> {
        match self {
            Self::Track(track) => Some(track),
            _ => None,
        }
    }
}

impl PartialEq for Page {
    fn eq(&self, other: &Self) -> bool {
        self.same_route(other)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ContentRow {
    Track(usize),
    Playlist(PlaylistSource, usize),
    Artist(ArtistSource, usize),
    Comment(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PlaylistSource {
    Library,
    Search,
    Artist,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct ContentCounts {
    tracks: usize,
    playlists: usize,
    artist_playlists: usize,
    following: usize,
    search_users: usize,
    search_playlists: usize,
    viewed_comments: usize,
}

#[derive(Clone, PartialEq)]
struct ContentRevision {
    page: Page,
    library_tab: LibraryTab,
    search_tab: SearchTab,
    artist_tab: ArtistTab,
    request_generation: Generation,
    view_generation: Generation,
    view_loading: bool,
    loading: bool,
    signed_in: bool,
    status: Option<String>,
    counts: ContentCounts,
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
    viewed_favorites_generation: Option<Generation>,
    library_tab: LibraryTab,
    search_tab: SearchTab,
    artist_tab: ArtistTab,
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
            viewed_favorites_generation: None,
            library_tab: LibraryTab::default(),
            search_tab: SearchTab::default(),
            artist_tab: ArtistTab::default(),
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
    token: Option<OAuthToken>,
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
    queue_collection: Option<PlaylistId>,
    pending_collection: Option<PlaylistId>,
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
    client: SoundCloudClient,
    token_store: Arc<dyn TokenStore>,
    browse_task: Option<Task<()>>,
    details_task: Option<Task<()>>,
    collection_task: Option<Task<()>>,
    play_task: Option<Task<()>>,
    play_details_task: Option<Task<()>>,
    play_history_task: Option<Task<()>>,
    auth_task: Option<Task<()>>,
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

    fn artist_at(&self, source: ArtistSource, index: usize) -> Option<&User> {
        match source {
            ArtistSource::Following => self.browse.following.get(index),
            ArtistSource::Search => self.browse.search_users.get(index),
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
            self.browse_task = None;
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
        let client = SoundCloudClient::default_live().unwrap_or_else(|error| {
            let message = error.to_string();
            let fallback = FakeTransport::with_handler(move |_| {
                Err(TransportError::new(
                    TransportErrorKind::Other,
                    message.clone(),
                ))
            });
            SoundCloudClient::new(Arc::new(fallback))
        });
        let token_store: Arc<dyn TokenStore> = if let Some(store) = FileTokenStore::default_store()
        {
            Arc::new(store)
        } else {
            Arc::new(InMemoryTokenStore::new())
        };
        Self::new_with_services(client, token_store, window, cx)
    }

    pub fn new_with_services(
        client: SoundCloudClient,
        token_store: Arc<dyn TokenStore>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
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
            client,
            token_store,
            browse_task: None,
            details_task: None,
            collection_task: None,
            play_task: None,
            play_details_task: None,
            play_history_task: None,
            auth_task: None,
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
            Page::Search => match self.browse.search_tab {
                SearchTab::Tracks if !self.browse.loading => {
                    rows.extend((0..self.browse.tracks.len()).map(ContentRow::Track));
                }
                SearchTab::Tracks => {}
                SearchTab::Artists => rows.extend(
                    (0..self.browse.search_users.len())
                        .map(|ix| ContentRow::Artist(ArtistSource::Search, ix)),
                ),
                SearchTab::Playlists => rows.extend(
                    (0..self.browse.search_playlists.len())
                        .map(|ix| ContentRow::Playlist(PlaylistSource::Search, ix)),
                ),
            },
            Page::Library => match self.browse.library_tab {
                LibraryTab::Favorites => {
                    rows.extend((0..self.browse.tracks.len()).map(ContentRow::Track));
                }
                LibraryTab::History if !self.browse.loading => {
                    rows.extend((0..self.browse.tracks.len()).map(ContentRow::Track));
                }
                LibraryTab::History => {}
                LibraryTab::Following => rows.extend(
                    (0..self.browse.following.len())
                        .map(|ix| ContentRow::Artist(ArtistSource::Following, ix)),
                ),
                LibraryTab::Playlists | LibraryTab::Albums | LibraryTab::Stations => {
                    let target_kind = match self.browse.library_tab {
                        LibraryTab::Albums => PlaylistKind::Album,
                        LibraryTab::Stations => PlaylistKind::SystemPlaylist,
                        _ => PlaylistKind::Playlist,
                    };
                    rows.extend(
                        self.session
                            .playlists
                            .iter()
                            .enumerate()
                            .filter(|(_, item)| item.kind == target_kind)
                            .map(|(ix, _)| ContentRow::Playlist(PlaylistSource::Library, ix)),
                    );
                }
            },
            Page::Artist(_) => {
                rows.extend(
                    self.browse
                        .artist_playlists
                        .iter()
                        .enumerate()
                        .filter(|(_, item)| match self.browse.artist_tab {
                            ArtistTab::Albums => item.is_album(),
                            ArtistTab::Playlists => !item.is_album(),
                            ArtistTab::All | ArtistTab::Reposts => true,
                            ArtistTab::PopularTracks | ArtistTab::Tracks => false,
                        })
                        .map(|(ix, _)| ContentRow::Playlist(PlaylistSource::Artist, ix)),
                );
                if !matches!(
                    self.browse.artist_tab,
                    ArtistTab::Albums | ArtistTab::Playlists
                ) && !self.browse.loading
                {
                    rows.extend((0..self.browse.tracks.len()).map(ContentRow::Track));
                }
            }
            Page::Track(_) => {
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
            counts: ContentCounts {
                tracks: self.browse.tracks.len(),
                playlists: self.session.playlists.len(),
                artist_playlists: self.browse.artist_playlists.len(),
                following: self.browse.following.len(),
                search_users: self.browse.search_users.len(),
                search_playlists: self.browse.search_playlists.len(),
                viewed_comments: self.session.viewed_comments.len(),
            },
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

    fn sync_login_visibility(&mut self, cx: &App) {
        let visible = self.browse.page == Page::Home && self.session.user.is_none();
        if let Some(login) = &mut self.login {
            login.set_visible(visible, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::keyboard::{advance_selection, shortcut_bindings};
    use super::{
        ArtistTab, ContentCounts, ContentRevision, ContentRow, Generation, LibraryTab, Page,
        SearchTab, update_content_list,
    };
    use gpui_kit::{ListAlignment, ListOffset, ListState, px};

    #[test]
    fn shortcut_bindings_parse_cleanly() {
        assert!(!shortcut_bindings().is_empty());
    }

    #[test]
    fn tab_enums_step_within_bounds() {
        assert_eq!(LibraryTab::Favorites.step(false), None);
        assert_eq!(
            LibraryTab::Favorites.step(true),
            Some(LibraryTab::Playlists)
        );
        assert_eq!(LibraryTab::History.step(true), None);
        assert_eq!(SearchTab::Tracks.step(true), Some(SearchTab::Artists));
        assert_eq!(ArtistTab::Reposts.step(true), None);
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
            library_tab: LibraryTab::Favorites,
            search_tab: SearchTab::Tracks,
            artist_tab: ArtistTab::All,
            request_generation: Generation(4),
            view_generation: Generation(0),
            view_loading: false,
            loading: true,
            signed_in: true,
            status: None,
            counts: ContentCounts {
                tracks: 150,
                ..ContentCounts::default()
            },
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
        appended.counts.tracks = 300;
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
