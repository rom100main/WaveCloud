use crate::api::{self, Comment, Playlist, Track, User};
#[cfg(target_os = "macos")]
use crate::login::LoginView;
#[cfg(target_os = "macos")]
use crate::player::Player;
#[cfg(target_os = "macos")]
use futures::StreamExt;
use gpui_kit::base::{Selectable, StyledExt};
use gpui_kit::component::{
    ActiveTheme,
    button::{Button, ButtonVariants},
    input::{Input, InputEvent, InputState},
    slider::{Slider, SliderEvent, SliderState},
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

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

pub struct SoundCumulus {
    page: Page,
    content_scroll: ScrollHandle,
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
    queue: Vec<Track>,
    session_history: Vec<Track>,
    queue_index: usize,
    waveform: Vec<u32>,
    playing: bool,
    position: f64,
    player_loading: bool,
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
        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search for artists, tracks and more")
        });
        let search_subscription =
            cx.subscribe_in(&search_input, window, |this, _, event, _, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.search(cx);
                }
            });
        let seek_slider = cx.new(|_| SliderState::new().min(0.).max(1.).step(0.001));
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
        let subscription = cx.subscribe_in(&seek_slider, window, |this, _, event, _, cx| {
            if let SliderEvent::Change(value) = event
                && let Some(duration) = this.selected.as_ref().and_then(|track| track.duration)
            {
                let position = f64::from(value.end()) * duration as f64 / 1000.;
                #[cfg(target_os = "macos")]
                this.player.seek(position);
                this.position = position;
                cx.notify();
            }
        });
        Self {
            seek_slider,
            _seek_subscription: subscription,
            volume_slider,
            _volume_subscription: volume_subscription,
            page: Page::Home,
            content_scroll: ScrollHandle::default(),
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
            queue: Vec::new(),
            session_history: Vec::new(),
            queue_index: 0,
            waveform: Vec::new(),
            playing: false,
            position: 0.,
            player_loading: false,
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
        self.playlists.clear();
        self.tracks.clear();
        self.queue.clear();
        self.session_history.clear();
        self.selected = None;
        self.comments.clear();
        self.waveform.clear();
        self.position = 0.;
        self.page = Page::Home;
        self.status = None;
        self.loading = false;
        self.player_loading = false;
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
    fn search(&mut self, cx: &mut Context<Self>) {
        let query = self.search_input.read(cx).value().trim().to_owned();
        if query.is_empty() {
            self.status = Some("Enter a search term.".into());
            cx.notify();
            return;
        }
        self.page = Page::Search;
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
        self.page = Page::Playlist(playlist.key());
        self.content_scroll.set_offset(point(px(0.), px(0.)));
        self.load_tracks(
            playlist.title.clone(),
            move |token| api::playlist(&token, &playlist.key()).map(|p| p.tracks),
            cx,
        );
    }
    fn open_artist(&mut self, user: User, cx: &mut Context<Self>) {
        self.page = Page::Artist(user.clone());
        self.content_scroll.set_offset(point(px(0.), px(0.)));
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
    fn playlist_buttons(&self, items: &[Playlist], cx: &mut Context<Self>) -> AnyElement {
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
            let playlist = playlist.clone();
            list = list.child(
                Button::new(SharedString::from(format!("collection-{}", playlist.key())))
                    .outline()
                    .label(format!(
                        "{}  ·  {} tracks",
                        playlist.title,
                        count(playlist.track_count)
                    ))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.open_playlist(playlist.clone(), cx)),
                    ),
            );
        }
        list.into_any_element()
    }
    fn open_track(&mut self, track: Track, cx: &mut Context<Self>) {
        self.queue = self.tracks.clone();
        self.queue_index = self
            .queue
            .iter()
            .position(|item| item.key() == track.key())
            .unwrap_or(0);
        if self.queue.is_empty() {
            self.queue.push(track.clone());
        }
        self.page = Page::Track;
        self.content_scroll.set_offset(point(px(0.), px(0.)));
        self.play_track(track, cx);
    }
    fn play_track(&mut self, track: Track, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        self.player.pause();
        self.selected = Some(track.clone());
        self.comments.clear();
        self.waveform.clear();
        self.position = 0.;
        self.playing = false;
        self.player_loading = true;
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
                            this.playing = true;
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
    fn shift_queue(&mut self, forward: bool, cx: &mut Context<Self>) {
        let index = if forward {
            self.queue_index.saturating_add(1)
        } else {
            self.queue_index.saturating_sub(1)
        };
        if let Some(track) = self.queue.get(index).cloned() {
            self.queue_index = index;
            self.play_track(track, cx);
        }
    }
    fn toggle_playback(&mut self, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        if self.selected.is_some() && !self.player_loading {
            if self.playing {
                self.player.pause();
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
                    .timer(std::time::Duration::from_millis(500))
                    .await;
                let alive = this.update_in(cx, |this, window, cx| {
                    #[cfg(target_os = "macos")]
                    if this.playing {
                        if this.player.failed() {
                            this.playing = false;
                            this.status = Some("SoundCloud couldn’t play this track.".into());
                            cx.notify();
                            return;
                        }
                        this.position = this.player.position();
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
                        if let Some(duration) =
                            this.selected.as_ref().and_then(|track| track.duration)
                            && this.position > 1.
                            && this.position >= duration as f64 / 1000. - 0.25
                        {
                            if this.queue_index + 1 < this.queue.len() {
                                this.shift_queue(true, cx);
                            } else {
                                this.playing = false;
                            }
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
    fn waveform(&self, height: f32, cx: &Context<Self>) -> impl IntoElement {
        let max = self.waveform.iter().copied().max().unwrap_or(1).max(1) as f32;
        let progress = self
            .selected
            .as_ref()
            .and_then(|t| t.duration)
            .filter(|d| *d > 0)
            .map(|d| self.position / (d as f64 / 1000.))
            .unwrap_or(0.);
        let mut bars = div()
            .w_full()
            .h(px(height))
            .flex()
            .items_center()
            .gap_0p5()
            .overflow_hidden();
        let count = self.waveform.len().min(120);
        for bar in 0..count {
            let start = bar * self.waveform.len() / count;
            let end = ((bar + 1) * self.waveform.len() / count).max(start + 1);
            let sample = self.waveform[start..end].iter().copied().max().unwrap_or(0);
            let fraction = bar as f64 / count.max(1) as f64;
            let size = ((sample as f32 / max).powf(1.5) * height).max(2.);
            let marker = self
                .selected
                .as_ref()
                .and_then(|track| track.duration)
                .filter(|duration| *duration > 0)
                .is_some_and(|duration| {
                    self.comments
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
            bars = bars.child(div().flex_1().h(px(size)).bg(color).when(marker, |bar| {
                bar.border_t_2().border_color(cx.theme().foreground)
            }));
        }
        bars.flex_shrink_0()
    }
    fn nav_button(&self, label: &'static str, page: Page, cx: &mut Context<Self>) -> Button {
        let selected = self.page == page;
        left_button(label, label)
            .selected(selected)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.page = page.clone();
                this.content_scroll.set_offset(point(px(0.), px(0.)));
                this.status = None;
                this.request_generation += 1;
                this.loading = false;
                if page == Page::Feed || (page == Page::Home && this.user.is_some()) {
                    this.load_tracks("Feed".into(), |token| api::feed(&token), cx);
                }
                if page == Page::Search && !this.search_input.read(cx).value().trim().is_empty() {
                    this.search(cx);
                }
                if page == Page::Library && this.library_tab == "History" {
                    this.load_tracks("History".into(), |token| api::history(&token), cx);
                }
                if page == Page::Library && this.library_tab == "Following" {
                    this.load_following(cx);
                }
                if page == Page::Library && this.library_tab == "Favorites" {
                    let id = this.user.as_ref().map(User::key).unwrap_or_default();
                    this.load_tracks(
                        "Favorites".into(),
                        move |token| api::favorites(&token, &id),
                        cx,
                    );
                }
                cx.notify();
            }))
    }
    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut side = div()
            .w_56()
            .h_full()
            .flex_shrink_0()
            .id("sidebar")
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .bg(cx.theme().sidebar)
            .border_r_1()
            .border_color(cx.theme().border)
            .child(div().text_xl().font_bold().pb_6().child("☁  SoundCumulus"))
            .child(self.nav_button("Home", Page::Home, cx))
            .child(self.nav_button("Feed", Page::Feed, cx))
            .child(self.nav_button("Search", Page::Search, cx))
            .child(self.nav_button("Library", Page::Library, cx))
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
        for playlist in &self.playlists {
            let playlist = playlist.clone();
            side = side.child(
                left_button(
                    SharedString::from(format!("playlist-{}", playlist.key())),
                    playlist.title.clone(),
                )
                .on_click(
                    cx.listener(move |this, _, _, cx| this.open_playlist(playlist.clone(), cx)),
                ),
            );
        }
        side
    }
    fn track_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div().flex().flex_col().gap_1();
        if self.loading {
            return list.child("Loading…");
        }
        if self.tracks.is_empty() {
            return list.child(
                div()
                    .py_6()
                    .text_color(cx.theme().muted_foreground)
                    .child("No tracks to show yet"),
            );
        }
        for track in &self.tracks {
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
                    .child(match &track.artwork_url {
                        Some(url) => img(SharedString::from(url.clone()))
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
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                left_button(
                                    SharedString::from(format!("track-{}", track.key())),
                                    track.title.clone(),
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.open_track(selected_track.clone(), cx)
                                    },
                                )),
                            )
                            .child(
                                left_button(
                                    SharedString::from(format!("artist-{}", track.key())),
                                    track.user.username.clone(),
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
        let mut list = div()
            .id("queue")
            .overflow_y_scroll()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_1();
        if self.queue.is_empty() {
            list = list.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("Your queue is empty"),
            );
        }
        for (index, track) in self.queue.iter().enumerate() {
            let track = track.clone();
            list = list.child(
                left_button(
                    SharedString::from(format!("queue-{}", track.key())),
                    track.title.clone(),
                )
                .selected(index == self.queue_index)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.queue_index = index;
                    this.play_track(track.clone(), cx);
                })),
            );
        }
        list.into_any_element()
    }
    fn player_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
                    .on_click(cx.listener(|this, _, _, cx| this.shift_queue(false, cx))),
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
            .child(
                Button::new("next")
                    .ghost()
                    .label("⏭")
                    .on_click(cx.listener(|this, _, _, cx| this.shift_queue(true, cx))),
            )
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
                    .child(self.waveform(32., cx))
                    .child(
                        Slider::new(&self.seek_slider)
                            .accessibility_label("Seek in track")
                            .disabled(self.selected.is_none()),
                    )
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
                    .w_32()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("Vol"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .child(Slider::new(&self.volume_slider).accessibility_label("Volume")),
                    ),
            )
            .child(
                Button::new("expand-player")
                    .ghost()
                    .label("Details")
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.selected.is_some() {
                            this.page = Page::Track;
                            this.content_scroll.set_offset(point(px(0.), px(0.)));
                            cx.notify();
                        }
                    })),
            )
    }
    fn content(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut content = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .id("main-content")
            .overflow_y_scroll()
            .track_scroll(&self.content_scroll)
            .p_8()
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
                    .child(div().text_3xl().font_bold().child("Welcome to SoundCumulus"))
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
                        .child(Button::new("sign-out").ghost().label("Sign out").on_click(
                            cx.listener(|this, _, _, cx| {
                                #[cfg(target_os = "macos")]
                                this.sign_out(cx);
                            }),
                        ))
                        .child(
                            div()
                                .pt_4()
                                .text_xl()
                                .font_semibold()
                                .child("From your feed"),
                        )
                        .child(self.track_list(cx));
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
                content = content
                    .child(div().text_3xl().font_bold().child("Feed"))
                    .child(self.track_list(cx));
            }
            Page::Search => {
                content = content
                    .child(div().text_3xl().font_bold().child("Search"))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(div().flex_1().child(Input::new(&self.search_input)))
                            .child(
                                Button::new("search-submit")
                                    .primary()
                                    .label("Search")
                                    .on_click(cx.listener(|this, _, _, cx| this.search(cx))),
                            ),
                    )
                    .child({
                        let mut tabs = div().flex().gap_2();
                        for tab in ["Tracks", "Artists", "Playlists"] {
                            tabs = tabs.child(
                                Button::new(SharedString::from(format!("search-tab-{tab}")))
                                    .ghost()
                                    .label(tab)
                                    .selected(self.search_tab == tab)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.search_tab = tab;
                                        this.search(cx);
                                    })),
                            );
                        }
                        tabs
                    })
                    .child(div().text_lg().font_semibold().child(self.title.clone()));
                if self.search_tab == "Tracks" {
                    content = content.child(self.track_list(cx));
                } else if self.search_tab == "Playlists" {
                    content = content.child(self.playlist_buttons(&self.search_playlists, cx));
                } else {
                    if self.search_users.is_empty() {
                        content = content.child(if self.loading {
                            "Loading…"
                        } else {
                            "No artists to show"
                        });
                    }
                    for user in &self.search_users {
                        let user = user.clone();
                        content =
                            content.child(
                                left_button(
                                    SharedString::from(format!("search-user-{}", user.key())),
                                    user.username.clone(),
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| this.open_artist(user.clone(), cx),
                                )),
                            );
                    }
                }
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
                                this.library_tab = tab;
                                this.status = None;
                                this.tracks.clear();
                                this.request_generation += 1;
                                this.loading = false;
                                if tab == "Favorites" {
                                    this.load_tracks(
                                        "Favorites".into(),
                                        {
                                            let id = this
                                                .user
                                                .as_ref()
                                                .map(User::key)
                                                .unwrap_or_default();
                                            move |token| api::favorites(&token, &id)
                                        },
                                        cx,
                                    );
                                }
                                if tab == "Following" {
                                    this.load_following(cx);
                                }
                                if tab == "History" {
                                    this.load_tracks(
                                        "History".into(),
                                        |token| api::history(&token),
                                        cx,
                                    );
                                }
                                cx.notify();
                            })),
                    );
                }
                content = content.child(tabs);
                if ["Favorites", "History"].contains(&self.library_tab) {
                    content = content.child(self.track_list(cx));
                } else if self.library_tab == "Following" {
                    if self.following.is_empty() {
                        content = content.child(if self.loading {
                            "Loading…"
                        } else {
                            "No followed artists to show"
                        });
                    }
                    for user in &self.following {
                        let user = user.clone();
                        content =
                            content.child(
                                left_button(
                                    SharedString::from(format!("following-{}", user.key())),
                                    user.username.clone(),
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| this.open_artist(user.clone(), cx),
                                )),
                            );
                    }
                } else {
                    let list: Vec<_> = self
                        .playlists
                        .iter()
                        .filter(|item| match self.library_tab {
                            "Albums" => item.is_album,
                            "Stations" => item.kind == "system-playlist",
                            _ => !item.is_album && item.kind != "system-playlist",
                        })
                        .cloned()
                        .collect();
                    content = content.child(self.playlist_buttons(&list, cx));
                }
            }
            Page::Playlist(_) => {
                content = content
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("PLAYLIST"),
                    )
                    .child(div().text_3xl().font_bold().child(self.title.clone()))
                    .child(self.track_list(cx));
            }
            Page::Artist(user) => {
                content = content
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("ARTIST"),
                    )
                    .child(div().text_3xl().font_bold().child(user.username.clone()))
                    .child(div().text_color(cx.theme().muted_foreground).child(format!(
                        "{} followers  ·  {} following  ·  {} tracks",
                        count(user.followers_count),
                        count(user.followings_count),
                        count(user.track_count)
                    )));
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
                                this.select_artist_tab(tab, cx);
                            })),
                    );
                }
                content = content.child(tabs);
                if ["Albums", "Playlists"].contains(&self.artist_tab) {
                    let list: Vec<_> = self
                        .artist_playlists
                        .iter()
                        .filter(|item| item.is_album == (self.artist_tab == "Albums"))
                        .cloned()
                        .collect();
                    content = content.child(self.playlist_buttons(&list, cx));
                } else {
                    if ["All", "Reposts"].contains(&self.artist_tab)
                        && !self.artist_playlists.is_empty()
                    {
                        content = content.child(self.playlist_buttons(&self.artist_playlists, cx));
                    }
                    content = content.child(self.track_list(cx));
                }
            }
            Page::Track => {
                if let Some(track) = &self.selected {
                    let artist = track.user.clone();
                    let permalink = track.permalink_url.clone();
                    content = content
                        .when_some(track.artwork_url.clone(), |content, url| {
                            content.child(
                                img(SharedString::from(url))
                                    .size_40()
                                    .flex_shrink_0()
                                    .rounded_md(),
                            )
                        })
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child("NOW SELECTED"),
                        )
                        .child(div().text_3xl().font_bold().child(track.title.clone()))
                        .child(
                            Button::new("track-artist")
                                .ghost()
                                .label(track.user.username.clone())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_artist(artist.clone(), cx)
                                })),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(format!(
                                    "{} plays  ·  {} likes  ·  {} reposts  ·  {} comments  ·  {}",
                                    count(track.playback_count),
                                    count(track.likes_count),
                                    count(track.reposts_count),
                                    count(track.comment_count),
                                    track.genre.as_deref().unwrap_or("Music")
                                )),
                        )
                        .child(self.waveform(96., cx))
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(time(Some((self.position * 1000.) as u64)))
                                .child(time(track.duration)),
                        )
                        .when_some(permalink, |content, url| {
                            content.child(
                                Button::new("view-on-soundcloud")
                                    .ghost()
                                    .label("Open on SoundCloud ↗")
                                    .on_click(move |_, _, cx| cx.open_url(&url)),
                            )
                        });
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
                    if self.comments.is_empty() {
                        content = content.child(
                            div()
                                .text_color(cx.theme().muted_foreground)
                                .child("No comments to show"),
                        );
                    }
                    for comment in &self.comments {
                        content = content.child(
                            div()
                                .py_3()
                                .border_b_1()
                                .border_color(cx.theme().border)
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child({
                                    let timestamp = comment.timestamp;
                                    Button::new(SharedString::from(format!(
                                        "comment-{}-{}-{}",
                                        comment.id.unwrap_or(0),
                                        comment.user.key(),
                                        timestamp.unwrap_or(0)
                                    )))
                                    .ghost()
                                    .justify_start()
                                    .label(format!(
                                        "{}  ·  {}",
                                        comment.user.username,
                                        time(timestamp)
                                    ))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(ms) = timestamp {
                                            #[cfg(target_os = "macos")]
                                            this.player.seek(ms as f64 / 1000.);
                                            this.position = ms as f64 / 1000.;
                                            cx.notify();
                                        }
                                    }))
                                })
                                .child(comment.body.clone()),
                        );
                    }
                }
            }
        }
        content.into_any_element()
    }
}
impl Render for SoundCumulus {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.sidebar(cx))
                    .child(self.content(cx))
                    .child(
                        div()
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
            .child(self.player_bar(cx))
    }
}
