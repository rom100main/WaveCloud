use super::{Page, SoundCumulus};
use crate::api::{self, Playlist, Track};
use gpui_kit::*;

impl SoundCumulus {
    pub(super) fn toggle_playlist(&mut self, playlist: Playlist, cx: &mut Context<Self>) {
        let key = playlist.key();
        if self.pending_collection.as_deref() == Some(&key) {
            self.collection_generation += 1;
            self.pending_collection = None;
            cx.notify();
            return;
        }
        if self.queue_collection.as_deref() == Some(&key) && self.selected.is_some() {
            self.toggle_playback(cx);
            return;
        }
        self.collection_generation += 1;
        let generation = self.collection_generation;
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
                    Ok(playlist) if !playlist.tracks.is_empty() => {
                        this.queue_collection = Some(playlist.key());
                        this.queue_favorites_generation = None;
                        this.queue = playlist.tracks;
                        this.queue_index = 0;
                        this.play_order.reset(this.queue.len(), this.queue_index);
                        this.play_track(this.queue[0].clone(), cx);
                    }
                    Ok(_) => this.status = Some("This playlist has no playable tracks.".into()),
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
        self.track_is_selected(track)
            && (self.playing || (self.player_loading && self.play_when_ready))
    }

    pub(super) fn play_from_list(&mut self, track: Track, cx: &mut Context<Self>) {
        self.collection_generation += 1;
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
        self.playing = false;
        self.player_loading = true;
        self.play_when_ready = true;
        self.stream_ready = false;
        self.pending_seek = None;
        self.status = None;
        self.play_generation += 1;
        let generation = self.play_generation;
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
                if this.play_generation != generation {
                    return;
                }
                this.player_loading = false;
                match result {
                    #[cfg(target_os = "macos")]
                    Ok(url) => match this.player.play_url(&url) {
                        Ok(()) => {
                            this.stream_ready = true;
                            if let Some(timestamp) = this.pending_seek.take() {
                                this.player.seek(timestamp as f64 / 1000.);
                                this.position = timestamp as f64 / 1000.;
                            }
                            this.playing = this.play_when_ready;
                            if !this.play_when_ready {
                                this.player.pause();
                            }
                            this.session_history
                                .retain(|track| track.key() != history_track.key());
                            this.session_history.insert(0, history_track.clone());
                            let history = cx.background_spawn(async move {
                                api::record_play(&history_token, &history_track)
                            });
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
                        Err(error) => this.status = Some(error),
                    },
                    #[cfg(not(target_os = "macos"))]
                    Ok(_) => this.status = Some("Playback currently requires macOS.".into()),
                    Err(error) => this.status = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn seek_fraction(&mut self, fraction: f32, cx: &mut Context<Self>) {
        if let Some(duration) = self.selected.as_ref().and_then(|track| track.duration) {
            let position = f64::from(fraction.clamp(0., 1.)) * duration as f64 / 1000.;
            #[cfg(target_os = "macos")]
            if !self.player_loading {
                self.player.seek(position);
            }
            if self.player_loading {
                self.pending_seek = Some((position * 1000.) as u64);
            }
            self.position = position;
            self.comment_timeline.reset((position * 1000.) as u64);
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
            let fraction = (timestamp as f64 / duration as f64).clamp(0., 1.) as f32;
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
            self.collection_generation += 1;
            self.pending_collection = None;
            self.queue_index = index;
            self.play_track(track, cx);
            true
        } else {
            false
        }
    }

    pub(super) fn toggle_playback(&mut self, cx: &mut Context<Self>) {
        if self.player_loading {
            self.play_when_ready = !self.play_when_ready;
            cx.notify();
            return;
        }
        if !self.stream_ready
            && let Some(track) = self.selected.clone()
        {
            self.play_track(track, cx);
            return;
        }
        #[cfg(target_os = "macos")]
        if self.selected.is_some() && !self.player_loading {
            if self.playing {
                self.player.pause();
                self.comment_timeline.reset((self.position * 1000.) as u64);
            } else {
                self.player.play();
            }
            self.playing = !self.playing;
        }
        cx.notify();
    }

    pub fn start_clock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(100))
                    .await;
                let alive = this.update_in(cx, |this, window, cx| {
                    if this
                        .viewed_track
                        .as_ref()
                        .is_some_and(|track| !this.track_is_selected(track))
                        && this.detail_seek_slider.read(cx).value().end() != 0.
                    {
                        this.detail_seek_slider
                            .update(cx, |slider, cx| slider.set_value(0., window, cx));
                    }
                    if !this.playing
                        && !this.player_loading
                        && let Some(track) = this.viewed_track.as_ref()
                        && this.track_is_selected(track)
                        && let Some(duration) = track.duration.filter(|duration| *duration > 0)
                    {
                        let ratio =
                            (this.position / (duration as f64 / 1000.)).clamp(0., 1.) as f32;
                        if (this.detail_seek_slider.read(cx).value().end() - ratio).abs() > 0.001 {
                            this.detail_seek_slider
                                .update(cx, |slider, cx| slider.set_value(ratio, window, cx));
                        }
                    }
                    #[cfg(target_os = "macos")]
                    if this.playing {
                        if this.player.failed() {
                            this.playing = false;
                            this.status = Some("SoundCloud couldn’t play this track.".into());
                            cx.notify();
                            return;
                        }
                        this.position = this.player.position();
                        this.comment_timeline.update(
                            (this.position * 1000.) as u64,
                            this.timeline_epoch.elapsed(),
                            &this.comments,
                        );
                        let ratio = this
                            .selected
                            .as_ref()
                            .and_then(|track| track.duration)
                            .filter(|value| *value > 0)
                            .map(|duration| {
                                (this.position / (duration as f64 / 1000.)).clamp(0., 1.) as f32
                            })
                            .unwrap_or(0.);
                        this.seek_slider
                            .update(cx, |slider, cx| slider.set_value(ratio, window, cx));
                        if this
                            .viewed_track
                            .as_ref()
                            .is_some_and(|track| this.track_is_selected(track))
                        {
                            this.detail_seek_slider
                                .update(cx, |slider, cx| slider.set_value(ratio, window, cx));
                        }
                        if let Some(duration) =
                            this.selected.as_ref().and_then(|track| track.duration)
                            && this.position > 1.
                            && this.position >= duration as f64 / 1000. - 0.25
                            && !this.shift_queue(true, true, cx)
                        {
                            this.playing = false;
                        }
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }
}
