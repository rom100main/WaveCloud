use super::components::time;
use super::{Page, SoundCumulus};
use crate::api::Comment;
use crate::play_order::RepeatMode;
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::base::slider::{Slider as WaveSlider, SliderIndicator, SliderThumb, SliderTrack};
use gpui_kit::component::{ActiveTheme, button::Button, button::ButtonVariants, slider::Slider};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

impl SoundCumulus {
    pub(super) fn comment_row(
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

    pub(super) fn waveform(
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

    pub(super) fn player_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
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
}
