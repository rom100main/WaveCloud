use super::components::{count, muted_left_button, playback_artwork, time};
use super::{ContentRow, KeyboardRegion, Page, PlaylistSource, SoundCumulus};
use gpui_kit::assets::IconName;
use gpui_kit::base::{Selectable, StyledExt};
use gpui_kit::component::{ActiveTheme, button::Button, button::ButtonVariants};
use gpui_kit::*;

impl SoundCumulus {
    pub(super) fn content(&self, cx: &mut Context<Self>) -> AnyElement {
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
