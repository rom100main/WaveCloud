//! Media list row builders for tracks, playlists, and artists.
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, Context, IntoElement, ParentElement, SharedString, Styled, div, rems,
};

use super::WorkspaceView;
use super::buttons::{
    artwork_button, count, keyboard_left_button, muted_left_button, playback_artwork, time,
};
use crate::soundcloud::{Playlist, Track, User};

fn playlist_artwork_url(playlist: &Playlist) -> Option<&str> {
    playlist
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
        })
}

pub(super) fn media_row(
    leading: impl IntoElement,
    middle: impl IntoElement,
    trailing: String,
    cx: &App,
) -> AnyElement {
    h_flex()
        .gap_3()
        .py_2()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(leading)
        .child(div().flex_1().min_w_0().child(middle))
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(trailing),
        )
        .into_any_element()
}

impl WorkspaceView {
    pub(super) fn playlist_row(
        &self,
        playlist: &Playlist,
        focused: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let playlist_id = playlist.id.clone();
        let title_playlist = playlist.clone();
        let creator = playlist.user.clone();
        let active = self.playback.read(cx).is_collection_active(&playlist_id);
        let artwork = playback_artwork(
            SharedString::from(format!("collection-image-{playlist_id}")),
            playlist_artwork_url(playlist),
            &playlist.title,
            rems(3.),
            active,
            cx,
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            let id = playlist_id.clone();
            this.playback
                .update(cx, |playback, cx| playback.toggle_playlist(&id, cx));
        }));
        let middle = v_flex()
            .child(
                keyboard_left_button(
                    SharedString::from(format!("collection-{}", playlist.id)),
                    playlist.title.clone(),
                    focused,
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_playlist(title_playlist.clone(), cx);
                })),
            )
            .when_some(creator, |row, creator| {
                row.child(
                    muted_left_button(
                        SharedString::from(format!("collection-creator-{}", playlist.id)),
                        creator.username.clone(),
                        cx,
                    )
                    .text_sm()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_artist(creator.clone(), cx);
                    })),
                )
            });
        media_row(
            artwork,
            middle,
            format!("{} tracks", count(playlist.track_count)),
            cx,
        )
    }

    pub(super) fn artist_row(
        user: &User,
        namespace: &'static str,
        focused: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let image_user = user.clone();
        let title_user = user.clone();
        let artwork = artwork_button(
            SharedString::from(format!("{namespace}-image-{}", user.id)),
            user.avatar_url.as_deref(),
            format!("Open {}", user.username),
            cx,
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            this.open_artist(image_user.clone(), cx);
        }));
        let title = keyboard_left_button(
            SharedString::from(format!("{namespace}-{}", user.id)),
            user.username.clone(),
            focused,
            cx,
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            this.open_artist(title_user.clone(), cx);
        }));
        media_row(
            artwork,
            title,
            format!("{} followers", count(user.followers_count)),
            cx,
        )
    }

    pub(super) fn track_row(&self, track: &Track, focused: bool, cx: &Context<Self>) -> AnyElement {
        let image_track = track.clone();
        let selected_track = track.clone();
        let artist = track.user.clone();
        let stats = format!(
            "▶ {}   ♡ {}   ◇ {}   ·   {}",
            count(track.playback_count),
            count(track.likes_count),
            count(track.comment_count),
            time(track.duration)
        );
        let active = self.playback.read(cx).is_track_active(&track.id);
        let artwork = playback_artwork(
            SharedString::from(format!("track-image-{}", track.id)),
            track
                .artwork_url
                .as_deref()
                .or(track.user.avatar_url.as_deref()),
            &track.title,
            rems(3.),
            active,
            cx,
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            this.play_track_from_browse(image_track.clone(), cx);
        }));
        let middle = v_flex()
            .child(
                keyboard_left_button(
                    SharedString::from(format!("track-{}", track.id)),
                    track.title.clone(),
                    focused,
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_track(selected_track.clone(), cx);
                })),
            )
            .child(
                muted_left_button(
                    SharedString::from(format!("artist-{}", track.id)),
                    track.user.username.clone(),
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_artist(artist.clone(), cx);
                })),
            );
        media_row(artwork, middle, stats, cx)
    }
}
