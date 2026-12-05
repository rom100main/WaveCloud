use super::catalog::fetch_track_details;
use super::{Generation, LibraryTab, Page, PlaybackState, SoundCumulus};
use crate::audio::{self, PlayerError, PreparedStream};
use crate::soundcloud::{OAuthToken, PlaylistId, Track};
use conv::{ConvUtil as _, FloatError, UnwrapOrInf as _};
use gpui_kit::{Context, Window};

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
    pub(super) fn cancel_pending_collection(&mut self) {
        self.collection_generation.bump();
        self.collection_task = None;
        self.session.pending_collection = None;
    }

    pub(super) fn track_is_selected(&self, track: &Track) -> bool {
        self.session
            .selected
            .as_ref()
            .is_some_and(|selected| selected.id == track.id)
    }

    pub(super) fn viewed_is_selected(&self) -> bool {
        self.browse
            .page
            .viewed_track()
            .is_some_and(|viewed| self.track_is_selected(viewed))
    }

    pub(super) fn track_is_active(&self, track: &Track) -> bool {
        self.track_is_selected(track) && self.session.playback.is_active()
    }

    pub(super) fn set_seek_sliders(&self, value: f32, window: &mut Window, cx: &mut Context<Self>) {
        self.seek_slider
            .update(cx, |slider, cx| slider.set_value(value, window, cx));
        if self.viewed_is_selected() {
            self.detail_seek_slider
                .update(cx, |slider, cx| slider.set_value(value, window, cx));
        }
    }

    pub(super) fn ensure_viewed_track_playing(&mut self, cx: &mut Context<Self>) {
        if let Some(track) = self.browse.page.viewed_track().cloned()
            && !self.track_is_selected(&track)
        {
            self.play_from_list(track, cx);
        }
    }

    pub(super) fn select_queue_track(
        &mut self,
        index: usize,
        track: Track,
        keep_active: bool,
        cx: &mut Context<Self>,
    ) {
        self.cancel_pending_collection();
        self.session.queue_index = index;
        self.session
            .play_order
            .reset(self.session.queue.len(), index);
        if keep_active && self.track_is_active(&track) {
            return;
        }
        if keep_active && self.track_is_selected(&track) {
            self.toggle_playback(cx);
        } else {
            self.play_track(track, cx);
        }
    }

    pub(super) fn toggle_playlist(&mut self, id: &PlaylistId, cx: &mut Context<Self>) {
        if self.session.pending_collection.as_ref() == Some(id) {
            self.cancel_pending_collection();
            cx.notify();
            return;
        }
        if self.session.queue_collection.as_ref() == Some(id) && self.session.selected.is_some() {
            self.toggle_playback(cx);
            return;
        }
        let Some(token) = self.require_token(cx) else {
            return;
        };
        let generation = self.collection_generation.bump();
        let playlist_id = id.clone();
        self.session.pending_collection = Some(playlist_id.clone());
        self.session.status = None;
        let client = self.client.clone();
        self.collection_task = Some(cx.spawn(async move |this, cx| {
            let result = client.playlist(&token, &playlist_id).await;
            let _ = this.update(cx, |this, cx| {
                if this.collection_generation != generation {
                    return;
                }
                this.session.pending_collection = None;
                match result {
                    Ok(playlist) => {
                        if let Some(first_track) = playlist.tracks.first().cloned() {
                            this.session.queue_collection = Some(playlist.id);
                            this.session.queue_favorites_generation = None;
                            this.session.queue = playlist.tracks;
                            this.session.queue_index = 0;
                            this.session.play_order.reset(this.session.queue.len(), 0);
                            this.play_track(first_track, cx);
                        } else {
                            this.session.status =
                                Some("This playlist has no playable tracks.".into());
                        }
                    }
                    Err(error) => this.session.status = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn play_from_list(&mut self, track: Track, cx: &mut Context<Self>) {
        self.cancel_pending_collection();
        if self.track_is_selected(&track) {
            self.toggle_playback(cx);
            return;
        }
        self.session.queue_collection = None;
        self.session.queue_favorites_generation = (self.browse.page == Page::Library
            && self.browse.library_tab == LibraryTab::Favorites
            && self.browse.loading)
            .then_some(self.request_generation)
            .or_else(|| {
                (matches!(self.browse.page, Page::Track(_))
                    && self.browse.viewed_favorites_generation == Some(self.request_generation))
                .then_some(self.request_generation)
            });
        if self.browse.tracks.iter().any(|item| item.id == track.id) {
            self.session.queue = self.browse.tracks.clone();
        } else if !self.session.queue.iter().any(|item| item.id == track.id) {
            self.session.queue = vec![track.clone()];
        }
        self.session.queue_index = self
            .session
            .queue
            .iter()
            .position(|item| item.id == track.id)
            .unwrap_or(0);
        self.session
            .play_order
            .reset(self.session.queue.len(), self.session.queue_index);
        self.play_track(track, cx);
    }

    fn finish_stream_load(
        &mut self,
        generation: Generation,
        result: Result<PreparedStream, PlayerError>,
        history_track: Track,
        history_token: OAuthToken,
        cx: &mut Context<Self>,
    ) {
        if self.play_generation != generation {
            if let Ok(prepared) = result {
                prepared.cancel();
            }
            return;
        }
        let play_when_ready = matches!(
            self.session.playback,
            PlaybackState::Loading {
                play_when_ready: true
            }
        );
        self.session.playback = PlaybackState::Idle;
        match result {
            Ok(prepared) => match self.player.play_prepared(prepared) {
                Ok(()) => {
                    if let Some(timestamp) = self.session.pending_seek.take() {
                        let target = std::time::Duration::from_millis(timestamp);
                        match self.player.seek(target) {
                            Ok(outcome) => {
                                if let Some(actual) = outcome.position() {
                                    self.session.position = actual.as_secs_f64();
                                    self.comment_timeline
                                        .reset(seconds_to_ms(self.session.position));
                                }
                            }
                            Err(error) => self.session.status = Some(error.to_string()),
                        }
                    }
                    if play_when_ready {
                        self.session.playback = PlaybackState::Playing;
                    } else {
                        self.session.playback = PlaybackState::Paused;
                        self.player.pause();
                    }
                    self.record_track_play(history_track, history_token, cx);
                }
                Err(error) => self.session.status = Some(error.to_string()),
            },
            Err(error) => self.session.status = Some(error.to_string()),
        }
        cx.notify();
    }

    fn record_track_play(
        &mut self,
        history_track: Track,
        history_token: OAuthToken,
        cx: &Context<Self>,
    ) {
        self.session
            .session_history
            .retain(|track| track.id != history_track.id);
        self.session
            .session_history
            .insert(0, history_track.clone());
        let auth_generation = self.auth_generation;
        let client = self.client.clone();
        self.play_history_task = Some(cx.spawn(async move |this, cx| {
            let result = client.record_play(&history_token, &history_track).await;
            let _ = this.update(cx, |this, cx| {
                if this.auth_generation == auth_generation
                    && let Err(error) = result
                {
                    this.session.status = Some(error.to_string());
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn play_track(&mut self, track: Track, cx: &mut Context<Self>) {
        let Some(token) = self.require_token(cx) else {
            return;
        };
        if matches!(self.browse.page, Page::Track(_))
            && self.viewed_is_selected()
            && !self.track_is_selected(&track)
        {
            self.set_viewed_track(track.clone(), cx);
        }
        self.player.stop();
        self.session.selected = Some(track.clone());
        self.session.comments.clear();
        self.session.waveform.clear();
        self.session.position = 0.;
        self.comment_timeline.set_timestamps(std::iter::empty());
        self.comment_timeline.reset(0);
        self.session.playback = PlaybackState::Loading {
            play_when_ready: true,
        };
        self.session.pending_seek = None;
        self.session.status = None;
        let generation = self.play_generation.bump();
        self.player
            .set_volume(self.volume_slider.read(cx).value().end());
        let details_client = self.client.clone();
        let details_track = track.clone();
        let details_token = token.clone();
        self.play_details_task = Some(cx.spawn(async move |this, cx| {
            let (waveform, comments) =
                fetch_track_details(details_client, details_token, details_track).await;
            let _ = this.update(cx, |this, cx| {
                if this.play_generation == generation {
                    this.comment_timeline.set_timestamps(
                        comments
                            .iter()
                            .enumerate()
                            .filter_map(|(ix, comment)| comment.timestamp.map(|ts| (ix, ts))),
                    );
                    this.session.waveform = waveform;
                    this.session.comments = comments;
                    cx.notify();
                }
            });
        }));
        let stream_client = self.client.clone();
        let history_track = track.clone();
        let history_token = token.clone();
        self.play_task = Some(cx.spawn(async move |this, cx| {
            let result = audio::prepare_track_stream(&stream_client, &token, &track).await;
            let _ = this.update(cx, |this, cx| {
                this.finish_stream_load(generation, result, history_track, history_token, cx);
            });
        }));
        cx.notify();
    }

    pub(super) fn seek_fraction(&mut self, fraction: f32, cx: &mut Context<Self>) {
        if let Some(duration) = self
            .session
            .selected
            .as_ref()
            .and_then(|track| track.duration)
        {
            let position = f64::from(fraction.clamp(0., 1.)) * ms_to_seconds(duration);
            let position_ms = seconds_to_ms(position);
            if self.session.playback.is_loading() {
                self.session.pending_seek = Some(position_ms);
                self.session.position = position;
                self.comment_timeline.reset(position_ms);
            } else {
                let target = std::time::Duration::from_millis(position_ms);
                match self.player.seek(target) {
                    Ok(outcome) => {
                        if let Some(actual) = outcome.position() {
                            self.session.position = actual.as_secs_f64();
                            self.comment_timeline
                                .reset(seconds_to_ms(self.session.position));
                        }
                    }
                    Err(error) => {
                        self.session.status = Some(error.to_string());
                    }
                }
            }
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
        if detail {
            self.ensure_viewed_track_playing(cx);
        }
        if let Some(duration) = self
            .session
            .selected
            .as_ref()
            .and_then(|track| track.duration)
            .filter(|&d| d > 0)
        {
            let fraction = clamped_ratio_f32(
                timestamp.approx_as::<f64>().unwrap_or_inf(),
                duration.approx_as::<f64>().unwrap_or_inf(),
            );
            self.seek_fraction(fraction, cx);
            self.set_seek_sliders(fraction, window, cx);
        }
    }

    pub(super) fn shift_queue(
        &mut self,
        forward: bool,
        automatic: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let index = if forward {
            self.session.play_order.next(
                self.session.queue.len(),
                self.session.queue_index,
                automatic,
            )
        } else {
            self.session
                .play_order
                .previous(self.session.queue.len(), self.session.queue_index)
        };
        if let Some((index, track)) = index.and_then(|index| {
            self.session
                .queue
                .get(index)
                .cloned()
                .map(|track| (index, track))
        }) {
            self.cancel_pending_collection();
            self.session.queue_index = index;
            self.play_track(track, cx);
            true
        } else {
            false
        }
    }

    pub(super) fn toggle_playback(&mut self, cx: &mut Context<Self>) {
        match self.session.playback {
            PlaybackState::Loading { play_when_ready } => {
                self.session.playback = PlaybackState::Loading {
                    play_when_ready: !play_when_ready,
                };
            }
            PlaybackState::Idle => {
                if let Some(track) = self.session.selected.clone() {
                    self.play_track(track, cx);
                    return;
                }
            }
            PlaybackState::Playing if self.session.selected.is_some() => {
                self.player.pause();
                self.comment_timeline
                    .reset(seconds_to_ms(self.session.position));
                self.session.playback = PlaybackState::Paused;
            }
            PlaybackState::Paused if self.session.selected.is_some() => {
                self.player.play();
                self.session.playback = PlaybackState::Playing;
            }
            PlaybackState::Playing | PlaybackState::Paused => {}
        }
        cx.notify();
    }

    fn tick_playing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(error) = self.player.take_error() {
            self.session.playback = PlaybackState::Paused;
            self.session.status = Some(error.to_string());
            cx.notify();
            return;
        }
        self.session.position = self.player.position();
        self.comment_timeline.update(
            seconds_to_ms(self.session.position),
            self.timeline_epoch.elapsed(),
        );
        let ratio = self
            .session
            .selected
            .as_ref()
            .and_then(|track| track.duration)
            .filter(|&value| value > 0)
            .map_or(0., |duration| {
                clamped_ratio_f32(self.session.position, ms_to_seconds(duration))
            });
        self.set_seek_sliders(ratio, window, cx);
        let reached_end = self.player.finished()
            || self
                .session
                .selected
                .as_ref()
                .and_then(|track| track.duration)
                .is_some_and(|duration| {
                    self.session.position > 1.
                        && self.session.position >= ms_to_seconds(duration) - 0.25
                });
        if reached_end && !self.shift_queue(true, true, cx) {
            self.session.playback = PlaybackState::Paused;
        }
        cx.notify();
    }

    fn tick_clock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.browse.page.viewed_track().is_some()
            && !self.viewed_is_selected()
            && self.detail_seek_slider.read(cx).value().end() != 0.
        {
            self.detail_seek_slider
                .update(cx, |slider, cx| slider.set_value(0., window, cx));
        }
        if !self.session.playback.is_playing()
            && !self.session.playback.is_loading()
            && self.viewed_is_selected()
            && let Some(duration) = self
                .browse
                .page
                .viewed_track()
                .and_then(|track| track.duration)
                .filter(|&d| d > 0)
        {
            let ratio = clamped_ratio_f32(self.session.position, ms_to_seconds(duration));
            if (self.detail_seek_slider.read(cx).value().end() - ratio).abs() > 0.001 {
                self.detail_seek_slider
                    .update(cx, |slider, cx| slider.set_value(ratio, window, cx));
            }
        }
        if self.session.playback.is_playing() {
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
