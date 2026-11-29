use crate::api::{self, Comment, Playlist, Track, User};
use gpui_kit::base::{Selectable, StyledExt};
use gpui_kit::component::{
    ActiveTheme,
    button::{Button, ButtonVariants},
    input::{Input, InputState},
};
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
    library_tab: &'static str,
    artist_tab: &'static str,
    token_input: Entity<InputState>,
    search_input: Entity<InputState>,
    token: String,
    user: Option<User>,
    playlists: Vec<Playlist>,
    tracks: Vec<Track>,
    selected: Option<Track>,
    comments: Vec<Comment>,
    title: String,
    status: Option<String>,
    loading: bool,
    request_generation: u64,
}

impl SoundCumulus {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            page: Page::Home,
            library_tab: "Favorites",
            artist_tab: "All",
            token_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("SoundCloud OAuth access token")
                    .masked(true)
            }),
            search_input: cx.new(|cx| {
                InputState::new(window, cx).placeholder("Search for artists, tracks and more")
            }),
            token: String::new(),
            user: None,
            playlists: Vec::new(),
            tracks: Vec::new(),
            selected: None,
            comments: Vec::new(),
            title: String::new(),
            status: None,
            loading: false,
            request_generation: 0,
        }
    }
    fn connect(&mut self, cx: &mut Context<Self>) {
        let token = self.token_input.read(cx).value().trim().to_string();
        if token.is_empty() {
            self.status = Some("Enter an OAuth access token to connect.".into());
            cx.notify();
            return;
        }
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
                        this.playlists = playlists;
                        this.status = None;
                    }
                    Err(error) => this.status = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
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
                    Ok(tracks) => this.tracks = tracks,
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
        self.load_tracks(
            format!("Results for ‘{query}’"),
            move |token| api::search(&token, &query),
            cx,
        );
    }
    fn open_playlist(&mut self, playlist: Playlist, cx: &mut Context<Self>) {
        self.page = Page::Playlist(playlist.key());
        self.load_tracks(
            playlist.title.clone(),
            move |token| api::playlist(&token, &playlist.key()).map(|p| p.tracks),
            cx,
        );
    }
    fn open_artist(&mut self, user: User, cx: &mut Context<Self>) {
        self.page = Page::Artist(user.clone());
        self.artist_tab = "All";
        self.load_tracks(
            user.username.clone(),
            move |token| api::artist_tracks(&token, &user.key()),
            cx,
        );
    }
    fn open_track(&mut self, track: Track, cx: &mut Context<Self>) {
        self.selected = Some(track.clone());
        self.page = Page::Track;
        self.comments.clear();
        self.status = None;
        let token = self.token.clone();
        let track_key = track.key();
        let expected_key = track_key.clone();
        let task = cx.background_spawn(async move { api::comments(&token, &track_key) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            _ = this.update(cx, |this, cx| {
                if this.selected.as_ref().map(Track::key).as_deref() != Some(expected_key.as_str())
                {
                    return;
                }
                match result {
                    Ok(comments) => this.comments = comments,
                    Err(error) => this.status = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn nav_button(&self, label: &'static str, page: Page, cx: &mut Context<Self>) -> Button {
        let selected = self.page == page;
        Button::new(label)
            .ghost()
            .label(label)
            .selected(selected)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.page = page.clone();
                this.status = None;
                this.request_generation += 1;
                this.loading = false;
                if page == Page::Feed {
                    this.load_tracks("Feed".into(), |token| api::feed(&token), cx);
                }
                if page == Page::Library && this.library_tab == "Favorites" {
                    this.load_tracks("Favorites".into(), |token| api::favorites(&token), cx);
                }
                cx.notify();
            }))
    }
    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut side = div()
            .w_56()
            .h_full()
            .flex_shrink_0()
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
                Button::new(SharedString::from(format!("playlist-{}", playlist.key())))
                    .ghost()
                    .label(playlist.title.clone())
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
                    .child(
                        div()
                            .size_12()
                            .rounded_md()
                            .bg(cx.theme().muted)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(cx.theme().muted_foreground)
                            .child("♫"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                Button::new(SharedString::from(format!("track-{}", track.key())))
                                    .ghost()
                                    .label(track.title.clone())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_track(selected_track.clone(), cx)
                                    })),
                            )
                            .child(
                                Button::new(SharedString::from(format!("artist-{}", track.key())))
                                    .ghost()
                                    .label(track.user.username.clone())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_artist(artist.clone(), cx)
                                    })),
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
    fn content(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut content = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .id("main-content")
            .overflow_y_scroll()
            .p_8()
            .flex()
            .flex_col()
            .gap_5();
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
                        );
                } else {
                    content = content.child(div().mt_6().p_6().rounded_lg().bg(cx.theme().muted).flex().flex_col().gap_3()
                        .child(div().text_xl().font_semibold().child("Connect to SoundCloud"))
                        .child("Enter an OAuth access token from a registered SoundCloud application to access your library.")
                        .child(Input::new(&self.token_input))
                        .child(Button::new("connect").primary().label("Connect account").on_click(cx.listener(|this, _, _, cx| this.connect(cx)))));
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
                    .child(div().text_lg().font_semibold().child(self.title.clone()))
                    .child(self.track_list(cx));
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
                                        |token| api::favorites(&token),
                                        cx,
                                    );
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
                } else if self.library_tab == "Playlists" {
                    for playlist in &self.playlists {
                        let playlist = playlist.clone();
                        content = content.child(
                            Button::new(SharedString::from(format!(
                                "library-playlist-{}",
                                playlist.key()
                            )))
                            .outline()
                            .label(format!(
                                "{}  ·  {} tracks",
                                playlist.title,
                                count(playlist.track_count)
                            ))
                            .on_click(cx.listener(
                                move |this, _, _, cx| this.open_playlist(playlist.clone(), cx),
                            )),
                        );
                    }
                    if self.playlists.is_empty() {
                        content = content.child("No playlists to show yet");
                    }
                } else {
                    content = content.child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("{} is not available yet", self.library_tab)),
                    );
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
                    .child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("{} followers", count(user.followers_count))),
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
                                this.artist_tab = tab;
                                cx.notify();
                            })),
                    );
                }
                content = content.child(tabs);
                if ["All", "Tracks"].contains(&self.artist_tab) {
                    content = content.child(self.track_list(cx));
                } else {
                    content = content.child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("{} is not available yet", self.artist_tab)),
                    );
                }
            }
            Page::Track => {
                if let Some(track) = &self.selected {
                    let artist = track.user.clone();
                    content = content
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
                                    "{} plays  ·  {} likes  ·  {} comments  ·  {}",
                                    count(track.playback_count),
                                    count(track.likes_count),
                                    count(track.comment_count),
                                    track.genre.as_deref().unwrap_or("Music")
                                )),
                        )
                        .child(
                            div()
                                .h_24()
                                .w_full()
                                .rounded_md()
                                .bg(cx.theme().muted)
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_color(cx.theme().muted_foreground)
                                .child("Waveform unavailable"),
                        )
                        .child(div().pt_4().text_xl().font_semibold().child("Comments"));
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
                                .child(div().font_semibold().child(format!(
                                    "{}  ·  {}",
                                    comment.user.username,
                                    time(comment.timestamp)
                                )))
                                .child(comment.body.clone()),
                        );
                    }
                }
            }
        }
        if let Some(status) = &self.status {
            content = content.child(
                div()
                    .p_3()
                    .rounded_md()
                    .bg(cx.theme().muted)
                    .child(status.clone()),
            );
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
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("Your queue is empty"),
                            ),
                    ),
            )
            .child(
                div()
                    .h_20()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .px_6()
                    .flex()
                    .items_center()
                    .gap_5()
                    .child(
                        div()
                            .text_2xl()
                            .text_color(cx.theme().muted_foreground)
                            .child("▷"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                self.selected
                                    .as_ref()
                                    .map(|t| t.title.clone())
                                    .unwrap_or_else(|| "Nothing selected".into()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(
                                        self.selected
                                            .as_ref()
                                            .map(|t| t.user.username.clone())
                                            .unwrap_or_else(|| {
                                                "Choose a track to see its details".into()
                                            }),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("Playback is not available yet"),
                    ),
            )
    }
}
