//! Main scrollable content area rendering
//! Home, Feed, Search, Library, Playlist, Artist, and Track Detail views
//! with semantic `gpui-kit` widgets.
use gpui_kit::base::StyledExt;
use gpui_kit::component::{
    ActiveTheme,
    alert::Alert,
    button::{Button, ButtonVariants},
    empty::{Empty, EmptyDescription, EmptyHeader, EmptyTitle},
    h_flex,
    scroll::Scrollbar,
    spinner::Spinner,
    tab::{Tab, TabBar},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, Div, IntoElement, ParentElement, Styled, Window, div, list, rems,
};

use super::buttons::{count, muted_left_button, playback_artwork, user_avatar};
use super::catalog::ContentRow;
use super::keyboard::KeyboardRegion;
use super::waveform::render_comment_row;
use super::{ArtistTab, CommentSurface, LibraryTab, Page, SearchTab, WorkspaceView};
use crate::soundcloud::{Track, User};

trait TabItem: Copy + PartialEq + 'static {
    fn label(self) -> &'static str;
}

impl TabItem for LibraryTab {
    fn label(self) -> &'static str {
        Self::label(self)
    }
}

impl TabItem for SearchTab {
    fn label(self) -> &'static str {
        Self::label(self)
    }
}

impl TabItem for ArtistTab {
    fn label(self) -> &'static str {
        Self::label(self)
    }
}

impl WorkspaceView {
    pub(super) fn content(&self, cx: &Context<Self>) -> AnyElement {
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(
                list(
                    self.content_scroll.clone(),
                    cx.processor(|this, index, window, cx| this.content_item(index, window, cx)),
                )
                .size_full(),
            )
            .child(Scrollbar::vertical(&self.content_scroll))
            .into_any_element()
    }

    fn content_item(&self, index: usize, _window: &Window, cx: &Context<Self>) -> AnyElement {
        let Some(row_index) = index.checked_sub(1) else {
            return self.content_header(cx);
        };
        let Some(row) = self.projection.rows().get(row_index).copied() else {
            return div().into_any_element();
        };
        let focused = self.keyboard.is_focused(KeyboardRegion::Content, row_index);
        let item = match row {
            ContentRow::Track(ix) => self.browse.tracks.get(ix).map_or_else(
                || div().into_any_element(),
                |t| self.track_row(t, focused, cx),
            ),
            ContentRow::Playlist(source, ix) => self.playlist_at(source, ix).map_or_else(
                || div().into_any_element(),
                |p| self.playlist_row(p, focused, cx),
            ),
            ContentRow::Artist(source, ix) => self.artist_at(source, ix).map_or_else(
                || div().into_any_element(),
                |u| Self::artist_row(u, source.namespace(), focused, cx),
            ),
            ContentRow::Comment(ix) => self.browse.viewed_comments.get(ix).map_or_else(
                || div().into_any_element(),
                |comment| {
                    div()
                        .py_3()
                        .border_b_1()
                        .border_color(cx.theme().border)
                        .child(render_comment_row(
                            comment,
                            ix,
                            CommentSurface::Detail,
                            Self::open_artist,
                            |this, timestamp, _, cx| {
                                this.seek_viewed_track_to_ms(timestamp, cx);
                            },
                            cx,
                        ))
                        .into_any_element()
                },
            ),
        };
        div().w_full().px_8().child(item).into_any_element()
    }

    fn tab_bar<T: TabItem>(
        id: &'static str,
        tabs: &'static [T],
        active: T,
        bordered: bool,
        on_select: fn(&mut Self, T, &mut Context<Self>),
        cx: &Context<Self>,
    ) -> Div {
        let selected_index = tabs.iter().position(|&tab| tab == active).unwrap_or(0);
        div()
            .when(bordered, |wrapper| {
                wrapper.border_b_1().border_color(cx.theme().border)
            })
            .child(
                TabBar::new(id)
                    .underline()
                    .selected_index(selected_index)
                    .children(tabs.iter().map(|tab| Tab::new().label(tab.label())))
                    .on_click(cx.listener(move |this, &index, _, cx| {
                        if let Some(&tab) = tabs.get(index) {
                            on_select(this, tab, cx);
                        }
                    })),
            )
    }

