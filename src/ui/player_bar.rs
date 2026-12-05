//! Self-contained bottom `PlayerBarView` entity subscribing to
//! `PlaybackController` so 10 Hz playback ticks redraw only the player bar.
use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable;
use gpui_kit::component::{
    ActiveTheme,
    button::Button,
    button::ButtonVariants,
    h_flex,
    slider::{Slider, SliderEvent, SliderState},
    v_flex,
};
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, EventEmitter, FocusHandle, IntoElement,
    ParentElement, Render, Styled, Subscription, Window, div, rems,
};

use super::buttons::icon_button;
use super::playback::{
    PlaybackController, PlaybackEvent, clamped_ratio_f32, ms_to_seconds, seconds_to_ms,
};
use super::waveform::{WaveformSliderProps, render_active_comment_popup, render_waveform_slider};
use crate::audio::RepeatMode;
use crate::soundcloud::User;

/// Events emitted by [`PlayerBarView`] to the parent [`super::WorkspaceView`].
#[derive(Clone, Debug)]
pub enum PlayerBarEvent {
    OpenDetails,
    OpenArtist(User),
}

/// Bottom playback bar entity owning its seek/volume sliders and focus handle.
pub struct PlayerBarView {
    playback: Entity<PlaybackController>,
    seek_slider: Entity<SliderState>,
    volume_slider: Entity<SliderState>,
    seek_focus: FocusHandle,
    last_slider_ratio: f32,
    syncing_slider: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PlayerBarEvent> for PlayerBarView {}

impl PlayerBarView {
    #[must_use]
    pub fn new(
        playback: Entity<PlaybackController>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let seek_slider = cx.new(|_| SliderState::new().min(0.).max(1.).step(0.001));
        let initial_volume = playback.read(cx).volume();
        let volume_slider = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(1.)
                .step(0.01)
                .default_value(initial_volume)
        });
        let seek_focus = cx.focus_handle().tab_stop(true);

        let playback_sub = cx.subscribe_in(
            &playback,
            window,
            |this, playback, event, window, cx| match event {
                PlaybackEvent::PositionTick
                | PlaybackEvent::TrackChanged
                | PlaybackEvent::StateChanged => {
                    let ratio = Self::playback_ratio(playback.read(cx));
                    this.sync_slider_ratio(ratio, window, cx);
                    cx.notify();
                }
                PlaybackEvent::QueueChanged => cx.notify(),
                PlaybackEvent::Error(_) => {}
            },
        );

        let seek_sub = cx.subscribe_in(&seek_slider, window, |this, _, event, _, cx| {
            if this.syncing_slider {
                return;
            }
            if let SliderEvent::Change(value) = event {
                let ratio = value.end();
                this.last_slider_ratio = ratio;
                this.playback
                    .update(cx, |playback, cx| playback.seek_fraction(ratio, cx));
            }
        });

        let volume_sub = cx.subscribe_in(&volume_slider, window, |this, _, event, _, cx| {
            if let SliderEvent::Change(value) = event {
                this.playback
                    .update(cx, |playback, cx| playback.set_volume(value.end(), cx));
            }
        });

