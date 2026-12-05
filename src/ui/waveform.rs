//! Cached `canvas` waveform painter, comment timeline engine, and isolated
//! `DetailWaveformView` entity for track detail pages.
use std::sync::Arc;
use std::time::Duration;

use conv::{ConvUtil as _, UnwrapOrInf as _};
use gpui_kit::base::StyledExt;
use gpui_kit::base::slider::{Slider as WaveSlider, SliderIndicator, SliderThumb, SliderTrack};
use gpui_kit::component::{
    ActiveTheme, ThemeStyled,
    button::Button,
    button::ButtonVariants,
    h_flex,
    slider::{SliderEvent, SliderState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    Animation, AnimationExt, AnyElement, App, AppContext as _, Bounds, Context, Entity,
    EventEmitter, FocusHandle, InteractiveElement, IntoElement, ParentElement, Rems, Render,
    SharedString, Styled, Subscription, Window, canvas, deferred, div, fill, point, px, relative,
    rems, size,
};

use super::CommentSurface;
use super::buttons::{time, user_avatar};
use super::playback::{
    PlaybackController, PlaybackEvent, clamped_ratio_f32, ms_to_seconds, seconds_to_ms,
};
use crate::soundcloud::{Comment, Track, User};

pub(super) const MAX_WAVEFORM_BARS: usize = 120;

const MIN_COMMENT_DISPLAY: Duration = Duration::from_secs(1);
const MAX_COMMENT_DISPLAY: Duration = Duration::from_secs(4);
const COMMENT_EXIT_DURATION: Duration = Duration::from_millis(180);

/// Pre-indexed timed comment trigger engine (O(log N) per tick).
#[derive(Default)]
pub struct CommentTimeline {
    entries: Vec<(u64, usize)>,
    last_position: u64,
    active: Option<(usize, Duration)>,
    closing: Option<(usize, Duration)>,
}

impl CommentTimeline {
    /// Pre-indexes `(comment_index, timestamp_ms)` pairs sorted by timestamp
    /// for O(log N) updates.
    pub fn set_timestamps(&mut self, timestamps: impl IntoIterator<Item = (usize, u64)>) {
        self.entries.clear();
        self.entries
            .extend(timestamps.into_iter().map(|(ix, ts)| (ts, ix)));
        self.entries.sort_unstable();
        self.active = None;
        self.closing = None;
    }

    pub const fn reset(&mut self, position: u64) {
        self.last_position = position;
        self.active = None;
        self.closing = None;
    }

    #[must_use]
    pub const fn active(&self) -> Option<(usize, bool)> {
        if let Some((index, _)) = self.active {
            Some((index, false))
        } else if let Some((index, _)) = self.closing {
            Some((index, true))
        } else {
            None
        }
    }

    pub fn update(&mut self, position: u64, now: Duration) {
        if position < self.last_position {
            self.reset(position);
            return;
        }
        if let Some((_, since)) = self.closing
            && now.saturating_sub(since) >= COMMENT_EXIT_DURATION
        {
            self.closing = None;
        }
        if let Some((index, since)) = self.active
            && now.saturating_sub(since) >= MAX_COMMENT_DISPLAY
        {
            self.active = None;
            self.closing = Some((index, now));
        }
        let start = self
            .entries
            .partition_point(|&(ts, _)| ts <= self.last_position);
        let end = self.entries.partition_point(|&(ts, _)| ts <= position);
        let candidate = self
            .entries
            .get(start..end)
            .and_then(|slice| slice.last().map(|&(ts, ix)| (ix, ts)));
        if let Some((index, _)) = candidate {
            let can_replace = self
                .active
                .is_none_or(|(_, since)| now.saturating_sub(since) >= MIN_COMMENT_DISPLAY);
            if can_replace {
                self.active = Some((index, now));
                self.closing = None;
            }
        }
        self.last_position = position;
    }
}

/// Precomputed normalized waveform bar heights and comment marker flags so
/// rendering never re-downsamples or scans comments at 10 Hz.
#[derive(Clone, Debug, Default)]
pub struct CachedWaveform {
    pub bars: Arc<[f32]>,
    pub markers: Arc<[bool]>,
}

impl CachedWaveform {
    #[must_use]
    pub fn build(samples: &[u32], comments: &[Comment], duration_ms: Option<u64>) -> Self {
        let count = samples.len().min(MAX_WAVEFORM_BARS);
        if count == 0 {
            return Self::default();
        }
        let max = samples
            .iter()
            .copied()
            .max()
            .unwrap_or(1)
            .max(1)
            .approx_as::<f32>()
            .unwrap_or_inf();
        let mut bars = Vec::with_capacity(count);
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
            let normalized = (sample.approx_as::<f32>().unwrap_or_inf() / max).powf(1.5);
            bars.push(normalized.clamp(0., 1.));
        }
        let mut markers = vec![false; count];
        if let Some(duration) = duration_ms.filter(|&d| d > 0) {
            let count_u64 = u64::try_from(count).unwrap_or(0);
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
        }
        Self {
            bars: Arc::from(bars),
            markers: Arc::from(markers),
        }
    }
}

