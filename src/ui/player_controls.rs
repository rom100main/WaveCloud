use super::components::time;
use super::playback::{ms_to_seconds, seconds_to_ms};
use super::{Page, SoundCumulus};
use crate::api::Comment;
use crate::play_order::RepeatMode;
use conv::{ConvUtil as _, UnwrapOrInf as _};
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::base::slider::{Slider as WaveSlider, SliderIndicator, SliderThumb, SliderTrack};
use gpui_kit::component::{ActiveTheme, button::Button, button::ButtonVariants, slider::Slider};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    Animation, AnimationExt, AnyElement, Context, InteractiveElement, IntoElement, ListOffset,
    ParentElement, SharedString, Styled, Window, deferred, div, img, px, relative,
};

impl SoundCumulus {
    pub(super) fn comment_row(
        comment: &Comment,
        index: usize,
        prefix: &'static str,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let author = comment.user.clone();
        let avatar_author = author.clone();
        let name_author = author.clone();
        let key = format!("{prefix}-comment-{}-{index}", comment.id.unwrap_or(0));
        let avatar = author.avatar_url.as_ref().map_or_else(
            || {
                div()
                    .size_10()
                    .rounded_full()
                    .bg(cx.theme().muted)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(IconName::UserRound)
                    .into_any_element()
            },
            |url| {
                img(SharedString::from(url.clone()))
                    .size_10()
                    .rounded_full()
                    .into_any_element()
            },
        );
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

    fn waveform_bars(&self, height: f32, detail: bool, cx: &Context<Self>) -> AnyElement {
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
        let max = samples
            .iter()
            .copied()
            .max()
            .unwrap_or(1)
            .max(1)
            .approx_as::<f32>()
            .unwrap_or_inf();
        let progress = track
            .and_then(|t| t.duration)
            .filter(|d| *d > 0)
            .filter(|_| !detail || track.is_some_and(|track| self.track_is_selected(track)))
            .map_or(0., |d| self.position / ms_to_seconds(d));
        let mut bars = div()
            .w_full()
            .h(px(height))
            .flex()
            .items_center()
            .gap_0p5()
            .overflow_hidden();
        let count = samples.len().min(120);
        let count_f64 = count.max(1).approx_as::<f64>().unwrap_or_inf();
        for bar in 0..count {
            let start = bar
                .saturating_mul(samples.len())
                .checked_div(count)
                .unwrap_or(0);
            let next_bar = bar.saturating_add(1);
            let end = next_bar
                .saturating_mul(samples.len())
                .checked_div(count)
                .unwrap_or(0)
                .max(start.saturating_add(1));
            let sample = samples
                .get(start..end)
                .and_then(|window| window.iter().copied().max())
                .unwrap_or(0);
            let fraction = bar.approx_as::<f64>().unwrap_or_inf() / count_f64;
            let next_fraction = next_bar.approx_as::<f64>().unwrap_or_inf() / count_f64;
            let size =
                ((sample.approx_as::<f32>().unwrap_or_inf() / max).powf(1.5) * height).max(2.);
            let marker = track
                .and_then(|track| track.duration)
                .filter(|duration| *duration > 0)
                .is_some_and(|duration| {
                    let duration_f64 = duration.approx_as::<f64>().unwrap_or_inf();
                    comments
                        .iter()
                        .filter_map(|comment| comment.timestamp)
                        .any(|time| {
                            let at = time.approx_as::<f64>().unwrap_or_inf() / duration_f64;
                            at >= fraction && at < next_fraction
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
        bars.into_any_element()
    }

    fn active_comment_popup(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let (index, closing) = self.comment_timeline.active()?;
        let comment = self.comments.get(index)?;
        let fraction = self
            .selected
            .as_ref()
            .and_then(|track| track.duration)
            .filter(|duration| *duration > 0)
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
            .child(Self::comment_row(comment, index, "popup", cx))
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

    pub(super) fn waveform(
        &self,
        height: f32,
        detail: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let track = if detail {
            self.viewed_track.as_ref()
        } else {
            self.selected.as_ref()
        };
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
        let popup = (!detail && self.playback.is_playing())
            .then(|| self.active_comment_popup(cx))
            .flatten();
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
                                    .child(self.waveform_bars(height, detail, cx)),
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
            .when_some(popup, ParentElement::child)
    }

    fn expand_player_details(&mut self, cx: &mut Context<Self>) {
        if let Some(track) = self.selected.clone() {
            if self.page != Page::Track
                || self
                    .viewed_track
                    .as_ref()
                    .is_none_or(|viewed| viewed.key() != track.key())
            {
                self.remember(cx);
                self.viewed_favorites_generation = self.queue_favorites_generation;
                self.set_viewed_track(track, cx);
            }
            self.page = Page::Track;
            self.content_scroll.scroll_to(ListOffset::default());
            cx.notify();
        }
    }

    fn player_right_controls(&self, cx: &Context<Self>) -> AnyElement {
        let shuffle_label = if self.play_order.shuffle {
            "Shuffle on"
        } else {
            "Shuffle off"
        };
        let repeat_label = match self.play_order.repeat {
            RepeatMode::Off => "Repeat off",
            RepeatMode::Queue => "Repeat queue",
            RepeatMode::One => "Repeat one",
        };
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
                    .child(
                        div()
                            .flex_1()
                            .child(Slider::new(&self.volume_slider).accessibility_label("Volume")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        Button::new("shuffle")
                            .ghost()
                            .accessibility_label(shuffle_label)
                            .tooltip(shuffle_label)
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
                    .child(
                        Button::new("repeat")
                            .ghost()
                            .accessibility_label(repeat_label)
                            .tooltip(repeat_label)
                            .child(
                                div()
                                    .text_color(if self.play_order.repeat == RepeatMode::Off {
                                        cx.theme().foreground
                                    } else {
                                        cx.theme().primary
                                    })
                                    .child(if self.play_order.repeat == RepeatMode::One {
                                        IconName::Repeat1
                                    } else {
                                        IconName::Repeat
                                    }),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.play_order.repeat = this.play_order.repeat.next();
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
        let title = self
            .selected
            .as_ref()
            .map_or_else(|| "Nothing playing".into(), |t| t.title.clone());
        let artist = self.selected.as_ref().map_or_else(
            || "Choose a track to listen".into(),
            |t| t.user.username.clone(),
        );
        let play_label = if self.playback.is_loading() {
            "…"
        } else if self.playback.is_playing() {
            "❚❚"
        } else {
            "▶"
        };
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
                    .label(play_label)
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
                            .child(time(Some(seconds_to_ms(self.position))))
                            .child(
                                self.selected
                                    .as_ref()
                                    .map_or_else(|| "—".into(), |t| time(t.duration)),
                            ),
                    ),
            )
            .child(self.player_right_controls(cx))
    }
}