        Self {
            playback,
            seek_slider,
            volume_slider,
            seek_focus,
            last_slider_ratio: 0.,
            syncing_slider: false,
            _subscriptions: vec![playback_sub, seek_sub, volume_sub],
        }
    }

    fn playback_ratio(playback: &PlaybackController) -> f32 {
        playback
            .selected()
            .and_then(|t| t.duration)
            .filter(|&d| d > 0)
            .map_or(0., |d| {
                clamped_ratio_f32(playback.position().as_secs_f64(), ms_to_seconds(d))
            })
    }

    fn sync_slider_ratio(&mut self, ratio: f32, window: &mut Window, cx: &mut Context<Self>) {
        if (self.last_slider_ratio - ratio).abs() > 0.001 {
            self.last_slider_ratio = ratio;
            self.syncing_slider = true;
            self.seek_slider
                .update(cx, |slider, cx| slider.set_value(ratio, window, cx));
            self.syncing_slider = false;
        }
    }

    fn right_controls(&self, playback: &PlaybackController, cx: &Context<Self>) -> AnyElement {
        let has_track = playback.selected().is_some();
        let shuffle_on = playback.is_shuffle();
        let repeat_mode = playback.repeat_mode();
        let shuffle_label = if shuffle_on {
            "Shuffle on"
        } else {
            "Shuffle off"
        };
        let repeat_label = match repeat_mode {
            RepeatMode::Off => "Repeat off",
            RepeatMode::Queue => "Repeat queue",
            RepeatMode::One => "Repeat one",
        };
        v_flex()
            .w_40()
            .flex_shrink_0()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(IconName::Volume2),
                    )
                    .child(
                        div()
                            .flex_1()
                            .child(Slider::new(&self.volume_slider).accessibility_label("Volume")),
                    ),
            )
            .child(
                h_flex()
                    .justify_between()
                    .child(
                        Button::new("shuffle")
                            .ghost()
                            .accessibility_label(shuffle_label)
                            .tooltip(shuffle_label)
                            .child(
                                div()
                                    .text_color(if shuffle_on {
                                        cx.theme().primary
                                    } else {
                                        cx.theme().foreground
                                    })
                                    .child(IconName::Shuffle),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.playback.update(cx, PlaybackController::toggle_shuffle);
                            })),
                    )
                    .child(
                        Button::new("repeat")
                            .ghost()
                            .accessibility_label(repeat_label)
                            .tooltip(repeat_label)
                            .child(
                                div()
                                    .text_color(if repeat_mode == RepeatMode::Off {
                                        cx.theme().foreground
                                    } else {
                                        cx.theme().primary
                                    })
                                    .child(if repeat_mode == RepeatMode::One {
                                        IconName::Repeat1
                                    } else {
                                        IconName::Repeat
                                    }),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.playback.update(cx, PlaybackController::cycle_repeat);
                            })),
                    )
                    .child(
                        Button::new("expand-player")
                            .ghost()
                            .label("Details")
                            .tooltip("Track details")
                            .disabled(!has_track)
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(PlayerBarEvent::OpenDetails);
                            })),
                    ),
            )
            .into_any_element()
    }

    fn transport_controls(playback: &PlaybackController, cx: &Context<Self>) -> AnyElement {
        let has_track = playback.selected().is_some();
        let has_queue = !playback.queue().is_empty();
        let is_loading = playback.state().is_loading();
        let is_playing = playback.state().is_playing();
        let play_icon = if is_playing {
            IconName::Pause
        } else {
            IconName::Play
        };
        let play_label = if is_loading {
            "Loading track"
        } else if is_playing {
            "Pause"
        } else {
            "Play"
        };
        h_flex()
            .gap_2()
            .flex_shrink_0()
            .child(
                icon_button("previous", IconName::SkipBack, "Previous track")
                    .disabled(!has_queue)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.playback.update(cx, |p, cx| {
                            let _ = p.shift_queue(false, false, cx);
                        });
                    })),
            )
            .child(
                Button::new("play-pause")
                    .primary()
                    .icon(play_icon)
                    .loading(is_loading)
                    .tooltip(play_label)
                    .accessibility_label(play_label)
                    .disabled(!has_track)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.playback
                            .update(cx, PlaybackController::toggle_playback);
                    })),
            )
            .child(
                icon_button("next", IconName::SkipForward, "Next track")
                    .disabled(!has_queue)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.playback.update(cx, |p, cx| {
                            let _ = p.shift_queue(true, false, cx);
                        });
                    })),
            )
            .into_any_element()
    }
}

impl Render for PlayerBarView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let playback = self.playback.read(cx);
        let has_track = playback.selected().is_some();
        let is_playing = playback.state().is_playing();
        let (title, artist) = playback.selected().map_or_else(
            || ("Nothing playing".into(), "Choose a track to listen".into()),
            |t| (t.title.clone(), t.user.username.clone()),
        );
        let duration_ms = playback.selected().and_then(|t| t.duration);
        let position_secs = playback.position().as_secs_f64();
        let position_ms = seconds_to_ms(position_secs);
        let progress = duration_ms
            .filter(|&d| d > 0)
            .map_or(0., |d| position_secs / ms_to_seconds(d));
        let popup = is_playing.then(|| {
            render_active_comment_popup(
                playback,
                |_, user, cx| cx.emit(PlayerBarEvent::OpenArtist(user)),
                |this, timestamp, _, cx| {
                    this.playback
                        .update(cx, |p, cx| p.seek_to_ms(timestamp, cx));
                },
                cx,
            )
        });
        let waveform = render_waveform_slider(
            WaveformSliderProps {
                id: "player-waveform",
                waveform: playback.waveform(),
                height: rems(3.),
                progress,
                disabled: !has_track,
                slider_state: &self.seek_slider,
                focus: &self.seek_focus,
                popup: popup.flatten(),
                position_ms,
                duration_ms,
                large_time: false,
            },
            window,
            cx,
        );
        let transport = Self::transport_controls(playback, cx);
        let right = self.right_controls(playback, cx);
        h_flex()
            .h_24()
            .border_t_1()
            .border_color(cx.theme().border)
            .px_4()
            .gap_3()
            .child(transport)
            .child(
                v_flex()
                    .w_48()
                    .min_w_0()
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(title),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(artist),
                    ),
            )
            .child(waveform)
            .child(right)
    }
}