/// Renders a single comment row with clickable author avatar, username, and
/// timestamp seek link.
pub(super) fn render_comment_row<V: 'static>(
    comment: &Comment,
    index: usize,
    surface: CommentSurface,
    on_artist: impl Fn(&mut V, User, &mut Context<V>) + 'static + Clone,
    on_seek: impl Fn(&mut V, u64, &mut Window, &mut Context<V>) + 'static,
    cx: &Context<V>,
) -> impl IntoElement {
    let avatar_author = comment.user.clone();
    let name_author = comment.user.clone();
    let on_artist_avatar = on_artist.clone();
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
                on_artist(this, name_author.clone(), cx);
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
                        on_seek(this, timestamp, window, cx);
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
                .child(user_avatar(
                    comment.user.avatar_url.as_deref(),
                    &comment.user.username,
                    rems(2.5),
                ))
                .on_click(cx.listener(move |this, _, _, cx| {
                    on_artist_avatar(this, avatar_author.clone(), cx);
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

/// Paints the cached waveform bars and comment markers in a single GPUI
/// `canvas` element scaling cleanly with any rem zoom level.
pub(super) fn render_waveform_canvas(
    waveform: &CachedWaveform,
    height: Rems,
    progress: f64,
    cx: &App,
) -> AnyElement {
    let bars = Arc::clone(&waveform.bars);
    let markers = Arc::clone(&waveform.markers);
    let played_color = cx.theme().primary;
    let unplayed_color = cx.theme().muted_foreground.opacity(0.45);
    let marker_color = cx.theme().foreground;
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let count = bars.len();
            if count == 0 {
                return;
            }
            let width_f = f32::from(bounds.size.width);
            let height_f = f32::from(bounds.size.height);
            if width_f <= 0. || height_f <= 0. {
                return;
            }
            let count_f = count.approx_as::<f32>().unwrap_or_inf();
            let gap = (width_f * 0.004).clamp(1., 3.);
            let step = width_f / count_f;
            let bar_width = (step - gap).max(1.);
            let min_bar = (height_f * 0.04).max(2.);
            let marker_h = (height_f * 0.04).clamp(2., 3.);
            let origin_x = f32::from(bounds.origin.x);
            let origin_y = f32::from(bounds.origin.y);
            for (ix, &normalized) in bars.iter().enumerate() {
                let ix_f = ix.approx_as::<f32>().unwrap_or_inf();
                let fraction = f64::from(ix_f) / f64::from(count_f);
                let bar_h = (normalized * height_f).max(min_bar);
                let x = ix_f.mul_add(step, origin_x);
                let y = (height_f - bar_h).mul_add(0.5, origin_y);
                let color = if fraction <= progress {
                    played_color
                } else {
                    unplayed_color
                };
                window.paint_quad(fill(
                    Bounds::new(point(px(x), px(y)), size(px(bar_width), px(bar_h))),
                    color,
                ));
                if markers.get(ix).copied().unwrap_or(false) {
                    let marker_y = (height_f - marker_h).mul_add(0.5, origin_y);
                    window.paint_quad(fill(
                        Bounds::new(
                            point(px(x), px(marker_y)),
                            size(px(bar_width), px(marker_h)),
                        ),
                        marker_color,
                    ));
                }
            }
        },
    )
    .w_full()
    .h(height)
    .into_any_element()
}

pub(super) struct WaveformSliderProps<'a> {
    pub(super) id: &'static str,
    pub(super) waveform: &'a CachedWaveform,
    pub(super) height: Rems,
    pub(super) progress: f64,
    pub(super) disabled: bool,
    pub(super) slider_state: &'a Entity<SliderState>,
    pub(super) focus: &'a FocusHandle,
    pub(super) popup: Option<AnyElement>,
    pub(super) position_ms: u64,
    pub(super) duration_ms: Option<u64>,
    pub(super) large_time: bool,
}

pub(super) fn render_waveform_slider(
    props: WaveformSliderProps<'_>,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let percentage = props.slider_state.read(cx).percentage().end;
    let wave = div()
        .id(props.id)
        .relative()
        .w_full()
        .flex_shrink_0()
        .when(
            props.focus.is_focused(window) && window.last_input_was_keyboard(),
            |wave| wave.focus_ring_style(window, cx),
        )
        .child(
            WaveSlider::new(props.slider_state)
                .w_full()
                .h(props.height)
                .accessibility_label("Seek in track")
                .track_focus(props.focus)
                .disabled(props.disabled)
                .child(
                    SliderTrack::new(props.slider_state)
                        .relative()
                        .size_full()
                        .disabled(props.disabled)
                        .child(
                            SliderIndicator::new(props.slider_state)
                                .absolute()
                                .size_full()
                                .child(render_waveform_canvas(
                                    props.waveform,
                                    props.height,
                                    props.progress,
                                    cx,
                                )),
                        )
                        .child(
                            SliderThumb::new(props.slider_state)
                                .absolute()
                                .left(relative(percentage))
                                .top(relative(0.5))
                                .size_1()
                                .opacity(0.)
                                .disabled(props.disabled),
                        ),
                ),
        )
        .when_some(props.popup, ParentElement::child);
    let times = div()
        .flex()
        .justify_between()
        .text_color(cx.theme().muted_foreground)
        .map(|row| {
            if props.large_time {
                row.text_sm()
            } else {
                row.text_xs()
            }
        })
        .child(time(Some(props.position_ms)))
        .child(time(props.duration_ms));
    v_flex()
        .flex_1()
        .min_w_0()
        .child(wave)
        .child(times)
        .into_any_element()
}

pub(super) fn render_active_comment_popup<V: 'static>(
    playback: &PlaybackController,
    on_artist: impl Fn(&mut V, User, &mut Context<V>) + 'static + Clone,
    on_seek: impl Fn(&mut V, u64, &mut Window, &mut Context<V>) + 'static,
    cx: &Context<V>,
) -> Option<AnyElement> {
    let (index, closing) = playback.active_comment()?;
    let reduce_motion = cx.reduce_motion();
    if reduce_motion && closing {
        return None;
    }
    let comment = playback.comments().get(index)?;
    let fraction = playback
        .selected()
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
    let card = div()
        .relative()
        .w_56()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().popover.opacity(1.))
        .text_sm()
        .child(render_comment_row(
            comment,
            index,
            CommentSurface::Popup,
            on_artist,
            on_seek,
            cx,
        ));
    let surface: AnyElement = if reduce_motion {
        card.into_any_element()
    } else {
        card.with_animation(
            SharedString::from(format!(
                "comment-{}-{index}-{}",
                playback.play_generation_id(),
                if closing { "out" } else { "in" }
            )),
            Animation::new(COMMENT_EXIT_DURATION),
            move |surface, delta| {
                let visibility = if closing { 1. - delta } else { delta };
                surface
                    .opacity(visibility)
                    .top(rems(0.375 * (1. - visibility)))
            },
        )
        .into_any_element()
    };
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

