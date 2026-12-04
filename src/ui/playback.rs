use super::{Page, PlaybackState, SoundCumulus};
use crate::api::{self, Track};
use conv::{ConvUtil as _, FloatError, UnwrapOrInf as _};
use gpui_kit::{AppContext as _, Context, Window};

pub(super) fn seconds_to_ms(seconds: f64) -> u64 {
    match (seconds.max(0.) * 1000.).approx_as::<u64>() {
        Ok(ms) => ms,
        Err(FloatError::PosOverflow(_)) => u64::MAX,
        Err(FloatError::NegOverflow(_) | FloatError::NotANumber(_)) => 0,
    }
}

pub(super) fn ms_to_seconds(ms: u64) -> f64 {
    ms.approx_as::<f64>().unwrap_or_inf() / 1000.
}

pub(super) fn clamped_ratio_f32(numerator: f64, denominator: f64) -> f32 {
    (numerator / denominator)
        .clamp(0., 1.)
        .approx_as::<f32>()
        .unwrap_or_inf()
}

impl SoundCumulus {
    pub(super) fn toggle_playlist(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.pending_collection.as_deref() == Some(key) {
            self.bump_collection_generation();
            self.pending_collection = None;
            cx.notify();
            return;
        }
        if self.queue_collection.as_deref() == Some(key) && self.selected.is_some() {
            self.toggle_playback(cx);
            return;
        }
        let generation = self.bump_collection_generation();
        let key = key.to_owned();
        self.pending_collection = Some(key.clone());
        self.status = None;
        let token = self.token.clone();
        let task = cx.background_spawn(async move { api::playlist(&token, &key) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.collection_generation != generation {
                    return;
                }
                this.pending_collection = None;
                match result {
                    Ok(playlist) => {
                        if let Some(first_track) = playlist.tracks.first().cloned() {
                            this.queue_collection = Some(playlist.key());
                            this.queue_favorites_generation = None;
                            this.queue = playlist.tracks;
                            this.queue_index = 0;
                            this.play_order.reset(this.queue.len(), this.queue_index);
                            this.play_track(first_track, cx);
                        } else {
                            this.status = Some("This playlist has no playable tracks.".into());
                        }
                    }
                    Err(error) => this.status = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn track_is_selected(&self, track: &Track) -> bool {
        self.selected
            .as_ref()
            .is_some_and(|selected| selected.key() == track.key())
    }

    pub(super) fn track_is_active(&self, track: &Track) -> bool {
        self.track_is_selected(track) && self.playback.is_active()
    }

    pub(super) fn play_from_list(&mut self, track: Track, cx: &mut Context<Self>) {
        self.bump_collection_generation();
        self.pending_collection = None;
        if self.track_is_selected(&track) {
            self.toggle_playback(cx);
            return;
        }
        self.queue_collection = None;
        self.queue_favorites_generation =
            (self.page == Page::Library && self.library_tab == "Favorites" && self.loading)
                .then_some(self.request_generation)
                .or_else(|| {
                    (self.page == Page::Track
                        && self.viewed_favorites_generation == Some(self.request_generation))
                    .then_some(self.request_generation)
                });
        if self.tracks.iter().any(|item| item.key() == track.key()) {
            self.queue = self.tracks.clone();
        } else if !self.queue.iter().any(|item| item.key() == track.key()) {
            self.queue = vec![track.clone()];
        }
        self.queue_index = self
            .queue
            .iter()
            .position(|item| item.key() == track.key())
            .unwrap_or(0);
        if self.queue.is_empty() {
            self.queue.push(track.clone());
        }
        self.play_order.reset(self.queue.len(), self.queue_index);
        self.play_track(track, cx);
    }

    fn finish_stream_load(
        &mut self,
        generation: u64,
        result: Result<String, String>,
        history_track: Track,
        history_token: String,
        cx: &mut Context<Self>,
    ) {
        if self.play_generation != generation {
            return;
        }
        let play_when_ready = matches!(
            self.playback,
            PlaybackState::Loading {
                play_when_ready: true
            }
        );
        self.playback = PlaybackState::Idle;
        match result {
            #[cfg(target_os = "macos")]
            Ok(url) => match self.player.play_url(&url) {
                Ok(()) => {
                    if let Some(timestamp) = self.pending_seek.take() {
                        let seconds = ms_to_seconds(timestamp);
                        self.player.seek(seconds);
                        self.position = seconds;
                    }
                    if play_when_ready {
                        self.playback = PlaybackState::Playing;
                    } else {
                        self.playback = PlaybackState::Paused;
                        self.player.pause();
                    }
                    self.record_track_play(history_track, history_token, cx);
                }
                Err(error) => self.status = Some(error),
            },
            #[cfg(not(target_os = "macos"))]
            Ok(_) => {
                let _ = (play_when_ready, history_track, history_token);
                self.status = Some("Playback currently requires macOS.".into());
            }
            Err(error) => self.status = Some(error),
        }
        cx.notify();
    }

    #[cfg(target_os = "macos")]
    fn record_track_play(
        &mut self,
        history_track: Track,
        history_token: String,
        cx: &Context<Self>,
    ) {
        self.session_history
            .retain(|track| track.key() != history_track.key());
        self.session_history.insert(0, history_track.clone());
        let history =
            cx.background_spawn(async move { api::record_play(&history_token, &history_track) });
        cx.spawn(async move |this, cx| {
            if let Err(error) = history.await {
                _ = this.update(cx, |this, cx| {
                    this.status = Some(error);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn play_track(&mut self, track: Track, cx: &mut Context<Self>) {
        if self.page == Page::Track
            && self
                .viewed_track
                .as_ref()
                .is_some_and(|viewed| self.track_is_selected(viewed))
            && !self.track_is_selected(&track)
        {
            self.set_viewed_track(track.clone(), cx);
        }
        #[cfg(target_os = "macos")]
        self.player.pause();
        self.selected = Some(track.clone());
        self.comments.clear();
        self.waveform.clear();
        self.position = 0.;
        self.comment_timeline.reset(0);
        self.playback = PlaybackState::Loading {
            play_when_ready: true,
        };
        self.pending_seek = None;
        self.status = None;
        let generation = self.bump_play_generation();
        let token = self.token.clone();
        #[cfg(target_os = "macos")]
        self.player
            .set_volume(self.volume_slider.read(cx).value().end());
        let details_track = track.clone();
        let details_token = token.clone();
        let details = cx.background_spawn(async move {
            let waveform = api::waveform(&details_track).unwrap_or_default();
            let comments = api::comments(&details_token, &details_track.key()).unwrap_or_default();
            (waveform, comments)
        });
        cx.spawn(async move |this, cx| {
            let (waveform, comments) = details.await;
            _ = this.update(cx, |this, cx| {
                if this.play_generation != generation {
                    return;
                }
                this.waveform = waveform;
                this.comments = comments;
                cx.notify();
            });
        })
        .detach();
        let history_track = track.clone();
        let history_token = token.clone();
        let stream = cx.background_spawn(async move { api::stream(&token, &track) });
        cx.spawn(async move |this, cx| {
            let result = stream.await;
            _ = this.update(cx, |this, cx| {
                this.finish_stream_load(generation, result, history_track, history_token, cx);
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn seek_fraction(&mut self, fraction: f32, cx: &mut Context<Self>) {
        if let Some(duration) = self.selected.as_ref().and_then(|track| track.duration) {
            let position = f64::from(fraction.clamp(0., 1.)) * ms_to_seconds(duration);
            #[cfg(target_os = "macos")]
            if !self.playback.is_loading() {
                self.player.seek(position);
            }
            let position_ms = seconds_to_ms(position);
            if self.playback.is_loading() {
                self.pending_seek = Some(position_ms);
            }
            self.position = position;
            self.comment_timeline.reset(position_ms);
            cx.notify();
        }
    }

    pub(super) fn seek_to_comment(
        &mut self,
        timestamp: u64,
        detail: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if detail
            && let Some(track) = self.viewed_track.clone()
            && !self.track_is_selected(&track)
        {
            self.play_from_list(track, cx);
        }
        if let Some(duration) = self
            .selected
            .as_ref()
            .and_then(|track| track.duration)
            .filter(|duration| *duration > 0)
        {
            let fraction = clamped_ratio_f32(
                timestamp.approx_as::<f64>().unwrap_or_inf(),
                duration.approx_as::<f64>().unwrap_or_inf(),
            );
            self.seek_fraction(fraction, cx);
            self.seek_slider
                .update(cx, |slider, cx| slider.set_value(fraction, window, cx));
            if self
                .viewed_track
                .as_ref()
                .is_some_and(|track| self.track_is_selected(track))
            {
                self.detail_seek_slider
                    .update(cx, |slider, cx| slider.set_value(fraction, window, cx));
            }
        }
    }

    pub(super) fn shift_queue(
        &mut self,
        forward: bool,
        automatic: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let index = if forward {
            self.play_order
                .next(self.queue.len(), self.queue_index, automatic)
        } else {
            self.play_order.previous(self.queue.len(), self.queue_index)
        };
        if let Some((index, track)) =
            index.and_then(|index| self.queue.get(index).cloned().map(|track| (index, track)))
        {
            self.bump_collection_generation();
            self.pending_collection = None;
            self.queue_index = index;
            self.play_track(track, cx);
            true
        } else {
            false
        }
    }

    pub(super) fn toggle_playback(&mut self, cx: &mut Context<Self>) {
        if let PlaybackState::Loading { play_when_ready } = self.playback {
            self.playback = PlaybackState::Loading {
                play_when_ready: !play_when_ready,
            };
            cx.notify();
            return;
        }
        if !self.playback.is_stream_ready()
            && let Some(track) = self.selected.clone()
        {
            self.play_track(track, cx);
            return;
        }
        #[cfg(target_os = "macos")]
        if self.selected.is_some() && !self.playback.is_loading() {
            if self.playback.is_playing() {
                self.player.pause();
                self.comment_timeline.reset(seconds_to_ms(self.position));
                self.playback = PlaybackState::Paused;
            } else {
                self.player.play();
                self.playback = PlaybackState::Playing;
            }
        }
        cx.notify();
    }

    #[cfg(target_os = "macos")]
    fn tick_playing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.player.failed() {
            self.playback = PlaybackState::Paused;
            self.status = Some("SoundCloud couldn’t play this track.".into());
            cx.notify();
            return;
        }
        self.position = self.player.position();
        self.comment_timeline.update(
            seconds_to_ms(self.position),
            self.timeline_epoch.elapsed(),
            &self.comments,
        );
        let ratio = self
            .selected
            .as_ref()
            .and_then(|track| track.duration)
            .filter(|value| *value > 0)
            .map_or(0., |duration| {
                clamped_ratio_f32(self.position, ms_to_seconds(duration))
            });
        self.seek_slider
            .update(cx, |slider, cx| slider.set_value(ratio, window, cx));
        if self
            .viewed_track
            .as_ref()
            .is_some_and(|track| self.track_is_selected(track))
        {
            self.detail_seek_slider
                .update(cx, |slider, cx| slider.set_value(ratio, window, cx));
        }
        if let Some(duration) = self.selected.as_ref().and_then(|track| track.duration)
            && self.position > 1.
            && self.position >= ms_to_seconds(duration) - 0.25
            && !self.shift_queue(true, true, cx)
        {
            self.playback = PlaybackState::Paused;
        }
        cx.notify();
    }

    fn tick_clock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .viewed_track
            .as_ref()
            .is_some_and(|track| !self.track_is_selected(track))
            && self.detail_seek_slider.read(cx).value().end() != 0.
        {
            self.detail_seek_slider
                .update(cx, |slider, cx| slider.set_value(0., window, cx));
        }
        if !self.playback.is_playing()
            && !self.playback.is_loading()
            && let Some(track) = self.viewed_track.as_ref()
            && self.track_is_selected(track)
            && let Some(duration) = track.duration.filter(|duration| *duration > 0)
        {
            let ratio = clamped_ratio_f32(self.position, ms_to_seconds(duration));
            if (self.detail_seek_slider.read(cx).value().end() - ratio).abs() > 0.001 {
                self.detail_seek_slider
                    .update(cx, |slider, cx| slider.set_value(ratio, window, cx));
            }
        }
        #[cfg(target_os = "macos")]
        if self.playback.is_playing() {
            self.tick_playing(window, cx);
        }
    }

    pub fn start_clock(window: &Window, cx: &Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(100))
                    .await;
                let alive = this.update_in(cx, |this, window, cx| {
                    this.tick_clock(window, cx);
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }
}
