//! Desktop UI workspace composed of isolated GPUI entities and pure modules.
//!
//! Entities: [`WorkspaceView`], [`PlaybackController`], [`PlayerBarView`], and
//! [`DetailWaveformView`]. Pure modules: [`NavigationHistory`],
//! [`KeyboardNavigation`], and `CatalogProjection`.
mod buttons;
mod catalog;
mod content;
mod keyboard;
mod navigation;
pub mod playback;
mod player_bar;
mod rows;
mod shell;
pub mod waveform;

pub use keyboard::{KeyboardNavigation, KeyboardRegion, RegionCounts, init_shortcuts};
pub use navigation::NavigationHistory;
pub use playback::{PlaybackController, PlaybackEvent, PlaybackState};
pub use player_bar::{PlayerBarEvent, PlayerBarView};
pub use waveform::{CachedWaveform, CommentTimeline, DetailWaveformEvent, DetailWaveformView};

use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, ListAlignment, ListOffset, ListState,
    Pixels, Subscription, Task, UniformListScrollHandle, Window, px,
};

use self::catalog::{
    CatalogProjection, ListUpdate, PlaylistSource, ProjectionInputs, dedup_by_key,
};
use self::navigation::NavigationSnapshot;
use crate::audio::Player;
use crate::auth::{
    FileTokenStore, InMemoryTokenStore, LoginView, LoginWebEvent, TokenStore,
    is_soundcloud_page_url,
};
use crate::soundcloud::{
    ApiError, Comment, FakeTransport, OAuthToken, Playlist, PlaylistId, SoundCloudClient, Track,
    TransportError, TransportErrorKind, User,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Generation(pub u64);

impl Generation {
    #[must_use]
    pub const fn bump(&mut self) -> Self {
        self.0 = self.0.wrapping_add(1);
        *self
    }

    pub const fn advance(&mut self) {
        self.0 = self.0.wrapping_add(1);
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

#[derive(Clone, Debug)]
pub(super) enum Page {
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

    pub(super) fn viewed_track(&self) -> Option<&Track> {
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

/// Lightweight O(1)-clonable browse snapshot stored inside [`NavigationHistory`].
#[derive(Clone)]
pub(super) struct BrowseSnapshot {
    pub(super) page: Page,
    pub(super) viewed_favorites_generation: Option<Generation>,
    pub(super) library_tab: LibraryTab,
    pub(super) search_tab: SearchTab,
    pub(super) artist_tab: ArtistTab,
    pub(super) title: String,
    pub(super) tracks: Arc<[Track]>,
    pub(super) artist_playlists: Arc<[Playlist]>,
    pub(super) following: Arc<[User]>,
    pub(super) search_users: Arc<[User]>,
    pub(super) search_playlists: Arc<[Playlist]>,
    pub(super) loading: bool,
}

struct BrowseState {
    page: Page,
    viewed_favorites_generation: Option<Generation>,
    library_tab: LibraryTab,
    search_tab: SearchTab,
    artist_tab: ArtistTab,
    title: String,
    submitted_query: String,
    tracks: Arc<[Track]>,
    artist_playlists: Arc<[Playlist]>,
    following: Arc<[User]>,
    search_users: Arc<[User]>,
    search_playlists: Arc<[Playlist]>,
    viewed_comments: Arc<[Comment]>,
    loading: bool,
    view_loading: bool,
    status: Option<String>,
    request_generation: Generation,
    view_generation: Generation,
    browse_task: Option<Task<()>>,
    details_task: Option<Task<()>>,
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
            submitted_query: String::new(),
            tracks: Arc::from([]),
            artist_playlists: Arc::from([]),
            following: Arc::from([]),
            search_users: Arc::from([]),
            search_playlists: Arc::from([]),
            viewed_comments: Arc::from([]),
            loading: false,
            view_loading: false,
            status: None,
            request_generation: Generation::default(),
            view_generation: Generation::default(),
            browse_task: None,
            details_task: None,
        }
    }
}

impl BrowseState {
    fn snapshot(&self) -> BrowseSnapshot {
        BrowseSnapshot {
            page: self.page.clone(),
            viewed_favorites_generation: self.viewed_favorites_generation,
            library_tab: self.library_tab,
            search_tab: self.search_tab,
            artist_tab: self.artist_tab,
            title: self.title.clone(),
            tracks: Arc::clone(&self.tracks),
            artist_playlists: Arc::clone(&self.artist_playlists),
            following: Arc::clone(&self.following),
            search_users: Arc::clone(&self.search_users),
            search_playlists: Arc::clone(&self.search_playlists),
            loading: self.loading,
        }
    }

    fn restore_snapshot(&mut self, snapshot: BrowseSnapshot) {
        self.page = snapshot.page;
        self.viewed_favorites_generation = snapshot.viewed_favorites_generation;
        self.library_tab = snapshot.library_tab;
        self.search_tab = snapshot.search_tab;
        self.artist_tab = snapshot.artist_tab;
        self.title = snapshot.title;
        self.tracks = snapshot.tracks;
        self.artist_playlists = snapshot.artist_playlists;
        self.following = snapshot.following;
        self.search_users = snapshot.search_users;
        self.search_playlists = snapshot.search_playlists;
        self.loading = false;
    }
}

#[derive(Default)]
struct AuthState {
    token: Option<OAuthToken>,
    user: Option<User>,
    playlists: Arc<[Playlist]>,
    login: Option<LoginView>,
    login_task: Option<Task<()>>,
    auth_task: Option<Task<()>>,
    generation: Generation,
}

/// Root window view coordinating navigation, search, catalog browsing,
/// authentication, and isolated child playback entities.
pub struct WorkspaceView {
    client: SoundCloudClient,
    token_store: Arc<dyn TokenStore>,
    auth: AuthState,
    browse: BrowseState,
    history: NavigationHistory<NavigationSnapshot>,
    keyboard: KeyboardNavigation,
    projection: CatalogProjection,
    playback: Entity<PlaybackController>,
    player_bar: Entity<PlayerBarView>,
    detail_waveform: Entity<DetailWaveformView>,
    keyboard_focus: FocusHandle,
    sidebar_scroll: UniformListScrollHandle,
    queue_scroll: UniformListScrollHandle,
    content_scroll: ListState,
    search_input: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

/// Convenience alias preserving the application view name.
pub type SoundCumulus = WorkspaceView;

impl WorkspaceView {
    #[must_use]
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
        Self::new_with_services(client, token_store, Player::new(), window, cx)
    }

    #[must_use]
    pub fn new_with_services(
        client: SoundCloudClient,
        token_store: Arc<dyn TokenStore>,
        player: Player,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let keyboard_focus = cx.focus_handle();
        keyboard_focus.focus(window, cx);
        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search for artists, tracks and more")
        });
        let playback = cx.new(|_| PlaybackController::with_player(client.clone(), player));
        let player_bar = cx.new(|cx| PlayerBarView::new(playback.clone(), window, cx));
        let detail_waveform = cx.new(|cx| DetailWaveformView::new(playback.clone(), window, cx));

        let search_sub =
            cx.subscribe_in(
                &search_input,
                window,
                |this, _, event, window, cx| match event {
                    InputEvent::PressEnter { .. } => {
                        this.search(cx);
                        this.keyboard.set_region(KeyboardRegion::Content);
                        this.keyboard_focus.focus(window, cx);
                    }
                    InputEvent::Focus => this.handle_search_focus(cx),
                    _ => {}
                },
            );

        let focus_lost_sub = cx.on_focus_lost(window, |this, window, cx| {
            let target = window
                .focus_lost_restore_target(cx)
                .unwrap_or_else(|| this.keyboard_focus.clone());
            target.focus(window, cx);
        });

        // Subscribe ONLY to discrete playback events — 10 Hz PositionTick is
        // handled exclusively by PlayerBarView and DetailWaveformView!
        let playback_sub = cx.subscribe(&playback, |this, playback, event, cx| match event {
            PlaybackEvent::TrackChanged => {
                if let Some(selected) = playback.read(cx).selected().cloned()
                    && matches!(this.browse.page, Page::Track(_))
                    && this
                        .browse
                        .page
                        .viewed_track()
                        .is_some_and(|viewed| viewed.id != selected.id)
                {
                    // Keep Track detail in sync when advancing while viewing current track.
                }
                cx.notify();
            }
            PlaybackEvent::StateChanged | PlaybackEvent::QueueChanged => {
                cx.notify();
            }
            PlaybackEvent::Error(error) => {
                this.browse.status = Some(error.to_string());
                cx.notify();
            }
            PlaybackEvent::PositionTick => {}
        });

        let player_bar_sub = cx.subscribe(&player_bar, |this, _, event, cx| match event {
            PlayerBarEvent::OpenDetails => this.expand_player_details(cx),
            PlayerBarEvent::OpenArtist(user) => this.open_artist(user.clone(), cx),
        });

        let detail_sub = cx.subscribe(&detail_waveform, |this, _, event, cx| match event {
            DetailWaveformEvent::EnsureTrackPlaying(track) => {
                this.play_track_from_browse(track.clone(), cx);
            }
        });

        Self {
            client,
            token_store,
            auth: AuthState::default(),
            browse: BrowseState::default(),
            history: NavigationHistory::default(),
            keyboard: KeyboardNavigation::default(),
            projection: CatalogProjection::default(),
            playback,
            player_bar,
            detail_waveform,
            keyboard_focus,
            sidebar_scroll: UniformListScrollHandle::new(),
            queue_scroll: UniformListScrollHandle::new(),
            content_scroll: ListState::new(1, ListAlignment::Top, px(300.)),
            search_input,
            _subscriptions: vec![
                search_sub,
                focus_lost_sub,
                playback_sub,
                player_bar_sub,
                detail_sub,
            ],
        }
    }

    #[must_use]
    pub const fn playback(&self) -> &Entity<PlaybackController> {
        &self.playback
    }

    fn playlist_at(&self, source: PlaylistSource, index: usize) -> Option<&Playlist> {
        match source {
            PlaylistSource::Library => self.auth.playlists.get(index),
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
        self.keyboard.set_region(KeyboardRegion::Content);
        if self.browse.page != Page::Search {
            self.remember(cx);
            self.browse.page = Page::Search;
            self.browse.status = None;
            self.browse.request_generation.advance();
            self.browse.browse_task = None;
            self.browse.loading = false;
            self.content_scroll.scroll_to(ListOffset::default());
            let query = self.search_input.read(cx).value().trim().to_string();
            if query.is_empty() {
                self.browse.tracks = Arc::from([]);
                self.browse.search_users = Arc::from([]);
                self.browse.search_playlists = Arc::from([]);
                self.browse.title.clear();
            } else {
                self.browse.submitted_query = query;
                self.search(cx);
            }
            self.sync_login_visibility(cx);
        }
        cx.notify();
    }

    pub(super) fn play_track_from_browse(&self, track: Track, cx: &mut Context<Self>) {
        let favorites_generation = (self.browse.page == Page::Library
            && self.browse.library_tab == LibraryTab::Favorites
            && self.browse.loading)
            .then_some(self.browse.request_generation)
            .or_else(|| {
                (matches!(self.browse.page, Page::Track(_))
                    && self.browse.viewed_favorites_generation
                        == Some(self.browse.request_generation))
                .then_some(self.browse.request_generation)
            });
        let tracks = Arc::clone(&self.browse.tracks);
        self.playback.update(cx, |playback, cx| {
            playback.play_from_list(&tracks, favorites_generation, track, cx);
        });
    }

    pub(super) fn seek_viewed_track_to_ms(&self, timestamp_ms: u64, cx: &mut Context<Self>) {
        if let Some(track) = self.browse.page.viewed_track().cloned() {
            let is_selected = self.playback.read(cx).is_track_selected(&track.id);
            if !is_selected {
                self.play_track_from_browse(track, cx);
            }
        }
        self.playback
            .update(cx, |playback, cx| playback.seek_to_ms(timestamp_ms, cx));
    }

    fn expand_player_details(&mut self, cx: &mut Context<Self>) {
        let Some(track) = self.playback.read(cx).selected().cloned() else {
            return;
        };
        let already_viewing = self
            .browse
            .page
            .viewed_track()
            .is_some_and(|viewed| viewed.id == track.id);
        if !already_viewing {
            self.remember(cx);
            self.browse.viewed_favorites_generation =
                self.playback.read(cx).queue_favorites_generation();
            self.set_viewed_track(track, cx);
        }
        self.content_scroll.scroll_to(ListOffset::default());
        self.sync_login_visibility(cx);
        cx.notify();
    }

    pub(super) fn sync_projection(&mut self, rem_size: Pixels) {
        let inputs = ProjectionInputs {
            page: &self.browse.page,
            library_tab: self.browse.library_tab,
            search_tab: self.browse.search_tab,
            artist_tab: self.browse.artist_tab,
            request_generation: self.browse.request_generation,
            view_generation: self.browse.view_generation,
            view_loading: self.browse.view_loading,
            loading: self.browse.loading,
            signed_in: self.auth.user.is_some(),
            status: self.browse.status.as_deref(),
            tracks_len: self.browse.tracks.len(),
            library_playlists: &self.auth.playlists,
            artist_playlists: &self.browse.artist_playlists,
            following_len: self.browse.following.len(),
            search_users_len: self.browse.search_users.len(),
            search_playlists_len: self.browse.search_playlists.len(),
            viewed_comments_len: self.browse.viewed_comments.len(),
        };
        let (view_changed, update) = self.projection.sync(&inputs, rem_size);
        if view_changed {
            self.keyboard.clear_content_cursor();
        }
        match update {
            ListUpdate::Unchanged => {}
            ListUpdate::Splice {
                header_changed,
                old_count,
                added,
            } => {
                if header_changed {
                    self.content_scroll.splice(0..1, 1);
                }
                if added > 0 {
                    let insert_at = old_count.saturating_add(1);
                    self.content_scroll.splice(insert_at..insert_at, added);
                }
            }
            ListUpdate::Reset {
                total_items,
                row_height,
            } => {
                self.content_scroll
                    .reset_with_uniform_height(total_items, row_height);
            }
        }
    }

    pub(super) fn sync_login_visibility(&mut self, cx: &App) {
        let visible = self.browse.page == Page::Home && self.auth.user.is_none();
        if let Some(login) = &mut self.auth.login {
            login.set_visible(visible, cx);
        }
    }

    // --- Authentication ---

    /// Attempts to restore a previously saved session from [`TokenStore`]
    /// without instantiating an embedded `WebView`. Returns `true` if a saved
    /// token was found and connection started.
    pub fn restore_saved_session(&mut self, cx: &mut Context<Self>) -> bool {
        if let Ok(Some(token)) = self.token_store.load() {
            self.connect(token, cx);
            true
        } else {
            false
        }
    }

    fn handle_login_event(&mut self, event: LoginWebEvent, cx: &mut Context<Self>) -> bool {
        let Some(login) = &self.auth.login else {
            return false;
        };
        match event {
            LoginWebEvent::RedirectInPlace(url) => {
                login.load_url(&url, cx);
                false
            }
            LoginWebEvent::PageFinished(url) => {
                if !is_soundcloud_page_url(&url) || self.browse.loading {
                    return false;
                }
                if let Some(token) = login.oauth_token(cx) {
                    self.finish_login_with_token(token, cx);
                    return false;
                }
                !url.contains("/signin")
            }
        }
    }

    fn check_deferred_login_token(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(login) = &self.auth.login else {
            return true;
        };
        if !self.browse.loading
            && let Some(token) = login.oauth_token(cx)
        {
            self.finish_login_with_token(token, cx);
            return true;
        }
        false
    }

    pub fn start_login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (login, mut events) = match LoginView::new(window, cx) {
            Ok(pair) => pair,
            Err(error) => {
                self.browse.status = Some(error.to_string());
                cx.notify();
                return;
            }
        };
        self.auth.login = Some(login);
        self.browse.status = None;
        self.auth.login_task = Some(cx.spawn(async move |this, cx| {
            while let Some(event) = events.next().await {
                let schedule_recheck = this
                    .update(cx, |this, cx| this.handle_login_event(event, cx))
                    .unwrap_or(false);
                if schedule_recheck {
                    cx.background_executor()
                        .timer(Duration::from_millis(500))
                        .await;
                    let done = this
                        .update(cx, Self::check_deferred_login_token)
                        .unwrap_or(true);
                    if done {
                        break;
                    }
                }
            }
        }));
        self.sync_login_visibility(cx);
        cx.notify();
    }

    fn finish_login_with_token(&mut self, token: OAuthToken, cx: &mut Context<Self>) {
        self.auth.login = None;
        self.auth.login_task = None;
        self.connect(token, cx);
    }

    pub fn connect(&mut self, token: OAuthToken, cx: &mut Context<Self>) {
        let generation = self.auth.generation.bump();
        self.browse.loading = true;
        self.browse.status = None;
        cx.notify();
        let client = self.client.clone();
        self.auth.auth_task = Some(cx.spawn(async move |this, cx| {
            let result = async {
                let user = client.current_user(&token).await?;
                let playlists = client.playlists(&token).await?;
                Ok::<_, ApiError>((token, user, playlists))
            }
            .await;
            let _ = this.update(cx, |this, cx| {
                if this.auth.generation != generation {
                    return;
                }
                this.browse.loading = false;
                match result {
                    Ok((token, user, mut playlists)) => {
                        let _ = this.token_store.save(&token);
                        this.playback
                            .update(cx, |p, _| p.set_auth_token(Some(token.clone())));
                        this.auth.token = Some(token);
                        this.auth.user = Some(user);
                        dedup_by_key(&mut playlists, |p| p.id.clone());
                        this.auth.playlists = Arc::from(playlists);
                        this.browse.status = None;
                        this.sync_login_visibility(cx);
                        this.load_tracks(
                            "Your feed".into(),
                            |client, token| async move { client.feed(&token).await },
                            cx,
                        );
                    }
                    Err(error) => {
                        if error.requires_reauth() {
                            let _ = this.token_store.clear();
                        }
                        this.browse.status = Some(error.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    pub fn sign_out(&mut self, cx: &mut Context<Self>) {
        self.auth.login_task = None;
        self.auth.auth_task = None;
        self.auth.login = None;
        self.auth.token = None;
        self.auth.user = None;
        self.auth.playlists = Arc::from([]);
        self.auth.generation.advance();
        let _ = self.token_store.clear();

        self.browse = BrowseState::default();
        self.history.clear();
        self.keyboard = KeyboardNavigation::default();
        self.detail_waveform
            .update(cx, |detail, cx| detail.set_track(None, cx));
        self.playback
            .update(cx, PlaybackController::reset_for_sign_out);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{ArtistTab, LibraryTab, SearchTab};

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
}