/// Events emitted by [`DetailWaveformView`] to its parent workspace.
#[derive(Clone, Debug)]
pub enum DetailWaveformEvent {
    EnsureTrackPlaying(Track),
}

/// Isolated GPUI entity for the Track Detail page waveform & seek scrubber,
/// isolating 10 Hz playback ticks from the Track Detail comment list.
pub struct DetailWaveformView {
    playback: Entity<PlaybackController>,
    track: Option<Track>,
    waveform: CachedWaveform,
    seek_slider: Entity<SliderState>,
    seek_focus: FocusHandle,
    last_slider_ratio: f32,
    syncing_slider: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DetailWaveformEvent> for DetailWaveformView {}

impl DetailWaveformView {
    #[must_use]
    pub fn new(
        playback: Entity<PlaybackController>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let seek_slider = cx.new(|_| SliderState::new().min(0.).max(1.).step(0.001));
        let seek_focus = cx.focus_handle().tab_stop(true);
        let playback_sub = cx.subscribe_in(
            &playback,
            window,
            |this, playback, event, window, cx| match event {
                PlaybackEvent::PositionTick
                | PlaybackEvent::TrackChanged
                | PlaybackEvent::StateChanged => {
                    let (is_selected, ratio) = this.playback_ratio(playback.read(cx));
                    this.sync_slider_ratio(ratio, window, cx);
                    if is_selected || matches!(event, PlaybackEvent::TrackChanged) {
                        cx.notify();
                    }
                }
                PlaybackEvent::QueueChanged | PlaybackEvent::Error(_) => {}
            },
        );
        let slider_sub = cx.subscribe_in(&seek_slider, window, |this, _, event, _, cx| {
            if this.syncing_slider {
                return;
            }
            if let SliderEvent::Change(value) = event {
                let ratio = value.end();
                this.last_slider_ratio = ratio;
                if let Some(track) = this.track.clone() {
                    let is_selected = this.playback.read(cx).is_track_selected(&track.id);
                    if !is_selected {
                        cx.emit(DetailWaveformEvent::EnsureTrackPlaying(track));
                    }
                    this.playback
                        .update(cx, |playback, cx| playback.seek_fraction(ratio, cx));
                }
            }
        });
        Self {
            playback,
            track: None,
            waveform: CachedWaveform::default(),
            seek_slider,
            seek_focus,
            last_slider_ratio: 0.,
            syncing_slider: false,
            _subscriptions: vec![playback_sub, slider_sub],
        }
    }

