mod catalog;
mod collections;
mod components;
mod content;
mod keyboard;
mod navigation;
mod playback;
mod player_controls;
#[cfg(target_os = "macos")]
mod session;
mod shell;

pub use keyboard::init_shortcuts;

use crate::api::{Comment, Playlist, Track, User};
use crate::comment_timeline::CommentTimeline;
#[cfg(target_os = "macos")]
use crate::login::LoginView;
use crate::play_order::PlayOrder;
#[cfg(target_os = "macos")]
use crate::player::Player;
use gpui_kit::component::{
    input::{InputEvent, InputState},
    slider::{SliderEvent, SliderState},
};
use gpui_kit::{
    AppContext, Context, Entity, FocusHandle, ListAlignment, ListOffset, ListState, Subscription,
    UniformListScrollHandle, Window, px,
};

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

    const fn is_stream_ready(self) -> bool {
        matches!(self, Self::Playing | Self::Paused)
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
impl PartialEq for User {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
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
    request_generation: u64,
    view_generation: u64,
    view_loading: bool,
    loading: bool,
    signed_in: bool,
    status: Option<String>,
    lengths: [usize; 7],
}

fn update_content_list(
    state: &ListState,
    previous: Option<&ContentRevision>,
    revision: &ContentRevision,
    old_rows: &[ContentRow],
    rows: &[ContentRow],
) {
    let append = previous.is_some_and(|previous| {
        previous.page == revision.page
            && previous.library_tab == revision.library_tab
            && previous.search_tab == revision.search_tab
            && previous.artist_tab == revision.artist_tab
            && previous.request_generation == revision.request_generation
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
struct NavigationSnapshot {
    page: Page,
    viewed_track: Option<Track>,
    viewed_favorites_generation: Option<u64>,
    library_tab: &'static str,
    search_tab: &'static str,
    artist_tab: &'static str,
    query: String,
    title: String,
    tracks: Vec<Track>,
    artist_playlists: Vec<Playlist>,
    following: Vec<User>,
    search_users: Vec<User>,
    search_playlists: Vec<Playlist>,
    loading: bool,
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
    page: Page,
    back_stack: Vec<NavigationSnapshot>,
    forward_stack: Vec<NavigationSnapshot>,
    submitted_query: String,
    content_scroll: ListState,
    content_rows: Vec<ContentRow>,
    content_revision: Option<ContentRevision>,
    _content_subscription: Subscription,
    library_tab: &'static str,
    search_tab: &'static str,
    search_users: Vec<User>,
    search_playlists: Vec<Playlist>,
    artist_tab: &'static str,
    #[cfg(target_os = "macos")]
    login: Option<LoginView>,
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
    token: String,
    user: Option<User>,
    playlists: Vec<Playlist>,
    artist_playlists: Vec<Playlist>,
    following: Vec<User>,
    tracks: Vec<Track>,
    selected: Option<Track>,
    viewed_track: Option<Track>,
    viewed_favorites_generation: Option<u64>,
    viewed_waveform: Vec<u32>,
    viewed_comments: Vec<Comment>,
    view_generation: u64,
    view_loading: bool,
    queue: Vec<Track>,
    queue_collection: Option<String>,
    pending_collection: Option<String>,
    collection_generation: u64,
    queue_favorites_generation: Option<u64>,
    session_history: Vec<Track>,
    queue_index: usize,
    play_order: PlayOrder,
    waveform: Vec<u32>,
    playback: PlaybackState,
    position: f64,
    pending_seek: Option<u64>,
    play_generation: u64,
    #[cfg(target_os = "macos")]
    player: Player,
    comments: Vec<Comment>,
    title: String,
    status: Option<String>,
    loading: bool,
    request_generation: u64,
}

impl SoundCumulus {
    pub(super) const fn bump_request_generation(&mut self) -> u64 {
        self.request_generation = self.request_generation.wrapping_add(1);
        self.request_generation
    }

    pub(super) const fn bump_collection_generation(&mut self) -> u64 {
        self.collection_generation = self.collection_generation.wrapping_add(1);
        self.collection_generation
    }

    pub(super) const fn bump_play_generation(&mut self) -> u64 {
        self.play_generation = self.play_generation.wrapping_add(1);
        self.play_generation
    }

    pub(super) const fn bump_view_generation(&mut self) -> u64 {
        self.view_generation = self.view_generation.wrapping_add(1);
        self.view_generation
    }

    fn handle_search_focus(&mut self, cx: &mut Context<Self>) {
        self.hide_keyboard_selection();
        self.keyboard_region = KeyboardRegion::Content;
        if self.page != Page::Search {
            self.remember(cx);
            self.page = Page::Search;
            self.status = None;
            self.bump_request_generation();
            self.loading = false;
            self.content_scroll.scroll_to(ListOffset::default());
            let query = self.search_input.read(cx).value().trim().to_string();
            if query.is_empty() {
                self.tracks.clear();
                self.search_users.clear();
                self.search_playlists.clear();
                self.title.clear();
            } else {
                self.submitted_query = query;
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
                    if let Some(track) = this.viewed_track.clone()
                        && !this.track_is_selected(&track)
                    {
                        this.play_from_list(track, cx);
                    }
                    this.seek_fraction(value.end(), cx);
                    this.seek_slider
                        .update(cx, |slider, cx| slider.set_value(value.end(), window, cx));
                }
            });
        let volume_subscription = cx.subscribe_in(volume_slider, window, |this, _, event, _, _| {
            if let SliderEvent::Change(value) = event {
                #[cfg(target_os = "macos")]
                this.player.set_volume(value.end());
            }
        });
        let seek_subscription =
            cx.subscribe_in(seek_slider, window, |this, _, event, window, cx| {
                if let SliderEvent::Change(value) = event {
                    this.seek_fraction(value.end(), cx);
                    if this
                        .viewed_track
                        .as_ref()
                        .is_some_and(|track| this.track_is_selected(track))
                    {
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
        let content_subscription = cx.observe_self(|this, _| this.sync_content_rows());
        Self {
            keyboard_focus,
            keyboard_region: KeyboardRegion::Content,
            keyboard_selection_visible: false,
            content_cursor: None,
            sidebar_cursor: None,
            queue_cursor: None,
            sidebar_scroll: UniformListScrollHandle::new(),
            queue_scroll: UniformListScrollHandle::new(),
            seek_slider,
            detail_seek_slider,
            _detail_seek_subscription: detail_seek_subscription,
            player_seek_focus: cx.focus_handle(),
            detail_seek_focus: cx.focus_handle(),
            comment_timeline: CommentTimeline::default(),
            timeline_epoch: std::time::Instant::now(),
            _seek_subscription: seek_subscription,
            volume_slider,
            _volume_subscription: volume_subscription,
            page: Page::Home,
            back_stack: Vec::new(),
            forward_stack: Vec::new(),
            submitted_query: String::new(),
            content_scroll: ListState::new(1, ListAlignment::Top, px(300.)),
            content_rows: Vec::new(),
            content_revision: None,
            _content_subscription: content_subscription,
            library_tab: "Favorites",
            search_tab: "Tracks",
            search_users: Vec::new(),
            search_playlists: Vec::new(),
            artist_tab: "All",
            #[cfg(target_os = "macos")]
            login: None,
            search_input,
            _search_subscription: search_subscription,
            token: String::new(),
            user: None,
            playlists: Vec::new(),
            artist_playlists: Vec::new(),
            following: Vec::new(),
            tracks: Vec::new(),
            selected: None,
            viewed_track: None,
            viewed_favorites_generation: None,
            viewed_waveform: Vec::new(),
            viewed_comments: Vec::new(),
            view_generation: 0,
            view_loading: false,
            queue: Vec::new(),
            queue_collection: None,
            pending_collection: None,
            collection_generation: 0,
            queue_favorites_generation: None,
            session_history: Vec::new(),
            queue_index: 0,
            play_order: PlayOrder::default(),
            waveform: Vec::new(),
            playback: PlaybackState::Idle,
            position: 0.,
            pending_seek: None,
            play_generation: 0,
            #[cfg(target_os = "macos")]
            player: Player::new(),
            comments: Vec::new(),
            title: String::new(),
            status: None,
            loading: false,
            request_generation: 0,
        }
    }

    fn build_content_rows(&self) -> Vec<ContentRow> {
        let mut rows = Vec::new();
        match &self.page {
            Page::Home if self.user.is_some() => {
                if !self.loading {
                    rows.extend((0..self.tracks.len()).map(ContentRow::Track));
                }
            }
            Page::Feed | Page::Playlist(_) => {
                if !self.loading {
                    rows.extend((0..self.tracks.len()).map(ContentRow::Track));
                }
            }
            Page::Search if self.search_tab == "Tracks" => {
                if !self.loading {
                    rows.extend((0..self.tracks.len()).map(ContentRow::Track));
                }
            }
            Page::Search if self.search_tab == "Artists" => {
                rows.extend((0..self.search_users.len()).map(|ix| ContentRow::Artist(false, ix)));
            }
            Page::Search => rows.extend(
                (0..self.search_playlists.len())
                    .map(|ix| ContentRow::Playlist(PlaylistSource::Search, ix)),
            ),
            Page::Library if matches!(self.library_tab, "Favorites" | "History") => {
                if !self.loading || self.library_tab == "Favorites" {
                    rows.extend((0..self.tracks.len()).map(ContentRow::Track));
                }
            }
            Page::Library if self.library_tab == "Following" => {
                rows.extend((0..self.following.len()).map(|ix| ContentRow::Artist(true, ix)));
            }
            Page::Library => rows.extend(
                self.playlists
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| match self.library_tab {
                        "Albums" => item.is_album,
                        "Stations" => item.kind == "system-playlist",
                        _ => !item.is_album && item.kind != "system-playlist",
                    })
                    .map(|(ix, _)| ContentRow::Playlist(PlaylistSource::Library, ix)),
            ),
            Page::Artist(_) => {
                rows.extend(
                    self.artist_playlists
                        .iter()
                        .enumerate()
                        .filter(|(_, item)| match self.artist_tab {
                            "Albums" => item.is_album,
                            "Playlists" => !item.is_album,
                            "All" | "Reposts" => true,
                            _ => false,
                        })
                        .map(|(ix, _)| ContentRow::Playlist(PlaylistSource::Artist, ix)),
                );
                if !matches!(self.artist_tab, "Albums" | "Playlists") && !self.loading {
                    rows.extend((0..self.tracks.len()).map(ContentRow::Track));
                }
            }
            Page::Track => rows.extend((0..self.viewed_comments.len()).map(ContentRow::Comment)),
            Page::Home => {}
        }
        rows
    }

    fn sync_content_rows(&mut self) {
        let revision = ContentRevision {
            page: self.page.clone(),
            library_tab: self.library_tab,
            search_tab: self.search_tab,
            artist_tab: self.artist_tab,
            request_generation: self.request_generation,
            view_generation: self.view_generation,
            view_loading: self.view_loading,
            loading: self.loading,
            signed_in: self.user.is_some(),
            status: self.status.clone(),
            lengths: [
                self.tracks.len(),
                self.playlists.len(),
                self.artist_playlists.len(),
                self.following.len(),
                self.search_users.len(),
                self.search_playlists.len(),
                self.viewed_comments.len(),
            ],
        };
        if self.content_revision.as_ref() == Some(&revision) {
            return;
        }
        if self.content_revision.as_ref().is_some_and(|previous| {
            previous.page != revision.page
                || previous.library_tab != revision.library_tab
                || previous.search_tab != revision.search_tab
                || previous.artist_tab != revision.artist_tab
                || previous.request_generation != revision.request_generation
        }) {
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
}

#[cfg(test)]
mod tests {
    use super::keyboard::advance_selection;
    use super::{ContentRevision, ContentRow, Page, update_content_list};
    use gpui_kit::{ListAlignment, ListOffset, ListState, px};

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
            request_generation: 4,
            view_generation: 0,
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
        new_request.request_generation = new_request.request_generation.wrapping_add(1);
        update_content_list(&state, Some(&appended), &new_request, &more, &original);
        assert_eq!(state.item_count(), 151);
        assert_eq!(state.logical_scroll_top().item_ix, 0);
    }
}
