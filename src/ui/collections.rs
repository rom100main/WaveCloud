use super::SoundCumulus;
use super::components::{
    artwork_button, count, keyboard_left_button, left_button, muted_left_button, playback_artwork,
    time,
};
use crate::api::{Playlist, Track, User};
use gpui_kit::component::ActiveTheme;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

impl SoundCumulus {
    pub(super) fn playlist_buttons(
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

    pub(super) fn artist_list(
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

    pub(super) fn track_list(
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
}