    fn is_viewing_selected(&self, playback: &PlaybackController) -> bool {
        self.track
            .as_ref()
            .is_some_and(|track| playback.is_track_selected(&track.id))
    }

    fn playback_ratio(&self, playback: &PlaybackController) -> (bool, f32) {
        let is_selected = self.is_viewing_selected(playback);
        let ratio = if is_selected {
            self.track
                .as_ref()
                .and_then(|t| t.duration)
                .filter(|&d| d > 0)
                .map_or(0., |d| {
                    clamped_ratio_f32(playback.position().as_secs_f64(), ms_to_seconds(d))
                })
        } else {
            0.
        };
        (is_selected, ratio)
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

    pub fn set_track(&mut self, track: Option<Track>, cx: &mut Context<Self>) {
        let changed = self.track.as_ref().map(|t| &t.id) != track.as_ref().map(|t| &t.id);
        self.track = track;
        if changed {
            self.waveform = CachedWaveform::default();
            self.last_slider_ratio = -1.;
        }
        cx.notify();
    }

    pub fn set_details(&mut self, samples: &[u32], comments: &[Comment], cx: &mut Context<Self>) {
        let duration = self.track.as_ref().and_then(|t| t.duration);
        self.waveform = CachedWaveform::build(samples, comments, duration);
        cx.notify();
    }
}

impl Render for DetailWaveformView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let playback = self.playback.read(cx);
        let is_selected = self.is_viewing_selected(playback);
        let duration_ms = self.track.as_ref().and_then(|t| t.duration);
        let position_ms = if is_selected {
            seconds_to_ms(playback.position().as_secs_f64())
        } else {
            0
        };
        let progress = if is_selected {
            duration_ms
                .filter(|&d| d > 0)
                .map_or(0., |d| playback.position().as_secs_f64() / ms_to_seconds(d))
        } else {
            0.
        };
        let ratio = duration_ms
            .filter(|&d| d > 0 && is_selected)
            .map_or(0., |d| {
                clamped_ratio_f32(playback.position().as_secs_f64(), ms_to_seconds(d))
            });
        self.sync_slider_ratio(ratio, window, cx);
        render_waveform_slider(
            WaveformSliderProps {
                id: "detail-waveform",
                waveform: &self.waveform,
                height: rems(6.),
                progress,
                disabled: self.track.is_none(),
                slider_state: &self.seek_slider,
                focus: &self.seek_focus,
                popup: None,
                position_ms,
                duration_ms,
                large_time: true,
            },
            window,
            cx,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comment_remains_for_at_least_one_second_and_at_most_four() {
        let mut timeline = CommentTimeline::default();
        timeline.set_timestamps([(0, 1_000), (1, 1_500)]);

        timeline.update(1_000, Duration::from_secs(10));
        assert_eq!(timeline.active(), Some((0, false)));

        timeline.update(1_500, Duration::from_millis(10_500));
        assert_eq!(timeline.active(), Some((0, false)));

        timeline.update(5_500, Duration::from_secs(14));
        assert_eq!(timeline.active(), Some((0, true)));

        timeline.update(5_700, Duration::from_millis(14_200));
        assert_eq!(timeline.active(), None);
    }

    #[test]
    fn seeking_does_not_replay_skipped_comments() {
        let mut timeline = CommentTimeline::default();
        timeline.set_timestamps([(0, 2_000), (1, 10_000)]);

        timeline.reset(5_000);
        timeline.update(5_100, Duration::from_secs(1));
        assert_eq!(timeline.active(), None);

        timeline.update(10_200, Duration::from_secs(2));
        assert_eq!(timeline.active(), Some((1, false)));
    }
}
