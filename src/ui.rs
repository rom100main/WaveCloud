use crate::api::{self, Comment, Playlist, Track, User};
use crate::comment_timeline::CommentTimeline;
#[cfg(target_os = "macos")]
use crate::login::LoginView;
use crate::play_order::{PlayOrder, RepeatMode};
#[cfg(target_os = "macos")]
use crate::player::Player;
use futures::StreamExt;
use gpui_kit::assets::IconName;
use gpui_kit::base::slider::{Slider as WaveSlider, SliderIndicator, SliderThumb, SliderTrack};
use gpui_kit::base::{Disableable, Selectable, StyledExt};
use gpui_kit::component::{
    ActiveTheme, TitleBar,
    button::{Button, ButtonVariants},
    input::{Input, InputEvent, InputState},
    slider::{Slider, SliderEvent, SliderState},
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

actions!(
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum KeyboardRegion {
    Content,
    Sidebar,
    Queue,
}

fn advance_selection(current: Option<usize>, len: usize, down: bool) -> Option<usize> {
    if len == 0 {
        return None;
    }
    Some(match current {
        Some(index) if down => index.saturating_add(1).min(len - 1),
        Some(index) => index.saturating_sub(1).min(len - 1),
        None if down => 0,
        None => len - 1,
    })
}

fn count(value: Option<u64>) -> String {
    value
        .map(|number| number.to_string())
        .unwrap_or_else(|| "—".into())
}
fn time(value: Option<u64>) -> String {
    value
        .map(|ms| format!("{}:{:02}", ms / 60_000, ms / 1000 % 60))
        .unwrap_or_else(|| "—".into())
}

fn left_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    let label = label.into();
    Button::new(id)
        .ghost()
        .accessibility_label(label.clone())
        .child(
            div()
                .w_full()
                .overflow_hidden()
                .text_ellipsis()
                .child(label),
        )
}

fn keyboard_left_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    focused: bool,
    cx: &App,
) -> Button {
    left_button(id, label)
        .selected(focused)
        .when(focused, |button| {
            button.border_1().border_color(cx.theme().ring)
        })
}

