use super::components::{time, user_avatar};
use super::playback::{ms_to_seconds, seconds_to_ms};
use super::{CommentSurface, SoundCumulus};
use crate::audio::RepeatMode;
use crate::soundcloud::{Comment, Track};
use conv::{ConvUtil as _, UnwrapOrInf as _};
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::base::slider::{Slider as WaveSlider, SliderIndicator, SliderThumb, SliderTrack};
use gpui_kit::component::{
    ActiveTheme, ThemeStyled, button::Button, button::ButtonVariants, h_flex, slider::Slider,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    Animation, AnimationExt, AnyElement, Context, InteractiveElement, IntoElement, ListOffset,
    ParentElement, SharedString, Styled, Window, deferred, div, px, relative,
};

const MAX_WAVEFORM_BARS: usize = 120;

fn comment_markers(
    comments: &[Comment],
    duration: Option<u64>,
    bar_count: usize,
) -> [bool; MAX_WAVEFORM_BARS] {
    let mut markers = [false; MAX_WAVEFORM_BARS];
    let Some(duration) = duration.filter(|&d| d > 0) else {
        return markers;
    };
    let count_u64 = u64::try_from(bar_count).unwrap_or(0);
    for timestamp in comments.iter().filter_map(|comment| comment.timestamp) {
        if timestamp >= duration {
            continue;
        }
        let slot = timestamp
            .saturating_mul(count_u64)
            .checked_div(duration)
            .and_then(|ix| usize::try_from(ix).ok());
        if let Some(flag) = slot.and_then(|ix| markers.get_mut(ix)) {
            *flag = true;
        }
    }
    markers
}

impl SoundCumulus {
    pub(super) fn comment_row(
        comment: &Comment,
        index: usize,
        surface: CommentSurface,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let avatar_author = comment.user.clone();
        let name_author = comment.user.clone();
        let prefix = surface.prefix();
        let key = format!("{prefix}-comment-{}-{index}", comment.id.unwrap_or(0));
        let mut header = h_flex().gap_1().min_w_0().child(
            Button::new(SharedString::from(format!("{key}-author")))
                .ghost()
                .h_6()
                .px_1()
                .min_w_0()
                .accessibility_label(format!("Open {}", comment.user.username))
                .child(
                    div()
                        .overflow_hidden()
                        .text_ellipsis()
                        .font_semibold()
                        .child(comment.user.username.clone()),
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
                            this.seek_to_comment(
                                timestamp,
                                surface == CommentSurface::Detail,
                                window,
                                cx,
                            );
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
                    .child(user_avatar(comment.user.avatar_url.as_deref(), px(40.), cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_artist(avatar_author.clone(), cx);
                    })),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(header)
                    .child(div().pl_1().child(comment.body.clone())),
            )
    }