    fn home_header(&self, mut content: Div, cx: &Context<Self>) -> Div {
        content = content
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("YOUR MUSIC, ALL IN ONE PLACE"),
            )
            .child(div().text_3xl().font_bold().child("Home"))
            .child(div().text_color(cx.theme().muted_foreground).child(
                "Discover tracks, keep up with artists and listen to your SoundCloud library.",
            ));
        if let Some(user) = &self.auth.user {
            return content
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
        }
        if let Some(login) = &self.auth.login {
            return content
                .child(
                    div()
                        .text_lg()
                        .font_semibold()
                        .child("Sign in to SoundCloud"),
                )
                .child(div().w_full().h(rems(35.)).child(login.view()))
                .child(
                    Button::new("cancel-login")
                        .ghost()
                        .label("Cancel")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.auth.login = None;
                            this.auth.login_task = None;
                            cx.notify();
                        })),
                );
        }
        content.child(
            v_flex()
                .mt_6()
                .p_6()
                .rounded_lg()
                .bg(cx.theme().muted)
                .gap_3()
                .child(
                    div()
                        .text_xl()
                        .font_semibold()
                        .child("Connect to SoundCloud"),
                )
                .child("Sign in securely in the SoundCloud window to access your music.")
                .child(
                    Button::new("connect")
                        .primary()
                        .loading(self.browse.loading)
                        .label(if self.browse.loading {
                            "Connecting…"
                        } else {
                            "Sign in with SoundCloud"
                        })
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.start_login(window, cx);
                        })),
                ),
        )
    }

    fn search_header(&self, content: Div, cx: &Context<Self>) -> Div {
        let tabs = Self::tab_bar(
            "search-tabs",
            SearchTab::ALL,
            self.browse.search_tab,
            false,
            |this, tab, cx| {
                if this.browse.search_tab != tab {
                    this.remember(cx);
                }
                this.browse.search_tab = tab;
                this.search(cx);
            },
            cx,
        );
        content
            .child(div().text_3xl().font_bold().child("Search"))
            .child(tabs)
            .child(
                div()
                    .text_lg()
                    .font_semibold()
                    .child(self.browse.title.clone()),
            )
    }

    fn library_header(&self, content: Div, cx: &Context<Self>) -> Div {
        let tabs = Self::tab_bar(
            "library-tabs",
            LibraryTab::ALL,
            self.browse.library_tab,
            true,
            Self::select_library_tab,
            cx,
        );
        content
            .child(div().text_3xl().font_bold().child("Library"))
            .child(tabs)
    }

    fn artist_header(&self, content: Div, user: &User, cx: &Context<Self>) -> Div {
        let tabs = Self::tab_bar(
            "artist-tabs",
            ArtistTab::ALL,
            self.browse.artist_tab,
            true,
            |this, tab, cx| {
                if this.browse.artist_tab != tab {
                    this.remember(cx);
                }
                this.select_artist_tab(tab, cx);
            },
            cx,
        );
        content
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap_5()
                    .child(user_avatar(
                        user.avatar_url.as_deref(),
                        &user.username,
                        rems(6.),
                    ))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .min_h_24()
                            .child(div().text_3xl().font_bold().child(user.username.clone()))
                            .child(div().flex_1())
                            .child(div().text_color(cx.theme().muted_foreground).child(format!(
                                "{} followers  ·  {} following  ·  {} tracks",
                                count(user.followers_count),
                                count(user.followings_count),
                                count(user.track_count)
                            ))),
                    ),
            )
            .child(tabs)
    }

    fn track_detail_header(&self, mut content: Div, track: &Track, cx: &Context<Self>) -> Div {
        let artist = track.user.clone();
        let artwork_track = track.clone();
        let active = self.playback.read(cx).is_track_active(&track.id);
        let artwork = playback_artwork(
            "detail-artwork",
            track
                .artwork_url
                .as_deref()
                .or(track.user.avatar_url.as_deref()),
            &track.title,
            rems(10.),
            active,
            cx,
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            this.play_track_from_browse(artwork_track.clone(), cx);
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
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .h_40()
                        .gap_2()
                        .child(
                            div()
                                .px_2p5()
                                .text_3xl()
                                .font_bold()
                                .child(track.title.clone()),
                        )
                        .child(
                            muted_left_button("track-artist", track.user.username.clone(), cx)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_artist(artist.clone(), cx);
                                })),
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
            .child(self.detail_waveform.clone());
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
        content = content.child(div().pt_4().text_xl().font_semibold().child("Comments"));
        if self.browse.viewed_comments.is_empty() {
            if self.browse.view_loading {
                content = content.child(
                    h_flex()
                        .gap_2()
                        .text_color(cx.theme().muted_foreground)
                        .child(Spinner::new())
                        .child("Loading comments…"),
                );
            } else {
                content = content.child(
                    Empty::new().header(
                        EmptyHeader::new()
                            .title(EmptyTitle::new().child("No comments yet"))
                            .description(
                                EmptyDescription::new()
                                    .child("Comments for this track will appear here."),
                            ),
                    ),
                );
            }
        }
        content
    }

    fn content_header(&self, cx: &Context<Self>) -> AnyElement {
        let mut content = v_flex().w_full().px_8().pt_8().pb_5().gap_5();
        if let Some(status) = &self.browse.status {
            content = content.child(Alert::error("page-status", status.clone()));
        }
        content = match &self.browse.page {
            Page::Home => self.home_header(content, cx),
            Page::Feed => content.child(div().text_3xl().font_bold().child("Feed")),
            Page::Search => self.search_header(content, cx),
            Page::Library => self.library_header(content, cx),
            Page::Playlist(_) => content
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child("PLAYLIST"),
                )
                .child(
                    div()
                        .text_3xl()
                        .font_bold()
                        .child(self.browse.title.clone()),
                ),
            Page::Artist(user) => self.artist_header(content, user, cx),
            Page::Track(track) => self.track_detail_header(content, track, cx),
        };
        if self.projection.rows().is_empty()
            && (matches!(
                self.browse.page,
                Page::Feed | Page::Search | Page::Library | Page::Playlist(_) | Page::Artist(_)
            ) || (self.browse.page == Page::Home && self.auth.user.is_some()))
        {
            if self.browse.loading {
                content = content.child(
                    h_flex()
                        .gap_2()
                        .text_color(cx.theme().muted_foreground)
                        .child(Spinner::new())
                        .child("Loading…"),
                );
            } else {
                content = content.child(
                    Empty::new().header(
                        EmptyHeader::new()
                            .title(EmptyTitle::new().child("Nothing here yet"))
                            .description(
                                EmptyDescription::new()
                                    .child("Try another tab or search for a track."),
                            ),
                    ),
                );
            }
        }
        content.into_any_element()
    }
}