fn muted_left_button(id: impl Into<ElementId>, label: impl Into<SharedString>, cx: &App) -> Button {
    let label = label.into();
    Button::new(id)
        .ghost()
        .accessibility_label(label.clone())
        .child(
            div()
                .w_full()
                .overflow_hidden()
                .text_ellipsis()
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
}

fn artwork_button(id: impl Into<ElementId>, url: Option<&str>, label: String, cx: &App) -> Button {
    let image = match url {
        Some(url) => img(SharedString::from(url.to_owned()))
            .size_12()
            .rounded_md()
            .into_any_element(),
        None => div()
            .size_12()
            .rounded_md()
            .bg(cx.theme().muted)
            .flex()
            .items_center()
            .justify_center()
            .text_color(cx.theme().muted_foreground)
            .child("♫")
            .into_any_element(),
    };
    Button::new(id)
        .ghost()
        .p_0()
        .size_12()
        .flex_shrink_0()
        .accessibility_label(label)
        .child(image)
}

fn playback_artwork(
    id: impl Into<ElementId>,
    url: Option<&str>,
    title: &str,
    size: Pixels,
    active: bool,
    cx: &App,
) -> Button {
    let id = id.into();
    let group = SharedString::from(format!("artwork-{id:?}"));
    let image = match url {
        Some(url) => img(SharedString::from(url.to_owned()))
            .size(size)
            .rounded_md()
            .into_any_element(),
        None => div()
            .size(size)
            .rounded_md()
            .bg(cx.theme().muted)
            .flex()
            .items_center()
            .justify_center()
            .text_color(cx.theme().muted_foreground)
            .child("♫")
            .into_any_element(),
    };
    Button::new(id)
        .ghost()
        .p_0()
        .size(size)
        .flex_shrink_0()
        .accessibility_label(format!("{} {title}", if active { "Pause" } else { "Play" }))
        .child(
            div()
                .relative()
                .size_full()
                .group(group.clone())
                .child(image)
                .child(
                    div()
                        .id("play-overlay")
                        .absolute()
                        .inset_0()
                        .rounded_md()
                        .bg(black().opacity(0.45))
                        .flex()
                        .items_center()
                        .justify_center()
                        .opacity(0.)
                        .group_hover(group, |style| style.opacity(1.))
                        .child(
                            div()
                                .size_8()
                                .rounded_full()
                                .bg(cx.theme().primary)
                                .text_color(cx.theme().primary_foreground)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(if active {
                                    IconName::Pause
                                } else {
                                    IconName::Play
                                }),
                        ),
                ),
        )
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
            state.splice(old_count + 1..old_count + 1, rows.len() - old_count);
        }
    } else {
        state.reset_with_uniform_height(1 + rows.len(), px(80.));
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
    playing: bool,
    position: f64,
    player_loading: bool,
    play_when_ready: bool,
    stream_ready: bool,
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
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let keyboard_focus = cx.focus_handle();
        keyboard_focus.focus(window, cx);
        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search for artists, tracks and more")
        });
        let search_subscription = cx.subscribe_in(
            &search_input,
            window,
            |this, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } => {
                    this.search(cx);
                    this.keyboard_region = KeyboardRegion::Content;
                    this.keyboard_focus.focus(window, cx);
                }
                InputEvent::Focus => {
                    this.hide_keyboard_selection();
                    this.keyboard_region = KeyboardRegion::Content;
                    if this.page != Page::Search {
                        this.remember(cx);
                        this.page = Page::Search;
                        this.status = None;
                        this.request_generation += 1;
                        this.loading = false;
                        this.content_scroll.scroll_to(ListOffset::default());
                        let query = this.search_input.read(cx).value().trim().to_string();
                        if !query.is_empty() {
                            this.submitted_query = query;
                            this.search(cx);
                        } else {
                            this.tracks.clear();
                            this.search_users.clear();
                            this.search_playlists.clear();
                            this.title.clear();
                        }
                    }
                    cx.notify();
                }
                _ => {}
            },
        );
        let seek_slider = cx.new(|_| SliderState::new().min(0.).max(1.).step(0.001));
        let detail_seek_slider = cx.new(|_| SliderState::new().min(0.).max(1.).step(0.001));
        let detail_seek_subscription =
            cx.subscribe_in(&detail_seek_slider, window, |this, _, event, window, cx| {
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
        let volume_slider = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(1.)
                .step(0.01)
                .default_value(0.8)
        });
        let volume_subscription =
            cx.subscribe_in(&volume_slider, window, |this, _, event, _, _| {
                if let SliderEvent::Change(value) = event {
                    #[cfg(target_os = "macos")]
                    this.player.set_volume(value.end());
                }
            });
        let subscription = cx.subscribe_in(&seek_slider, window, |this, _, event, window, cx| {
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
            _seek_subscription: subscription,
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
            playing: false,
            position: 0.,
            player_loading: false,
            play_when_ready: false,
            stream_ready: false,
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
    fn remember(&mut self, cx: &App) {
        self.back_stack.push(self.snapshot(cx));
        if self.back_stack.len() > 40 {
            self.back_stack.remove(0);
        }
        self.forward_stack.clear();
    }
    fn history_step(&mut self, backward: bool, window: &mut Window, cx: &mut Context<Self>) {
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
        self.request_generation += 1;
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
                    self.load_tracks("Feed".into(), |token| api::feed(&token), cx)
                }
                Page::Search => self.search(cx),
                Page::Library if self.library_tab == "Favorites" => {
                    self.load_favorites(cx);
                }
                Page::Library if self.library_tab == "History" => {
                    self.load_tracks("History".into(), |token| api::history(&token), cx)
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
    #[cfg(target_os = "macos")]
    pub fn start_login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match LoginView::new(window, cx) {
            Ok(login) => self.login = Some(login),
            Err(error) => {
                self.status = Some(error);
                cx.notify();
                return;
            }
        }
        self.status = None;
        let (sender, mut receiver) = futures::channel::mpsc::unbounded();
        cx.spawn(async move |this, cx| {
            while let Some(token) = receiver.next().await {
                let _ = this.update(cx, |this, cx| {
                    if this.login.is_some() && !this.loading {
                        this.login = None;
                        this.connect(token, cx);
                    }
                });
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(2))
                    .await;
                let active = this
                    .update(cx, |this, _| {
                        if let Some(login) = &this.login {
                            login.scan_cookies(sender.clone());
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or(false);
                if !active {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }
    fn connect(&mut self, token: String, cx: &mut Context<Self>) {
        self.loading = true;
        self.status = None;
        cx.notify();
        let task = cx.background_spawn(async move {
            let user = api::me(&token)?;
            let playlists = api::playlists(&token)?;
            Ok::<_, String>((token, user, playlists))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            _ = this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok((token, user, playlists)) => {
                        this.token = token;
                        this.user = Some(user);
                        let mut seen = std::collections::HashSet::new();
                        this.playlists = playlists
                            .into_iter()
                            .filter(|playlist| seen.insert(playlist.key()))
                            .collect();
                        this.status = None;
                        this.load_tracks("Your feed".into(), |token| api::feed(&token), cx);
                    }
                    Err(error) => this.status = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }
    #[cfg(target_os = "macos")]
    fn sign_out(&mut self, cx: &mut Context<Self>) {
        LoginView::clear_session();
        self.player.pause();
        self.playing = false;
        self.play_generation += 1;
        self.request_generation += 1;
        self.token.clear();
        self.user = None;
        self.back_stack.clear();
        self.forward_stack.clear();
        self.submitted_query.clear();
        self.playlists.clear();
        self.tracks.clear();
        self.queue.clear();
        self.play_order.reset(0, 0);
        self.queue_collection = None;
        self.pending_collection = None;
        self.collection_generation += 1;
        self.queue_favorites_generation = None;
        self.session_history.clear();
        self.selected = None;
        self.viewed_track = None;
        self.viewed_favorites_generation = None;
        self.viewed_comments.clear();
        self.viewed_waveform.clear();
        self.view_generation += 1;
        self.view_loading = false;
        self.comments.clear();
        self.waveform.clear();
        self.position = 0.;
        self.page = Page::Home;
        self.status = None;
        self.loading = false;
        self.player_loading = false;
        self.stream_ready = false;
        cx.notify();
    }
    fn load_tracks(
        &mut self,
        title: String,
        operation: impl FnOnce(String) -> Result<Vec<Track>, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.token.is_empty() {
            self.status = Some("Connect your SoundCloud account first.".into());
            cx.notify();
            return;
        }
        self.request_generation += 1;
        let generation = self.request_generation;
        self.loading = true;
        self.status = None;
        self.tracks.clear();
        self.title = title;
        let token = self.token.clone();
        let task = cx.background_spawn(async move { operation(token) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            _ = this.update(cx, |this, cx| {
                if this.request_generation != generation {
                    return;
                }
                this.loading = false;
                match result {
                    Ok(mut tracks) => {
                        if this.page == Page::Library && this.library_tab == "History" {
                            let mut recent = this.session_history.clone();
                            recent.append(&mut tracks);
                            tracks = recent;
                        }
                        let mut seen = std::collections::HashSet::new();
                        tracks.retain(|track| seen.insert(track.key()));
                        this.tracks = tracks;
                    }
                    Err(error) => this.status = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn load_favorites(&mut self, cx: &mut Context<Self>) {
        if self.token.is_empty() {
            self.status = Some("Connect your SoundCloud account first.".into());
            cx.notify();
            return;
        }
        self.request_generation += 1;
        let generation = self.request_generation;
        self.loading = true;
        self.status = None;
        self.title = "Favorites".into();
        self.tracks.clear();
        let token = self.token.clone();
        let user_id = self.user.as_ref().map(User::key).unwrap_or_default();
        let (sender, mut receiver) = futures::channel::mpsc::unbounded();
        cx.background_spawn(async move {
            let result = api::favorites_pages(&token, &user_id, |tracks| {
                sender.unbounded_send(Ok(Some(tracks))).is_ok()
            });
            let _ = sender.unbounded_send(result.map(|()| None));
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let mut seen = std::collections::HashSet::new();
            while let Some(result) = receiver.next().await {
                let keep_receiving = this
                    .update(cx, |this, cx| {
                        if this.request_generation != generation {
                            return false;
                        }
                        match result {
                            Ok(Some(tracks)) => {
                                let tracks: Vec<_> = tracks
                                    .into_iter()
                                    .filter(|track| seen.insert(track.key()))
                                    .collect();
                                if this.queue_favorites_generation == Some(generation) {
                                    this.queue.extend(tracks.iter().cloned());
                                }
                                this.tracks.extend(tracks);
                            }
                            Ok(None) => this.loading = false,
                            Err(error) => {
                                this.loading = false;
                                this.status = Some(error);
                            }
                        }
                        cx.notify();
                        this.loading
                    })
                    .unwrap_or(false);
                if !keep_receiving {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }
    fn search(&mut self, cx: &mut Context<Self>) {
        let query = self.search_input.read(cx).value().trim().to_owned();
        if query.is_empty() {
            self.status = Some("Enter a search term.".into());
            cx.notify();
            return;
        }
        if self.page != Page::Search
            || (!self.submitted_query.is_empty() && self.submitted_query != query)
        {
            self.remember(cx);
        }
        self.page = Page::Search;
        self.submitted_query = query.clone();
        if self.search_tab == "Tracks" {
            self.load_tracks(
                format!("Results for ‘{query}’"),
                move |token| api::search(&token, &query),
                cx,
            );
            return;
        }
        if self.token.is_empty() {
            self.status = Some("Connect your SoundCloud account first.".into());
            cx.notify();
            return;
        }
        self.request_generation += 1;
        let generation = self.request_generation;
        self.loading = true;
        self.status = None;
        self.search_users.clear();
        self.search_playlists.clear();
        self.title = format!("Results for ‘{query}’");
        let tab = self.search_tab;
        let token = self.token.clone();
        let task = cx.background_spawn(async move {
            if tab == "Artists" {
                api::search_users(&token, &query).map(|users| (users, Vec::new()))
            } else {
                api::search_playlists(&token, &query).map(|playlists| (Vec::new(), playlists))
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            _ = this.update(cx, |this, cx| {
                if this.request_generation != generation {
                    return;
                }
                this.loading = false;
                match result {
                    Ok((users, playlists)) => {
                        this.search_users = users;
                        this.search_playlists = playlists;
                    }
                    Err(error) => this.status = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn open_playlist(&mut self, playlist: Playlist, cx: &mut Context<Self>) {
        self.remember(cx);
        self.page = Page::Playlist(playlist.key());
        self.content_scroll.scroll_to(ListOffset::default());
        self.load_tracks(
            playlist.title.clone(),
            move |token| api::playlist(&token, &playlist.key()).map(|p| p.tracks),
            cx,
        );
    }
    fn toggle_playlist(&mut self, playlist: Playlist, cx: &mut Context<Self>) {
        let key = playlist.key();
        if self.pending_collection.as_deref() == Some(&key) {
            self.collection_generation += 1;
            self.pending_collection = None;
            cx.notify();
            return;
        }
        if self.queue_collection.as_deref() == Some(&key) && self.selected.is_some() {
            self.toggle_playback(cx);
            return;
        }
        self.collection_generation += 1;
        let generation = self.collection_generation;
        self.pending_collection = Some(key.clone());
        self.status = None;
        let token = self.token.clone();
        let task = cx.background_spawn(async move { api::playlist(&token, &key) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.collection_generation != generation {
                    return;
                }
                this.pending_collection = None;
                match result {
                    Ok(playlist) if !playlist.tracks.is_empty() => {
                        this.queue_collection = Some(playlist.key());
                        this.queue_favorites_generation = None;
                        this.queue = playlist.tracks;
                        this.queue_index = 0;
                        this.play_order.reset(this.queue.len(), this.queue_index);
                        this.play_track(this.queue[0].clone(), cx);
                    }
                    Ok(_) => this.status = Some("This playlist has no playable tracks.".into()),
                    Err(error) => this.status = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn open_artist(&mut self, user: User, cx: &mut Context<Self>) {
        self.remember(cx);
        self.page = Page::Artist(user.clone());
        self.content_scroll.scroll_to(ListOffset::default());
        self.select_artist_tab("All", cx);
    }
    fn load_following(&mut self, cx: &mut Context<Self>) {
        let token = self.token.clone();
        let id = self.user.as_ref().map(User::key).unwrap_or_default();
        if token.is_empty() {
            self.status = Some("Connect your SoundCloud account first.".into());
            cx.notify();
            return;
        }
        self.request_generation += 1;
        let generation = self.request_generation;
        self.loading = true;
        let task = cx.background_spawn(async move { api::following(&token, &id) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            _ = this.update(cx, |this, cx| {
                if this.request_generation != generation {
                    return;
                }
                this.loading = false;
                match result {
                    Ok(users) => this.following = users,
                    Err(error) => this.status = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn select_artist_tab(&mut self, tab: &'static str, cx: &mut Context<Self>) {
        let Page::Artist(user) = self.page.clone() else {
            return;
        };
        self.artist_tab = tab;
        let id = user.key();
        if tab == "Albums" || tab == "Playlists" {
            self.request_generation += 1;
            let generation = self.request_generation;
            self.loading = true;
            self.artist_playlists.clear();
            self.status = None;
            let token = self.token.clone();
            let task = cx.background_spawn(async move { api::artist_playlists(&token, &id) });
            cx.spawn(async move |this, cx| {
                let result = task.await;
                _ = this.update(cx, |this, cx| {
                    if this.request_generation != generation {
                        return;
                    }
                    this.loading = false;
                    match result {
                        Ok(items) => this.artist_playlists = items,
                        Err(error) => this.status = Some(error),
                    }
                    cx.notify();
                });
            })
            .detach();
        } else if tab == "Reposts" || tab == "All" {
            self.request_generation += 1;
            let generation = self.request_generation;
            self.loading = true;
            self.artist_playlists.clear();
            self.tracks.clear();
            self.status = None;
            let token = self.token.clone();
            let task = cx
                .background_spawn(async move { api::artist_stream(&token, &id, tab == "Reposts") });
            cx.spawn(async move |this, cx| {
                let result = task.await;
                _ = this.update(cx, |this, cx| {
                    if this.request_generation != generation {
                        return;
                    }
                    this.loading = false;
                    match result {
                        Ok((mut tracks, mut playlists)) => {
                            let mut seen = std::collections::HashSet::new();
                            tracks.retain(|track| seen.insert(track.key()));
                            let mut seen = std::collections::HashSet::new();
                            playlists.retain(|playlist| seen.insert(playlist.key()));
                            this.tracks = tracks;
                            this.artist_playlists = playlists;
                        }
                        Err(error) => this.status = Some(error),
                    }
                    cx.notify();
                });
            })
            .detach();
        } else {
            self.load_tracks(
                user.username.clone(),
                move |token| {
                    let mut tracks = api::artist_tracks(&token, &id)?;
                    if tab == "Popular tracks" {
                        tracks.sort_by_key(|track| {
                            std::cmp::Reverse(track.playback_count.unwrap_or(0))
                        });
                    }
                    Ok(tracks)
                },
                cx,
            );
        }
        cx.notify();
    }
    fn playlist_buttons(
        &self,
        items: &[Playlist],
        focused: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut list = div().flex().flex_col().gap_2();
        if items.is_empty() {
            list = list.child(div().py_4().text_color(cx.theme().muted_foreground).child(
                if self.loading {
                    "Loading…"
                } else {
                    "Nothing here yet"
                },
            ));
        }
        for playlist in items {
            let image_playlist = playlist.clone();
            let title_playlist = playlist.clone();
            let url = playlist
                .artwork_url
                .as_deref()
                .or(playlist.calculated_artwork_url.as_deref())
                .or_else(|| {
                    playlist
                        .tracks
                        .iter()
                        .find_map(|track| track.artwork_url.as_deref())
                })
                .or_else(|| {
                    playlist
                        .user
                        .as_ref()
                        .and_then(|user| user.avatar_url.as_deref())
                });
            let creator = playlist.user.clone();
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .py_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        playback_artwork(
                            SharedString::from(format!("collection-image-{}", playlist.key())),
                            url,
                            &playlist.title,
                            px(48.),
                            self.pending_collection
                                .as_ref()
                                .is_some_and(|key| *key == playlist.key())
                                || (self
                                    .queue_collection
                                    .as_ref()
                                    .is_some_and(|key| *key == playlist.key())
                                    && (self.playing
                                        || (self.player_loading && self.play_when_ready))),
                            cx,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_playlist(image_playlist.clone(), cx)
                        })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                keyboard_left_button(
                                    SharedString::from(format!("collection-{}", playlist.key())),
                                    playlist.title.clone(),
                                    focused,
                                    cx,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.open_playlist(title_playlist.clone(), cx)
                                    },
                                )),
                            )
                            .when_some(creator, |row, creator| {
                                row.child(
                                    left_button(
                                        SharedString::from(format!(
                                            "collection-creator-{}",
                                            playlist.key()
                                        )),
                                        creator.username.clone(),
                                    )
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| this.open_artist(creator.clone(), cx),
                                    )),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("{} tracks", count(playlist.track_count))),
                    ),
            );
        }
        list.into_any_element()
    }
    fn artist_list(
        &self,
        users: &[User],
        namespace: &'static str,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut list = div().flex().flex_col().gap_1();
        if users.is_empty() {
            return list
                .child(if self.loading {
                    "Loading…"
                } else {
                    "No artists to show"
                })
                .into_any_element();
        }
        for user in users {
            let image_user = user.clone();
            let title_user = user.clone();
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .py_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        artwork_button(
                            SharedString::from(format!("{namespace}-image-{}", user.key())),
                            user.avatar_url.as_deref(),
                            format!("Open {}", user.username),
                            cx,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_artist(image_user.clone(), cx)
                        })),
                    )
                    .child(
                        div().flex_1().min_w_0().child(
                            keyboard_left_button(
                                SharedString::from(format!("{namespace}-{}", user.key())),
                                user.username.clone(),
                                focused,
                                cx,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| this.open_artist(title_user.clone(), cx),
                            )),
                        ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("{} followers", count(user.followers_count))),
                    ),
            );
        }
        list.into_any_element()
    }
    fn open_track(&mut self, track: Track, cx: &mut Context<Self>) {
        self.remember(cx);
        self.viewed_favorites_generation =
            (self.page == Page::Library && self.library_tab == "Favorites" && self.loading)
                .then_some(self.request_generation);
        self.page = Page::Track;
        self.content_scroll.scroll_to(ListOffset::default());
        self.set_viewed_track(track, cx);
    }
    fn set_viewed_track(&mut self, track: Track, cx: &mut Context<Self>) {
        self.viewed_track = Some(track.clone());
        self.viewed_waveform.clear();
        self.viewed_comments.clear();
        self.view_generation += 1;
        let generation = self.view_generation;
        self.view_loading = true;
        let token = self.token.clone();
        let task = cx.background_spawn(async move {
            let waveform = api::waveform(&track).unwrap_or_default();
            let comments = api::comments(&token, &track.key()).unwrap_or_default();
            (waveform, comments)
        });
        cx.spawn(async move |this, cx| {
            let (waveform, comments) = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.view_generation == generation {
                    this.viewed_waveform = waveform;
                    this.viewed_comments = comments;
                    this.view_loading = false;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
    fn track_is_selected(&self, track: &Track) -> bool {
        self.selected
            .as_ref()
            .is_some_and(|selected| selected.key() == track.key())
    }
    fn track_is_active(&self, track: &Track) -> bool {
        self.track_is_selected(track)
            && (self.playing || (self.player_loading && self.play_when_ready))
    }
    fn play_from_list(&mut self, track: Track, cx: &mut Context<Self>) {
        self.collection_generation += 1;
        self.pending_collection = None;
        if self.track_is_selected(&track) {
            self.toggle_playback(cx);
            return;
        }
        self.queue_collection = None;
        self.queue_favorites_generation =
            (self.page == Page::Library && self.library_tab == "Favorites" && self.loading)
                .then_some(self.request_generation)
                .or_else(|| {
                    (self.page == Page::Track
                        && self.viewed_favorites_generation == Some(self.request_generation))
                    .then_some(self.request_generation)
                });
        if self.tracks.iter().any(|item| item.key() == track.key()) {
            self.queue = self.tracks.clone();
        } else if !self.queue.iter().any(|item| item.key() == track.key()) {
            self.queue = vec![track.clone()];
        }
        self.queue_index = self
            .queue
            .iter()
            .position(|item| item.key() == track.key())
            .unwrap_or(0);
        if self.queue.is_empty() {
            self.queue.push(track.clone());
        }
        self.play_order.reset(self.queue.len(), self.queue_index);
        self.play_track(track, cx);
    }
    fn play_track(&mut self, track: Track, cx: &mut Context<Self>) {
        if self.page == Page::Track
            && self
                .viewed_track
                .as_ref()
                .is_some_and(|viewed| self.track_is_selected(viewed))
            && !self.track_is_selected(&track)
        {
            self.set_viewed_track(track.clone(), cx);
        }
        #[cfg(target_os = "macos")]
        self.player.pause();
        self.selected = Some(track.clone());
        self.comments.clear();
        self.waveform.clear();
        self.position = 0.;
        self.comment_timeline.reset(0);
        self.playing = false;
        self.player_loading = true;
        self.play_when_ready = true;
        self.stream_ready = false;
        self.pending_seek = None;
        self.status = None;
        self.play_generation += 1;
        let generation = self.play_generation;
        let token = self.token.clone();
        #[cfg(target_os = "macos")]
        self.player
            .set_volume(self.volume_slider.read(cx).value().end());
        let details_track = track.clone();
        let details_token = token.clone();
        let details = cx.background_spawn(async move {
            let waveform = api::waveform(&details_track).unwrap_or_default();
            let comments = api::comments(&details_token, &details_track.key()).unwrap_or_default();
            (waveform, comments)
        });
        cx.spawn(async move |this, cx| {
            let (waveform, comments) = details.await;
            _ = this.update(cx, |this, cx| {
                if this.play_generation != generation {
                    return;
                }
                this.waveform = waveform;
                this.comments = comments;
                cx.notify();
            });
        })
        .detach();
        let history_track = track.clone();
        let history_token = token.clone();
        let stream = cx.background_spawn(async move { api::stream(&token, &track) });
        cx.spawn(async move |this, cx| {
            let result = stream.await;
            _ = this.update(cx, |this, cx| {
                if this.play_generation != generation {
                    return;
                }
                this.player_loading = false;
                match result {
                    #[cfg(target_os = "macos")]
                    Ok(url) => match this.player.play_url(&url) {
                        Ok(()) => {
                            this.stream_ready = true;
                            if let Some(timestamp) = this.pending_seek.take() {
                                this.player.seek(timestamp as f64 / 1000.);
                                this.position = timestamp as f64 / 1000.;
                            }
                            this.playing = this.play_when_ready;
                            if !this.play_when_ready {
                                this.player.pause();
                            }
                            this.session_history
                                .retain(|track| track.key() != history_track.key());
                            this.session_history.insert(0, history_track.clone());
                            let history = cx.background_spawn(async move {
                                api::record_play(&history_token, &history_track)
                            });
                            cx.spawn(async move |this, cx| {
                                if let Err(error) = history.await {
                                    _ = this.update(cx, |this, cx| {
                                        this.status = Some(error);
                                        cx.notify();
                                    });
                                }
                            })
                            .detach();
                        }
                        Err(error) => this.status = Some(error),
                    },
                    #[cfg(not(target_os = "macos"))]
                    Ok(_) => this.status = Some("Playback currently requires macOS.".into()),
                    Err(error) => this.status = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn seek_fraction(&mut self, fraction: f32, cx: &mut Context<Self>) {
        if let Some(duration) = self.selected.as_ref().and_then(|track| track.duration) {
            let position = f64::from(fraction.clamp(0., 1.)) * duration as f64 / 1000.;
            #[cfg(target_os = "macos")]
            if !self.player_loading {
                self.player.seek(position);
            }
            if self.player_loading {
                self.pending_seek = Some((position * 1000.) as u64);
            }
            self.position = position;
            self.comment_timeline.reset((position * 1000.) as u64);
            cx.notify();
        }
    }
    fn seek_to_comment(
        &mut self,
        timestamp: u64,
        detail: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if detail
            && let Some(track) = self.viewed_track.clone()
            && !self.track_is_selected(&track)
        {
            self.play_from_list(track, cx);
        }
        if let Some(duration) = self
            .selected
            .as_ref()
            .and_then(|track| track.duration)
            .filter(|duration| *duration > 0)
        {
            let fraction = (timestamp as f64 / duration as f64).clamp(0., 1.) as f32;
            self.seek_fraction(fraction, cx);
            self.seek_slider
                .update(cx, |slider, cx| slider.set_value(fraction, window, cx));
            if self
                .viewed_track
                .as_ref()
                .is_some_and(|track| self.track_is_selected(track))
            {
                self.detail_seek_slider
                    .update(cx, |slider, cx| slider.set_value(fraction, window, cx));
            }
        }
    }
    fn shift_queue(&mut self, forward: bool, automatic: bool, cx: &mut Context<Self>) -> bool {
        let index = if forward {
            self.play_order
                .next(self.queue.len(), self.queue_index, automatic)
        } else {
            self.play_order.previous(self.queue.len(), self.queue_index)
        };
        if let Some((index, track)) =
            index.and_then(|index| self.queue.get(index).cloned().map(|track| (index, track)))
        {
            self.collection_generation += 1;
            self.pending_collection = None;
            self.queue_index = index;
            self.play_track(track, cx);
            true
        } else {
            false
        }
    }
    fn toggle_playback(&mut self, cx: &mut Context<Self>) {
        if self.player_loading {
            self.play_when_ready = !self.play_when_ready;
            cx.notify();
            return;
        }
        if !self.stream_ready
            && let Some(track) = self.selected.clone()
        {
            self.play_track(track, cx);
            return;
        }
        #[cfg(target_os = "macos")]
        if self.selected.is_some() && !self.player_loading {
            if self.playing {
                self.player.pause();
                self.comment_timeline.reset((self.position * 1000.) as u64);
            } else {
                self.player.play();
            }
            self.playing = !self.playing;
        }
        cx.notify();
    }
    pub fn start_clock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(100))
                    .await;
                let alive = this.update_in(cx, |this, window, cx| {
                    if this
                        .viewed_track
                        .as_ref()
                        .is_some_and(|track| !this.track_is_selected(track))
                        && this.detail_seek_slider.read(cx).value().end() != 0.
                    {
                        this.detail_seek_slider
                            .update(cx, |slider, cx| slider.set_value(0., window, cx));
                    }
                    if !this.playing
                        && !this.player_loading
                        && let Some(track) = this.viewed_track.as_ref()
                        && this.track_is_selected(track)
                        && let Some(duration) = track.duration.filter(|duration| *duration > 0)
                    {
                        let ratio =
                            (this.position / (duration as f64 / 1000.)).clamp(0., 1.) as f32;
                        if (this.detail_seek_slider.read(cx).value().end() - ratio).abs() > 0.001 {
                            this.detail_seek_slider
                                .update(cx, |slider, cx| slider.set_value(ratio, window, cx));
                        }
                    }
                    #[cfg(target_os = "macos")]
                    if this.playing {
                        if this.player.failed() {
                            this.playing = false;
                            this.status = Some("SoundCloud couldn’t play this track.".into());
                            cx.notify();
                            return;
                        }
                        this.position = this.player.position();
                        this.comment_timeline.update(
                            (this.position * 1000.) as u64,
                            this.timeline_epoch.elapsed(),
                            &this.comments,
                        );
                        let ratio = this
                            .selected
                            .as_ref()
                            .and_then(|track| track.duration)
                            .filter(|value| *value > 0)
                            .map(|duration| {
                                (this.position / (duration as f64 / 1000.)).clamp(0., 1.) as f32
                            })
                            .unwrap_or(0.);
                        this.seek_slider
                            .update(cx, |slider, cx| slider.set_value(ratio, window, cx));
                        if this
                            .viewed_track
                            .as_ref()
                            .is_some_and(|track| this.track_is_selected(track))
                        {
                            this.detail_seek_slider
                                .update(cx, |slider, cx| slider.set_value(ratio, window, cx));
                        }
                        if let Some(duration) =
                            this.selected.as_ref().and_then(|track| track.duration)
                            && this.position > 1.
                            && this.position >= duration as f64 / 1000. - 0.25
                            && !this.shift_queue(true, true, cx)
                        {
                            this.playing = false;
                        }
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }
    fn comment_row(
        &self,
        comment: &Comment,
        index: usize,
        prefix: &'static str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let author = comment.user.clone();
        let avatar_author = author.clone();
        let name_author = author.clone();
        let key = format!("{prefix}-comment-{}-{index}", comment.id.unwrap_or(0));
        let avatar = match author.avatar_url.as_ref() {
            Some(url) => img(SharedString::from(url.clone()))
                .size_10()
                .rounded_full()
                .into_any_element(),
            None => div()
                .size_10()
                .rounded_full()
                .bg(cx.theme().muted)
                .flex()
                .items_center()
                .justify_center()
                .child(IconName::UserRound)
                .into_any_element(),
        };
        let mut header = div().flex().items_center().gap_1().min_w_0().child(
            Button::new(SharedString::from(format!("{key}-author")))
                .ghost()
                .h_6()
                .px_1()
                .min_w_0()
                .accessibility_label(format!("Open {}", author.username))
                .child(
                    div()
                        .overflow_hidden()
                        .text_ellipsis()
                        .font_semibold()
                        .child(author.username),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_artist(name_author.clone(), cx);
                })),
        );
        if let Some(timestamp) = comment.timestamp {
            header = header
                .child(div().text_color(cx.theme().muted_foreground).child("·"))
                .child(
                    Button::new(SharedString::from(format!("{key}-time")))
                        .ghost()
                        .h_6()
                        .px_1()
                        .flex_shrink_0()
                        .accessibility_label(format!("Seek to {}", time(Some(timestamp))))
                        .child(
                            div()
                                .text_color(cx.theme().muted_foreground)
                                .child(time(Some(timestamp))),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.seek_to_comment(timestamp, prefix == "detail", window, cx);
                        })),
                );
        }
        div()
            .flex()
            .items_start()
            .gap_3()
            .child(
                Button::new(SharedString::from(format!("{key}-avatar")))
                    .ghost()
                    .p_1()
                    .size_12()
                    .flex_shrink_0()
                    .accessibility_label(format!("Open {}", avatar_author.username))
                    .child(avatar)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_artist(avatar_author.clone(), cx);
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(header)
                    .child(div().pl_1().child(comment.body.clone())),
            )
    }
    fn waveform(
        &self,
        height: f32,
        detail: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let track = if detail {
            self.viewed_track.as_ref()
        } else {
            self.selected.as_ref()
        };
        let samples = if detail {
            &self.viewed_waveform
        } else {
            &self.waveform
        };
        let comments = if detail {
            &self.viewed_comments
        } else {
            &self.comments
        };
        let max = samples.iter().copied().max().unwrap_or(1).max(1) as f32;
        let progress = track
            .and_then(|t| t.duration)
            .filter(|d| *d > 0)
            .filter(|_| !detail || track.is_some_and(|track| self.track_is_selected(track)))
            .map(|d| self.position / (d as f64 / 1000.))
            .unwrap_or(0.);
        let mut bars = div()
            .w_full()
            .h(px(height))
            .flex()
            .items_center()
            .gap_0p5()
            .overflow_hidden();
        let count = samples.len().min(120);
        for bar in 0..count {
            let start = bar * samples.len() / count;
            let end = ((bar + 1) * samples.len() / count).max(start + 1);
            let sample = samples[start..end].iter().copied().max().unwrap_or(0);
            let fraction = bar as f64 / count.max(1) as f64;
            let size = ((sample as f32 / max).powf(1.5) * height).max(2.);
            let marker = track
                .and_then(|track| track.duration)
                .filter(|duration| *duration > 0)
                .is_some_and(|duration| {
                    comments
                        .iter()
                        .filter_map(|comment| comment.timestamp)
                        .any(|time| {
                            let at = time as f64 / duration as f64;
                            at >= fraction && at < (bar + 1) as f64 / count as f64
                        })
                });
            let color = if fraction <= progress {
                cx.theme().primary
            } else {
                cx.theme().muted_foreground.opacity(0.45)
            };
            bars = bars.child(div().relative().flex_1().h(px(size)).bg(color).when(
                marker,
                |bar| {
                    bar.child(
                        div()
                            .absolute()
                            .top(relative(0.5))
                            .w_full()
                            .h_0p5()
                            .bg(cx.theme().foreground),
                    )
                },
            ));
        }
        let state = if detail {
            &self.detail_seek_slider
        } else {
            &self.seek_slider
        };
        let focus = if detail {
            &self.detail_seek_focus
        } else {
            &self.player_seek_focus
        };
        let percentage = state.read(cx).percentage().end;
        div()
            .id(if detail {
                "detail-waveform"
            } else {
                "player-waveform"
            })
            .relative()
            .w_full()
            .flex_shrink_0()
            .when(
                focus.is_focused(window) && window.last_input_was_keyboard(),
                |wave| wave.border_1().border_color(cx.theme().ring),
            )
            .child(
                WaveSlider::new(state)
                    .w_full()
                    .h(px(height))
                    .accessibility_label("Seek in track")
                    .track_focus(focus)
                    .disabled(track.is_none())
                    .child(
                        SliderTrack::new(state)
                            .relative()
                            .size_full()
                            .disabled(track.is_none())
                            .child(
                                SliderIndicator::new(state)
                                    .absolute()
                                    .size_full()
                                    .child(bars),
                            )
                            .child(
                                SliderThumb::new(state)
                                    .absolute()
                                    .left(relative(percentage))
                                    .top(relative(0.5))
                                    .size_1()
                                    .opacity(0.)
                                    .disabled(track.is_none()),
                            ),
                    ),
            )
            .when(!detail && self.playing, |wave| {
                wave.when_some(
                    self.comment_timeline.active().and_then(|(index, closing)| {
                        self.comments
                            .get(index)
                            .map(|comment| (index, closing, comment))
                    }),
                    |wave, (index, closing, comment)| {
                        let fraction = self
                            .selected
                            .as_ref()
                            .and_then(|track| track.duration)
                            .filter(|duration| *duration > 0)
                            .map(|duration| comment.timestamp.unwrap_or(0) as f32 / duration as f32)
                            .unwrap_or(0.)
                            .clamp(0., 0.72);
                        let surface = div()
                            .relative()
                            .w_56()
                            .p_3()
                            .rounded_md()
                            .border_1()
                            .border_color(cx.theme().border)
                            .bg(cx.theme().popover.opacity(1.))
                            .text_sm()
                            .child(self.comment_row(comment, index, "popup", cx))
                            .with_animation(
                                SharedString::from(format!(
                                    "comment-{index}-{}",
                                    if closing { "out" } else { "in" }
                                )),
                                Animation::new(std::time::Duration::from_millis(180)),
                                move |surface, delta| {
                                    let visibility = if closing { 1. - delta } else { delta };
                                    surface.opacity(visibility).top(px(6. * (1. - visibility)))
                                },
                            );
                        wave.child(
                            deferred(
                                div()
                                    .absolute()
                                    .bottom(relative(1.))
                                    .left(relative(fraction))
                                    .mb_2()
                                    .child(surface),
                            )
                            .with_priority(1),
                        )
                    },
                )
            })
    }
    fn invalidate_content_selection(&self) {
        if self.keyboard_selection_visible
            && self.keyboard_region == KeyboardRegion::Content
            && let Some(index) = self.content_cursor
            && index + 1 < self.content_scroll.item_count()
        {
            self.content_scroll.remeasure_items(index + 1..index + 2);
        }
    }

    fn hide_keyboard_selection(&mut self) {
        self.invalidate_content_selection();
        self.keyboard_selection_visible = false;
    }

    fn move_keyboard_selection(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.invalidate_content_selection();
        self.keyboard_selection_visible = true;
        match self.keyboard_region {
            KeyboardRegion::Content if self.page != Page::Track => {
                self.content_cursor =
                    advance_selection(self.content_cursor, self.content_rows.len(), down);
                if let Some(index) = self.content_cursor {
                    self.content_scroll.scroll_to_reveal_item(index + 1);
                }
            }
            KeyboardRegion::Sidebar => {
                self.sidebar_cursor =
                    advance_selection(self.sidebar_cursor, 4 + self.playlists.len(), down);
                if let Some(index) = self.sidebar_cursor.filter(|index| *index >= 4) {
                    self.sidebar_scroll
                        .scroll_to_item(index - 4, ScrollStrategy::Nearest);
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
            self.collection_generation += 1;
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

    fn start_playlist_from_keyboard(&mut self, playlist: Playlist, cx: &mut Context<Self>) {
        if self.pending_collection.as_deref() == Some(&playlist.key()) {
            return;
        }
        if self.queue_collection.as_deref() == Some(&playlist.key())
            && (self.playing || (self.player_loading && self.play_when_ready))
        {
            return;
        }
        self.toggle_playlist(playlist, cx);
    }

    fn activate_keyboard_selection(
        &mut self,
        play: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.keyboard_selection_visible
            && !(self.keyboard_region == KeyboardRegion::Content && self.page == Page::Track)
        {
            return;
        }
        match self.keyboard_region {
            KeyboardRegion::Sidebar => {
                let Some(index) = self.sidebar_cursor else {
                    return;
                };
                if index < 4 {
                    let page = [Page::Home, Page::Feed, Page::Search, Page::Library][index].clone();
                    self.navigate_to(page, cx);
                    self.keyboard_region = KeyboardRegion::Content;
                } else if let Some(playlist) = self.playlists.get(index - 4).cloned() {
                    if play {
                        self.start_playlist_from_keyboard(playlist, cx);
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
                    self.collection_generation += 1;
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
                                self.start_playlist_from_keyboard(playlist, cx);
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
        }
        self.keyboard_focus.focus(window, cx);
        cx.notify();
    }

    fn change_tab_from_keyboard(&mut self, forward: bool, cx: &mut Context<Self>) {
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
        let next = if forward {
            (current + 1).min(tabs.len() - 1)
        } else {
            current.saturating_sub(1)
        };
        if current == next {
            return;
        }
        let tab = tabs[next];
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

    fn navigate_to(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.page == page {
            return;
        }
        self.remember(cx);
        self.page = page.clone();
        self.content_scroll.scroll_to(ListOffset::default());
        self.status = None;
        self.request_generation += 1;
        self.loading = false;
        if page == Page::Feed || (page == Page::Home && self.user.is_some()) {
            self.load_tracks("Feed".into(), |token| api::feed(&token), cx);
        }
        if page == Page::Search && !self.search_input.read(cx).value().trim().is_empty() {
            self.search(cx);
        }
        if page == Page::Library && self.library_tab == "History" {
            self.load_tracks("History".into(), |token| api::history(&token), cx);
        }
        if page == Page::Library && self.library_tab == "Following" {
            self.load_following(cx);
        }
        if page == Page::Library && self.library_tab == "Favorites" {
            self.load_favorites(cx);
        }
        cx.notify();
    }

    fn select_library_tab(&mut self, tab: &'static str, cx: &mut Context<Self>) {
        if self.library_tab != tab {
            self.remember(cx);
        }
        self.library_tab = tab;
        self.status = None;
        self.tracks.clear();
        self.request_generation += 1;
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

    fn nav_button(
        &self,
        label: &'static str,
        page: Page,
        index: usize,
        cx: &mut Context<Self>,
    ) -> Button {
        let selected = self.page == page;
        left_button(label, label)
            .selected(
                selected
                    || (self.keyboard_selection_visible
                        && self.keyboard_region == KeyboardRegion::Sidebar
                        && self.sidebar_cursor == Some(index)),
            )
            .when(
                self.keyboard_selection_visible
                    && self.keyboard_region == KeyboardRegion::Sidebar
                    && self.sidebar_cursor == Some(index),
                |button| button.border_1().border_color(cx.theme().ring),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.keyboard_region = KeyboardRegion::Content;
                this.navigate_to(page.clone(), cx);
            }))
    }
    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut side = div()
            .w_56()
            .h_full()
            .min_h_0()
            .flex_shrink_0()
            .id("sidebar")
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .bg(cx.theme().sidebar)
            .border_r_1()
            .border_color(cx.theme().border)
            .child(self.nav_button("Home", Page::Home, 0, cx))
            .child(self.nav_button("Feed", Page::Feed, 1, cx))
            .child(self.nav_button("Search", Page::Search, 2, cx))
            .child(self.nav_button("Library", Page::Library, 3, cx))
            .child(
                div()
                    .pt_6()
                    .pb_2()
                    .text_xs()
                    .font_semibold()
                    .text_color(cx.theme().muted_foreground)
                    .child("YOUR PLAYLISTS"),
            );
        if self.user.is_none() {
            side = side.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("Connect to see your playlists"),
            );
        }
        if !self.playlists.is_empty() {
            side = side.child(
                uniform_list(
                    "sidebar-playlists",
                    self.playlists.len(),
                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|ix| {
                                let playlist = this.playlists[ix].clone();
                                div().pb_2().child(
                                    left_button(
                                        SharedString::from(format!("playlist-{}", playlist.key())),
                                        playlist.title.clone(),
                                    )
                                    .selected(
                                        this.keyboard_selection_visible
                                            && this.keyboard_region == KeyboardRegion::Sidebar
                                            && this.sidebar_cursor == Some(ix + 4),
                                    )
                                    .when(
                                        this.keyboard_selection_visible
                                            && this.keyboard_region == KeyboardRegion::Sidebar
                                            && this.sidebar_cursor == Some(ix + 4),
                                        |button| button.border_1().border_color(cx.theme().ring),
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.keyboard_region = KeyboardRegion::Content;
                                            this.open_playlist(playlist.clone(), cx)
                                        },
                                    )),
                                )
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.sidebar_scroll)
                .flex_1()
                .min_h_0(),
            );
        }
        side
    }
    fn track_list(
        &self,
        tracks: &[Track],
        focused: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut list = div().flex().flex_col().gap_1();
        if tracks.is_empty() {
            return list.child(
                div()
                    .py_6()
                    .text_color(cx.theme().muted_foreground)
                    .child("No tracks to show yet"),
            );
        }
        for track in tracks {
            let selected_track = track.clone();
            let artist = track.user.clone();
            let duration = time(track.duration);
            let stats = format!(
                "▶ {}   ♡ {}   ◇ {}   ·   {}",
                count(track.playback_count),
                count(track.likes_count),
                count(track.comment_count),
                duration
            );
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .py_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child({
                        let image_track = track.clone();
                        playback_artwork(
                            SharedString::from(format!("track-image-{}", track.key())),
                            track
                                .artwork_url
                                .as_deref()
                                .or(track.user.avatar_url.as_deref()),
                            &track.title,
                            px(48.),
                            self.track_is_active(track),
                            cx,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.play_from_list(image_track.clone(), cx)
                        }))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                keyboard_left_button(
                                    SharedString::from(format!("track-{}", track.key())),
                                    track.title.clone(),
                                    focused,
                                    cx,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.open_track(selected_track.clone(), cx)
                                    },
                                )),
                            )
                            .child(
                                muted_left_button(
                                    SharedString::from(format!("artist-{}", track.key())),
                                    track.user.username.clone(),
                                    cx,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| this.open_artist(artist.clone(), cx),
                                )),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(stats),
                    ),
            );
        }
        list
    }
    fn render_queue(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.queue.is_empty() {
            return div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("Your queue is empty")
                .into_any_element();
        }
        uniform_list(
            "queue",
            self.queue.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|index| {
                        let track = this.queue[index].clone();
                        let focused = this.keyboard_selection_visible
                            && this.keyboard_region == KeyboardRegion::Queue
                            && this.queue_cursor == Some(index);
                        div().pb_1().child(
                            left_button(
                                SharedString::from(format!("queue-{}", track.key())),
                                track.title.clone(),
                            )
                            .selected(index == this.queue_index || focused)
                            .when(focused, |button| {
                                button.border_1().border_color(cx.theme().ring)
                            })
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.collection_generation += 1;
                                    this.pending_collection = None;
                                    this.queue_index = index;
                                    this.play_order.reset(this.queue.len(), index);
                                    this.play_track(track.clone(), cx);
                                },
                            )),
                        )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.queue_scroll)
        .flex_1()
        .min_h_0()
        .into_any_element()
    }
    fn player_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self
            .selected
            .as_ref()
            .map(|t| t.title.clone())
            .unwrap_or_else(|| "Nothing playing".into());
        let artist = self
            .selected
            .as_ref()
            .map(|t| t.user.username.clone())
            .unwrap_or_else(|| "Choose a track to listen".into());
        div()
            .h_24()
            .border_t_1()
            .border_color(cx.theme().border)
            .px_4()
            .flex()
            .items_center()
            .gap_3()
            .child(
                Button::new("previous")
                    .ghost()
                    .label("⏮")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.shift_queue(false, false, cx);
                    })),
            )
            .child(
                Button::new("play-pause")
                    .primary()
                    .label(if self.player_loading {
                        "…"
                    } else if self.playing {
                        "❚❚"
                    } else {
                        "▶"
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_playback(cx))),
            )
            .child(Button::new("next").ghost().label("⏭").on_click(cx.listener(
                |this, _, _, cx| {
                    this.shift_queue(true, false, cx);
                },
            )))
            .child(
                div().w_48().min_w_0().flex().flex_col().child(title).child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(artist),
                ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(self.waveform(48., false, window, cx))
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(time(Some((self.position * 1000.) as u64)))
                            .child(
                                self.selected
                                    .as_ref()
                                    .map(|t| time(t.duration))
                                    .unwrap_or_else(|| "—".into()),
                            ),
                    ),
            )
            .child(
                div()
                    .w_40()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("Vol"),
                            )
                            .child(div().flex_1().child(
                                Slider::new(&self.volume_slider).accessibility_label("Volume"),
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                Button::new("shuffle")
                                    .ghost()
                                    .accessibility_label(if self.play_order.shuffle {
                                        "Shuffle on"
                                    } else {
                                        "Shuffle off"
                                    })
                                    .tooltip(if self.play_order.shuffle {
                                        "Shuffle on"
                                    } else {
                                        "Shuffle off"
                                    })
                                    .child(
                                        div()
                                            .text_color(if self.play_order.shuffle {
                                                cx.theme().primary
                                            } else {
                                                cx.theme().foreground
                                            })
                                            .child(IconName::Shuffle),
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.play_order
                                            .toggle_shuffle(this.queue.len(), this.queue_index);
                                        cx.notify();
                                    })),
                            )
                            .child({
                                let label = match self.play_order.repeat {
                                    RepeatMode::Off => "Repeat off",
                                    RepeatMode::Queue => "Repeat queue",
                                    RepeatMode::One => "Repeat one",
                                };
                                Button::new("repeat")
                                    .ghost()
                                    .accessibility_label(label)
                                    .tooltip(label)
                                    .child(
                                        div()
                                            .text_color(
                                                if self.play_order.repeat == RepeatMode::Off {
                                                    cx.theme().foreground
                                                } else {
                                                    cx.theme().primary
                                                },
                                            )
                                            .child(if self.play_order.repeat == RepeatMode::One {
                                                IconName::Repeat1
                                            } else {
                                                IconName::Repeat
                                            }),
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.play_order.repeat = this.play_order.repeat.next();
                                        cx.notify();
                                    }))
                            })
                            .child(
                                Button::new("expand-player")
                                    .ghost()
                                    .label("Details")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(track) = this.selected.clone() {
                                            if this.page != Page::Track
                                                || this.viewed_track.as_ref().is_none_or(|viewed| {
                                                    viewed.key() != track.key()
                                                })
                                            {
                                                this.remember(cx);
                                                this.viewed_favorites_generation =
                                                    this.queue_favorites_generation;
                                                this.set_viewed_track(track, cx);
                                            }
                                            this.page = Page::Track;
                                            this.content_scroll.scroll_to(ListOffset::default());
                                            cx.notify();
                                        }
                                    })),
                            ),
                    ),
            )
    }
    fn top_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut account = div()
            .id("account-controls")
            .occlude()
            .w_56()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_2();
        if let Some(user) = &self.user {
            let avatar = match user.avatar_url.as_ref() {
                Some(url) => img(SharedString::from(url.clone()))
                    .size_8()
                    .rounded_full()
                    .into_any_element(),
                None => div()
                    .size_8()
                    .rounded_full()
                    .bg(cx.theme().muted)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(IconName::UserRound)
                    .into_any_element(),
            };
            account = account
                .child(avatar)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(user.username.clone()),
                )
                .child(
                    Button::new("sign-out")
                        .ghost()
                        .icon(IconName::LogOut)
                        .tooltip("Sign out")
                        .accessibility_label("Sign out")
                        .on_click(cx.listener(|this, _, _, cx| {
                            #[cfg(target_os = "macos")]
                            this.sign_out(cx);
                        })),
                );
        } else {
            account = account.child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child("Not signed in"),
            );
        }
        let traffic_light_inset = if cfg!(target_os = "macos") && !window.is_fullscreen() {
            px(80.)
        } else {
            px(0.)
        };
        TitleBar::new()
            .h_12()
            .pl_0()
            .bg(cx.theme().background)
            .border_color(cx.theme().border)
            .child(
                div()
                    .h_full()
                    .flex_1()
                    .min_w_0()
                    .px_4()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(
                        div().w_56().pl(traffic_light_inset).flex_shrink_0().child(
                            div()
                                .id("history-controls")
                                .occlude()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    Button::new("go-back")
                                        .ghost()
                                        .icon(IconName::ChevronLeft)
                                        .tooltip("Back")
                                        .accessibility_label("Back")
                                        .disabled(self.back_stack.is_empty())
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.history_step(true, window, cx)
                                        })),
                                )
                                .child(
                                    Button::new("go-forward")
                                        .ghost()
                                        .icon(IconName::ChevronRight)
                                        .tooltip("Forward")
                                        .accessibility_label("Forward")
                                        .disabled(self.forward_stack.is_empty())
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.history_step(false, window, cx)
                                        })),
                                ),
                        ),
                    )
                    .child(
                        div().flex_1().min_w_0().flex().justify_center().child(
                            div()
                                .id("global-search")
                                .occlude()
                                .w_96()
                                .max_w_full()
                                .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                                    if this
                                        .search_input
                                        .read(cx)
                                        .focus_handle(cx)
                                        .is_focused(window)
                                    {
                                        this.keyboard_focus.focus(window, cx);
                                    }
                                }))
                                .child(Input::new(&self.search_input)),
                        ),
                    )
                    .child(account),
            )
    }
    fn content(&self, cx: &mut Context<Self>) -> AnyElement {
        list(
            self.content_scroll.clone(),
            cx.processor(|this, index, window, cx| this.content_item(index, window, cx)),
        )
        .flex_1()
        .min_w_0()
        .h_full()
        .into_any_element()
    }

    fn content_item(&self, index: usize, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if index == 0 {
            return self.content_header(window, cx);
        }
        let Some(row) = self.content_rows.get(index - 1).copied() else {
            return div().into_any_element();
        };
        let focused = self.keyboard_selection_visible
            && self.keyboard_region == KeyboardRegion::Content
            && self.content_cursor == Some(index - 1);
        let item = match row {
            ContentRow::Track(ix) => self
                .track_list(&self.tracks[ix..=ix], focused, cx)
                .into_any_element(),
            ContentRow::Playlist(source, ix) => {
                let playlist = match source {
                    PlaylistSource::Library => &self.playlists[ix],
                    PlaylistSource::Search => &self.search_playlists[ix],
                    PlaylistSource::Artist => &self.artist_playlists[ix],
                };
                self.playlist_buttons(std::slice::from_ref(playlist), focused, cx)
            }
            ContentRow::Artist(following, ix) => {
                let (user, namespace) = if following {
                    (&self.following[ix], "following")
                } else {
                    (&self.search_users[ix], "search-artist")
                };
                self.artist_list(std::slice::from_ref(user), namespace, focused, cx)
            }
            ContentRow::Comment(ix) => div()
                .py_3()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(self.comment_row(&self.viewed_comments[ix], ix, "detail", cx))
                .into_any_element(),
        };
        div().w_full().px_8().child(item).into_any_element()
    }

    fn content_header(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let mut content = div()
            .w_full()
            .px_8()
            .pt_8()
            .pb_5()
            .flex()
            .flex_col()
            .gap_5();
        if let Some(status) = &self.status {
            content = content.child(
                div()
                    .p_3()
                    .rounded_md()
                    .bg(cx.theme().muted)
                    .child(status.clone()),
            );
        }
        match &self.page {
            Page::Home => {
                content = content.child(div().text_sm().text_color(cx.theme().muted_foreground).child("YOUR MUSIC, ALL IN ONE PLACE"))
                    .child(div().text_3xl().font_bold().child("Home"))
                    .child(div().text_color(cx.theme().muted_foreground).child("Discover tracks, keep up with artists and listen to your SoundCloud library."));
                if let Some(user) = &self.user {
                    content = content
                        .child(
                            div()
                                .pt_6()
                                .text_xl()
                                .font_semibold()
                                .child(format!("Good to see you, {}", user.username)),
                        )
                        .child(
                            div()
                                .text_color(cx.theme().muted_foreground)
                                .child("Search for a track or open a playlist to get started."),
                        )
                        .child(
                            div()
                                .pt_4()
                                .text_xl()
                                .font_semibold()
                                .child("From your feed"),
                        );
                } else {
                    #[cfg(target_os = "macos")]
                    if let Some(login) = &self.login {
                        content = content
                            .child(
                                div()
                                    .text_lg()
                                    .font_semibold()
                                    .child("Sign in to SoundCloud"),
                            )
                            .child(div().flex_1().min_h_96().child(login.view.clone()))
                            .child(
                                Button::new("cancel-login")
                                    .ghost()
                                    .label("Cancel")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.login = None;
                                        cx.notify();
                                    })),
                            );
                    } else {
                        content = content.child(div().mt_6().p_6().rounded_lg().bg(cx.theme().muted).flex().flex_col().gap_3()
                            .child(div().text_xl().font_semibold().child("Connect to SoundCloud"))
                            .child("Sign in securely in the SoundCloud window to access your music.")
                            .child(Button::new("connect").primary().label(if self.loading { "Connecting…" } else { "Sign in with SoundCloud" }).on_click(cx.listener(|this, _, window, cx| this.start_login(window, cx)))));
                    }
                    #[cfg(not(target_os = "macos"))]
                    {
                        content = content.child("SoundCloud sign-in currently requires macOS.");
                    }
                }
            }
            Page::Feed => {
                content = content.child(div().text_3xl().font_bold().child("Feed"));
            }
            Page::Search => {
                content = content
                    .child(div().text_3xl().font_bold().child("Search"))
                    .child({
                        let mut tabs = div().flex().gap_2();
                        for tab in ["Tracks", "Artists", "Playlists"] {
                            tabs = tabs.child(
                                Button::new(SharedString::from(format!("search-tab-{tab}")))
                                    .ghost()
                                    .label(tab)
                                    .selected(self.search_tab == tab)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if this.search_tab != tab {
                                            this.remember(cx);
                                        }
                                        this.search_tab = tab;
                                        this.search(cx);
                                    })),
                            );
                        }
                        tabs
                    })
                    .child(div().text_lg().font_semibold().child(self.title.clone()));
            }
            Page::Library => {
                content = content.child(div().text_3xl().font_bold().child("Library"));
                let mut tabs = div()
                    .flex()
                    .gap_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .pb_3();
                for tab in [
                    "Favorites",
                    "Playlists",
                    "Albums",
                    "Stations",
                    "Following",
                    "History",
                ] {
                    tabs = tabs.child(
                        Button::new(tab)
                            .ghost()
                            .label(tab)
                            .selected(self.library_tab == tab)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_library_tab(tab, cx);
                            })),
                    );
                }
                content = content.child(tabs);
            }
            Page::Playlist(_) => {
                content = content
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("PLAYLIST"),
                    )
                    .child(div().text_3xl().font_bold().child(self.title.clone()));
            }
            Page::Artist(user) => {
                let avatar = match &user.avatar_url {
                    Some(url) => img(SharedString::from(url.clone()))
                        .size_24()
                        .flex_shrink_0()
                        .rounded_full()
                        .into_any_element(),
                    None => div()
                        .size_24()
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(cx.theme().muted)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(IconName::UserRound)
                        .into_any_element(),
                };
                content = content.child(
                    div().flex().items_start().gap_5().child(avatar).child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h_24()
                            .flex()
                            .flex_col()
                            .child(div().text_3xl().font_bold().child(user.username.clone()))
                            .child(div().flex_1())
                            .child(div().text_color(cx.theme().muted_foreground).child(format!(
                                "{} followers  ·  {} following  ·  {} tracks",
                                count(user.followers_count),
                                count(user.followings_count),
                                count(user.track_count)
                            ))),
                    ),
                );
                let mut tabs = div()
                    .flex()
                    .gap_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .pb_3();
                for tab in [
                    "All",
                    "Popular tracks",
                    "Tracks",
                    "Albums",
                    "Playlists",
                    "Reposts",
                ] {
                    tabs = tabs.child(
                        Button::new(SharedString::from(format!("artist-tab-{tab}")))
                            .ghost()
                            .label(tab)
                            .selected(self.artist_tab == tab)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.artist_tab != tab {
                                    this.remember(cx);
                                }
                                this.select_artist_tab(tab, cx);
                            })),
                    );
                }
                content = content.child(tabs);
            }
            Page::Track => {
                if let Some(track) = &self.viewed_track {
                    let artist = track.user.clone();
                    let artwork_track = track.clone();
                    let artwork = playback_artwork(
                        "detail-artwork",
                        track
                            .artwork_url
                            .as_deref()
                            .or(track.user.avatar_url.as_deref()),
                        &track.title,
                        px(160.),
                        self.track_is_active(track),
                        cx,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.play_from_list(artwork_track.clone(), cx);
                    }));
                    let stats = format!(
                        "{} plays  ·  {} likes  ·  {} reposts  ·  {} comments  ·  {}",
                        count(track.playback_count),
                        count(track.likes_count),
                        count(track.reposts_count),
                        count(track.comment_count),
                        track.genre.as_deref().unwrap_or("Music")
                    );
                    content = content
                        .child(
                            div().flex().gap_5().items_start().child(artwork).child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .h_40()
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .child(
                                        div()
                                            .px_2p5()
                                            .text_3xl()
                                            .font_bold()
                                            .child(track.title.clone()),
                                    )
                                    .child(
                                        muted_left_button(
                                            "track-artist",
                                            track.user.username.clone(),
                                            cx,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.open_artist(artist.clone(), cx)
                                            }),
                                        ),
                                    )
                                    .child(div().flex_1())
                                    .child(
                                        div()
                                            .text_sm()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(stats),
                                    ),
                            ),
                        )
                        .child(self.waveform(96., true, window, cx))
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(time(Some(if self.track_is_selected(track) {
                                    (self.position * 1000.) as u64
                                } else {
                                    0
                                })))
                                .child(time(track.duration)),
                        );
                    if let Some(description) = &track.description
                        && !description.is_empty()
                    {
                        content = content.child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(description.clone()),
                        );
                    }
                    content =
                        content.child(div().pt_4().text_xl().font_semibold().child("Comments"));
                    if self.viewed_comments.is_empty() {
                        content =
                            content.child(div().text_color(cx.theme().muted_foreground).child(
                                if self.view_loading {
                                    "Loading comments…"
                                } else {
                                    "No comments to show"
                                },
                            ));
                    }
                }
            }
        }
        if self.content_rows.is_empty()
            && (matches!(
                self.page,
                Page::Feed | Page::Search | Page::Library | Page::Playlist(_) | Page::Artist(_)
            ) || (self.page == Page::Home && self.user.is_some()))
        {
            content = content.child(div().text_color(cx.theme().muted_foreground).child(
                if self.loading {
                    "Loading…"
                } else {
                    "Nothing here yet"
                },
            ));
        }
        content.into_any_element()
    }
}
impl Render for SoundCumulus {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("keyboard-root")
            .size_full()
            .key_context(if self.keyboard_focus.is_focused(window) {
                "SoundCumulus ListNavigation"
            } else {
                "SoundCumulus"
            })
            .track_focus(&self.keyboard_focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.keyboard_selection_visible {
                        this.hide_keyboard_selection();
                        cx.notify();
                    }
                }),
            )
            .on_action(cx.listener(|this, _: &TogglePlayback, _, cx| this.toggle_playback(cx)))
            .on_action(cx.listener(|this, _: &MoveSelectionUp, window, cx| {
                this.move_keyboard_selection(false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &MoveSelectionDown, window, cx| {
                this.move_keyboard_selection(true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ActivateSelection, window, cx| {
                this.activate_keyboard_selection(false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &PlaySelection, window, cx| {
                this.activate_keyboard_selection(true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &PreviousTrack, _, cx| {
                this.shift_queue(false, false, cx);
            }))
            .on_action(cx.listener(|this, _: &NextTrack, _, cx| {
                this.shift_queue(true, false, cx);
            }))
            .on_action(
                cx.listener(|this, _: &PreviousTab, _, cx| {
                    this.change_tab_from_keyboard(false, cx)
                }),
            )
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
                this.hide_keyboard_selection();
                this.keyboard_region = KeyboardRegion::Sidebar;
                this.keyboard_selection_visible = true;
                this.sidebar_cursor = Some(
                    this.sidebar_cursor
                        .unwrap_or(0)
                        .min(3 + this.playlists.len()),
                );
                this.keyboard_focus.focus(window, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &FocusContent, window, cx| {
                this.hide_keyboard_selection();
                this.keyboard_region = KeyboardRegion::Content;
                this.keyboard_selection_visible = true;
                if this.page != Page::Track && !this.content_rows.is_empty() {
                    let index = this
                        .content_cursor
                        .unwrap_or(0)
                        .min(this.content_rows.len() - 1);
                    this.content_cursor = Some(index);
                    this.content_scroll.scroll_to_reveal_item(index + 1);
                }
                this.invalidate_content_selection();
                this.keyboard_focus.focus(window, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &FocusQueue, window, cx| {
                this.hide_keyboard_selection();
                this.keyboard_region = KeyboardRegion::Queue;
                this.keyboard_selection_visible = true;
                this.queue_cursor = (!this.queue.is_empty())
                    .then_some(this.queue_index.min(this.queue.len().saturating_sub(1)));
                if let Some(index) = this.queue_cursor {
                    this.queue_scroll
                        .scroll_to_item(index, ScrollStrategy::Nearest);
                }
                this.keyboard_focus.focus(window, cx);
                cx.notify();
            }))
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.top_bar(window, cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("keyboard-sidebar")
                            .h_full()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.hide_keyboard_selection();
                                    this.keyboard_region = KeyboardRegion::Sidebar;
                                    cx.notify();
                                }),
                            )
                            .child(self.sidebar(cx)),
                    )
                    .child(
                        div()
                            .id("keyboard-content")
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.hide_keyboard_selection();
                                    this.keyboard_region = KeyboardRegion::Content;
                                    cx.notify();
                                }),
                            )
                            .child(self.content(cx)),
                    )
                    .child(
                        div()
                            .id("keyboard-queue")
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.hide_keyboard_selection();
                                    this.keyboard_region = KeyboardRegion::Queue;
                                    cx.notify();
                                }),
                            )
                            .w_64()
                            .h_full()
                            .flex_shrink_0()
                            .border_l_1()
                            .border_color(cx.theme().border)
                            .p_5()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(div().text_lg().font_semibold().child("Current playlist"))
                            .child(self.render_queue(cx)),
                    ),
            )
            .child(self.player_bar(window, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{ContentRevision, ContentRow, Page, advance_selection, update_content_list};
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
        new_request.request_generation += 1;
        update_content_list(&state, Some(&appended), &new_request, &more, &original);
        assert_eq!(state.item_count(), 151);
        assert_eq!(state.logical_scroll_top().item_ix, 0);
    }
}