    fn waveform_bars(
        &self,
        height: f32,
        detail: bool,
        track: Option<&Track>,
        samples: &[u32],
        comments: &[Comment],
        cx: &Context<Self>,
    ) -> AnyElement {
        let max = samples
            .iter()
            .copied()
            .max()
            .unwrap_or(1)
            .max(1)
            .approx_as::<f32>()
            .unwrap_or_inf();
        let duration = track.and_then(|t| t.duration).filter(|&d| d > 0);
        let progress = duration
            .filter(|_| !detail || track.is_some_and(|t| self.track_is_selected(t)))
            .map_or(0., |d| self.session.position / ms_to_seconds(d));
        let count = samples.len().min(MAX_WAVEFORM_BARS);
        let markers = comment_markers(comments, duration, count);
        let count_f64 = count.max(1).approx_as::<f64>().unwrap_or_inf();
        let mut bars = h_flex().w_full().h(px(height)).gap_0p5().overflow_hidden();
        for bar in 0..count {
            let start = bar
                .saturating_mul(samples.len())
                .checked_div(count)
                .unwrap_or(0);
            let end = bar
                .saturating_add(1)
                .saturating_mul(samples.len())
                .checked_div(count)
                .unwrap_or(0)
                .max(start.saturating_add(1));
            let sample = samples
                .get(start..end)
                .and_then(|window| window.iter().copied().max())
                .unwrap_or(0);
            let fraction = bar.approx_as::<f64>().unwrap_or_inf() / count_f64;
            let size =
                ((sample.approx_as::<f32>().unwrap_or_inf() / max).powf(1.5) * height).max(2.);
            let color = if fraction <= progress {
                cx.theme().primary
            } else {
                cx.theme().muted_foreground.opacity(0.45)
            };
            let has_marker = markers.get(bar).copied().unwrap_or(false);
            bars = bars.child(div().relative().flex_1().h(px(size)).bg(color).when(
                has_marker,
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
        bars.into_any_element()
    }

    fn active_comment_popup(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let (index, closing) = self.comment_timeline.active()?;
        let comment = self.session.comments.get(index)?;
        let fraction = self
            .session
            .selected
            .as_ref()
            .and_then(|track| track.duration)
            .filter(|&d| d > 0)
            .map_or(0., |duration| {
                comment
                    .timestamp
                    .unwrap_or(0)
                    .approx_as::<f32>()
                    .unwrap_or_inf()
                    / duration.approx_as::<f32>().unwrap_or_inf()
            })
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
            .child(Self::comment_row(comment, index, CommentSurface::Popup, cx))
            .with_animation(
                SharedString::from(format!(
                    "comment-{}-{index}-{}",
                    self.play_generation.0,
                    if closing { "out" } else { "in" }
                )),
                Animation::new(std::time::Duration::from_millis(180)),
                move |surface, delta| {
                    let visibility = if closing { 1. - delta } else { delta };
                    surface.opacity(visibility).top(px(6. * (1. - visibility)))
                },
            );
        Some(
            deferred(
                div()
                    .absolute()
                    .bottom(relative(1.))
                    .left(relative(fraction))
                    .mb_2()
                    .child(surface),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }

    pub(super) fn waveform_section(
        &self,
        height: f32,
        detail: bool,
        position_ms: u64,
        duration: Option<u64>,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let (track, samples, comments, state, focus) = if detail {
            (
                self.browse.page.viewed_track(),
                self.session.viewed_waveform.as_slice(),
                self.session.viewed_comments.as_slice(),
                &self.detail_seek_slider,
                &self.detail_seek_focus,
            )
        } else {
            (
                self.session.selected.as_ref(),
                self.session.waveform.as_slice(),
                self.session.comments.as_slice(),
                &self.seek_slider,
                &self.player_seek_focus,
            )
        };
        let percentage = state.read(cx).percentage().end;
        let popup = (!detail && self.session.playback.is_playing())
            .then(|| self.active_comment_popup(cx))
            .flatten();
        let wave = div()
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
                |wave| wave.focus_ring_style(window, cx),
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
                            .child(SliderIndicator::new(state).absolute().size_full().child(
                                self.waveform_bars(height, detail, track, samples, comments, cx),
                            ))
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
            .when_some(popup, ParentElement::child);
        let times = div()
            .flex()
            .justify_between()
            .text_color(cx.theme().muted_foreground)
            .map(|row| if detail { row.text_sm() } else { row.text_xs() })
            .child(time(Some(position_ms)))
            .child(time(duration));
        v_flex().flex_1().min_w_0().child(wave).child(times)
    }

    fn expand_player_details(&mut self, cx: &mut Context<Self>) {
        if let Some(track) = self.session.selected.clone() {
            if !self.viewed_is_selected() {
                self.remember(cx);
                self.browse.viewed_favorites_generation = self.session.queue_favorites_generation;
                self.set_viewed_track(track, cx);
            }
            self.content_scroll.scroll_to(ListOffset::default());
            cx.notify();
        }
    }

    fn player_right_controls(&self, cx: &Context<Self>) -> AnyElement {
        let shuffle_on = self.session.play_order.is_shuffle();
        let repeat_mode = self.session.play_order.repeat_mode();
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
                                this.session.play_order.toggle_shuffle(
                                    this.session.queue.len(),
                                    this.session.queue_index,
                                );
                                cx.notify();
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
                                this.session.play_order.cycle_repeat();
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("expand-player")
                            .ghost()
                            .label("Details")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.expand_player_details(cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn player_bar(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let (title, artist) = self.session.selected.as_ref().map_or_else(
            || ("Nothing playing".into(), "Choose a track to listen".into()),
            |t| (t.title.clone(), t.user.username.clone()),
        );
        let play_label = if self.session.playback.is_loading() {
            "…"
        } else if self.session.playback.is_playing() {
            "❚❚"
        } else {
            "▶"
        };
        let duration = self.session.selected.as_ref().and_then(|t| t.duration);
        h_flex()
            .h_24()
            .border_t_1()
            .border_color(cx.theme().border)
            .px_4()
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
                    .label(play_label)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_playback(cx))),
            )
            .child(Button::new("next").ghost().label("⏭").on_click(cx.listener(
                |this, _, _, cx| {
                    this.shift_queue(true, false, cx);
                },
            )))
            .child(
                v_flex().w_48().min_w_0().child(title).child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(artist),
                ),
            )
            .child(self.waveform_section(
                48.,
                false,
                seconds_to_ms(self.session.position),
                duration,
                window,
                cx,
            ))
            .child(self.player_right_controls(cx))
    }
}
