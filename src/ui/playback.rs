//! Non-visual `PlaybackController` GPUI entity owning audio playback, queue
//! state, play ordering, and the on-demand 10 Hz playback clock.
use std::sync::Arc;
use std::time::{Duration, Instant};

use conv::{ConvUtil as _, FloatError, UnwrapOrInf as _};
use gpui_kit::{Context, EventEmitter, Task};

use super::Generation;
use super::catalog::fetch_track_details;
use super::waveform::{CachedWaveform, CommentTimeline};
use crate::audio::{self, PlayOrder, Player, PlayerError, PreparedStream, RepeatMode};
use crate::soundcloud::{
    Comment, OAuthToken, PlaylistId, QueueEntry, QueueEntryId, SoundCloudClient, Track, TrackId,
};

#[must_use]
pub(super) fn seconds_to_ms(seconds: f64) -> u64 {
    match (seconds.max(0.) * 1000.).approx_as::<u64>() {
        Ok(ms) => ms,
        Err(FloatError::PosOverflow(_)) => u64::MAX,
        Err(FloatError::NegOverflow(_) | FloatError::NotANumber(_)) => 0,
    }
}

#[must_use]
pub(super) fn ms_to_seconds(ms: u64) -> f64 {
    ms.approx_as::<f64>().unwrap_or_inf() / 1000.
}

#[must_use]
pub(super) fn clamped_ratio_f32(numerator: f64, denominator: f64) -> f32 {
    (numerator / denominator)
        .clamp(0., 1.)
        .approx_as::<f32>()
        .unwrap_or_inf()
}

/// Playback lifecycle state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlaybackState {
    #[default]
    Idle,
    Loading {
        play_when_ready: bool,
    },
    Playing,
    Paused,
}

impl PlaybackState {
    #[must_use]
    pub const fn is_playing(self) -> bool {
        matches!(self, Self::Playing)
    }

    #[must_use]
    pub const fn is_loading(self) -> bool {
        matches!(self, Self::Loading { .. })
    }

    #[must_use]
    pub const fn is_active(self) -> bool {
        matches!(
            self,
            Self::Playing
                | Self::Loading {
                    play_when_ready: true
                }
        )
    }
}

/// Events emitted by [`PlaybackController`] after state transitions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaybackEvent {
    TrackChanged,
    StateChanged,
    QueueChanged,
    PositionTick,
    Error(PlayerError),
}

/// GPUI entity owning the audio [`Player`], playback queue, shuffle/repeat
/// order, comment timeline, and on-demand 10 Hz clock.
pub struct PlaybackController {
    client: SoundCloudClient,
    token: Option<OAuthToken>,
    player: Player,
    state: PlaybackState,
    selected: Option<Track>,
    queue: Vec<QueueEntry>,
    next_queue_entry_id: u64,
    queue_index: usize,
    queue_collection: Option<PlaylistId>,
    pending_collection: Option<PlaylistId>,
    queue_favorites_generation: Option<Generation>,
    play_order: PlayOrder,
    position: Duration,
    pending_seek: Option<Duration>,
    waveform: CachedWaveform,
    comments: Arc<[Comment]>,
    comment_timeline: CommentTimeline,
    timeline_epoch: Instant,
    session_history: Vec<Track>,
    volume: f32,
    play_generation: Generation,
    collection_generation: Generation,
    auth_generation: Generation,
    clock_task: Option<Task<()>>,
    load_task: Option<Task<()>>,
    details_task: Option<Task<()>>,
    history_task: Option<Task<()>>,
    collection_task: Option<Task<()>>,
}

impl EventEmitter<PlaybackEvent> for PlaybackController {}

impl PlaybackController {
    #[must_use]
    pub fn new(client: SoundCloudClient) -> Self {
        Self::with_player(client, Player::new())
    }

    #[must_use]
    pub fn with_player(client: SoundCloudClient, player: Player) -> Self {
        Self {
            client,
            token: None,
            player,
            state: PlaybackState::Idle,
            selected: None,
            queue: Vec::new(),
            next_queue_entry_id: 1,
            queue_index: 0,
            queue_collection: None,
            pending_collection: None,
            queue_favorites_generation: None,
            play_order: PlayOrder::default(),
            position: Duration::ZERO,
            pending_seek: None,
            waveform: CachedWaveform::default(),
            comments: Arc::from([]),
            comment_timeline: CommentTimeline::default(),
            timeline_epoch: Instant::now(),
            session_history: Vec::new(),
            volume: 0.8,
            play_generation: Generation::default(),
            collection_generation: Generation::default(),
            auth_generation: Generation::default(),
            clock_task: None,
            load_task: None,
            details_task: None,
            history_task: None,
            collection_task: None,
        }
    }

    // --- Readers ---

    #[must_use]
    pub const fn state(&self) -> PlaybackState {
        self.state
    }

    #[must_use]
    pub const fn selected(&self) -> Option<&Track> {
        self.selected.as_ref()
    }

    #[must_use]
    pub fn queue(&self) -> &[QueueEntry] {
        &self.queue
    }

    #[must_use]
    pub const fn queue_index(&self) -> usize {
        self.queue_index
    }

    #[must_use]
    pub const fn queue_favorites_generation(&self) -> Option<Generation> {
        self.queue_favorites_generation
    }

    #[must_use]
    pub const fn position(&self) -> Duration {
        self.position
    }

    #[must_use]
    pub const fn volume(&self) -> f32 {
        self.volume
    }

    #[must_use]
    pub fn is_track_selected(&self, id: &TrackId) -> bool {
        self.selected.as_ref().is_some_and(|t| &t.id == id)
    }

    #[must_use]
    pub fn is_track_active(&self, id: &TrackId) -> bool {
        self.is_track_selected(id) && self.state.is_active()
    }

    #[must_use]
    pub fn is_collection_active(&self, id: &PlaylistId) -> bool {
        self.pending_collection.as_ref() == Some(id)
            || (self.queue_collection.as_ref() == Some(id) && self.state.is_active())
    }

    #[must_use]
    pub const fn waveform(&self) -> &CachedWaveform {
        &self.waveform
    }

    #[must_use]
    pub fn comments(&self) -> &[Comment] {
        &self.comments
    }

    #[must_use]
    pub const fn active_comment(&self) -> Option<(usize, bool)> {
        self.comment_timeline.active()
    }

    #[must_use]
    pub fn session_history(&self) -> &[Track] {
        &self.session_history
    }

    #[must_use]
    pub const fn is_shuffle(&self) -> bool {
        self.play_order.is_shuffle()
    }

    #[must_use]
    pub const fn repeat_mode(&self) -> RepeatMode {
        self.play_order.repeat_mode()
    }

    #[must_use]
    pub const fn play_generation_id(&self) -> u64 {
        self.play_generation.0
    }

    #[must_use]
    pub const fn is_clock_running(&self) -> bool {
        self.clock_task.is_some()
    }

    // --- Auth & lifecycle ---

    pub fn set_auth_token(&mut self, token: Option<OAuthToken>) {
        self.token = token;
        self.auth_generation.advance();
    }

    pub fn reset_for_sign_out(&mut self, cx: &mut Context<Self>) {
        self.token = None;
        self.clock_task = None;
        self.load_task = None;
        self.details_task = None;
        self.history_task = None;
        self.collection_task = None;
        self.player.stop();
        self.auth_generation.advance();
        self.play_generation.advance();
        self.collection_generation.advance();
        self.state = PlaybackState::Idle;
        self.selected = None;
        self.queue.clear();
        self.queue_index = 0;
        self.queue_collection = None;
        self.pending_collection = None;
        self.queue_favorites_generation = None;
        self.play_order = PlayOrder::default();
        self.position = Duration::ZERO;
        self.pending_seek = None;
        self.waveform = CachedWaveform::default();
        self.comments = Arc::from([]);
        self.comment_timeline = CommentTimeline::default();
        self.session_history.clear();
        cx.emit(PlaybackEvent::TrackChanged);
        cx.emit(PlaybackEvent::QueueChanged);
        cx.emit(PlaybackEvent::StateChanged);
        cx.notify();
    }

    // --- Queue helpers ---

    fn make_queue_entries(&mut self, tracks: Vec<Track>) -> Vec<QueueEntry> {
        tracks
            .into_iter()
            .map(|track| {
                let id = QueueEntryId(self.next_queue_entry_id);
                self.next_queue_entry_id = self.next_queue_entry_id.wrapping_add(1);
                QueueEntry { id, track }
            })
            .collect()
    }

    pub fn append_favorites(
        &mut self,
        generation: Generation,
        tracks: &[Track],
        cx: &mut Context<Self>,
    ) {
        if self.queue_favorites_generation != Some(generation) || tracks.is_empty() {
            return;
        }
        let entries = self.make_queue_entries(tracks.to_vec());
        self.queue.extend(entries);
        cx.emit(PlaybackEvent::QueueChanged);
        cx.notify();
    }

    pub fn cancel_pending_collection(&mut self, cx: &mut Context<Self>) {
        if self.pending_collection.is_some() || self.collection_task.is_some() {
            self.collection_generation.advance();
            self.collection_task = None;
            self.pending_collection = None;
            cx.emit(PlaybackEvent::StateChanged);
            cx.notify();
        }
    }

    // --- Clock lifecycle (runs ONLY while Playing) ---

    fn ensure_clock(&mut self, cx: &Context<Self>) {
        if !self.state.is_playing() || self.clock_task.is_some() {
            return;
        }
        self.clock_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let keep_running = this.update(cx, Self::tick_playing).unwrap_or(false);
                if !keep_running {
                    break;
                }
            }
        }));
    }

    fn stop_clock(&mut self) {
        self.clock_task = None;
    }

    fn tick_playing(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.state.is_playing() {
            self.stop_clock();
            return false;
        }
        if let Some(error) = self.player.take_error() {
            self.state = PlaybackState::Paused;
            self.stop_clock();
            cx.emit(PlaybackEvent::StateChanged);
            cx.emit(PlaybackEvent::Error(error));
            cx.notify();
            return false;
        }
        let pos_secs = self.player.position();
        self.position = Duration::try_from_secs_f64(pos_secs.max(0.)).unwrap_or(Duration::ZERO);
        self.comment_timeline
            .update(seconds_to_ms(pos_secs), self.timeline_epoch.elapsed());
        let reached_end = self.player.finished()
            || self
                .selected
                .as_ref()
                .and_then(|track| track.duration)
                .is_some_and(|duration| {
                    pos_secs > 1. && pos_secs >= ms_to_seconds(duration) - 0.25
                });
        if reached_end {
            if !self.shift_queue(true, true, cx) {
                self.state = PlaybackState::Paused;
                self.stop_clock();
                cx.emit(PlaybackEvent::StateChanged);
                cx.notify();
                return false;
            }
            return self.state.is_playing();
        }
        cx.emit(PlaybackEvent::PositionTick);
        cx.notify();
        true
    }

    // --- Playback commands ---

    pub fn select_queue_entry(&mut self, index: usize, keep_active: bool, cx: &mut Context<Self>) {
        let Some(track) = self.queue.get(index).map(|entry| entry.track.clone()) else {
            return;
        };
        self.cancel_pending_collection(cx);
        self.queue_index = index;
        self.play_order.reset(self.queue.len(), index);
        cx.emit(PlaybackEvent::QueueChanged);
        if keep_active && self.is_track_active(&track.id) {
            return;
        }
        if keep_active && self.is_track_selected(&track.id) {
            self.toggle_playback(cx);
        } else {
            self.play_track(track, cx);
        }
    }

    pub fn play_from_playlist(
        &mut self,
        playlist_id: PlaylistId,
        tracks: &[Track],
        track: Track,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = tracks.iter().position(|item| item.id == track.id) else {
            self.play_from_list(tracks, None, track, cx);
            return;
        };
        self.cancel_pending_collection(cx);
        self.queue = self.make_queue_entries(tracks.to_vec());
        self.queue_collection = Some(playlist_id);
        self.queue_favorites_generation = None;
        self.queue_index = index;
        self.play_order.reset(self.queue.len(), index);
        cx.emit(PlaybackEvent::QueueChanged);
        if self.is_track_active(&track.id) {
            return;
        }
        if self.is_track_selected(&track.id) {
            self.toggle_playback(cx);
        } else {
            self.play_track(track, cx);
        }
    }

    pub fn play_from_list(
        &mut self,
        browse_tracks: &[Track],
        favorites_generation: Option<Generation>,
        track: Track,
        cx: &mut Context<Self>,
    ) {
        self.cancel_pending_collection(cx);
        if self.is_track_selected(&track.id) {
            self.toggle_playback(cx);
            return;
        }
        self.queue_collection = None;
        self.queue_favorites_generation = favorites_generation;
        if browse_tracks.iter().any(|item| item.id == track.id) {
            self.queue = self.make_queue_entries(browse_tracks.to_vec());
        } else if !self.queue.iter().any(|entry| entry.track.id == track.id) {
            self.queue = self.make_queue_entries(vec![track.clone()]);
        }
        self.queue_index = self
            .queue
            .iter()
            .position(|entry| entry.track.id == track.id)
            .unwrap_or(0);
        self.play_order.reset(self.queue.len(), self.queue_index);
        cx.emit(PlaybackEvent::QueueChanged);
        self.play_track(track, cx);
    }

    pub fn toggle_playlist(&mut self, id: &PlaylistId, cx: &mut Context<Self>) {
        if self.pending_collection.as_ref() == Some(id) {
            self.cancel_pending_collection(cx);
            return;
        }
        if self.queue_collection.as_ref() == Some(id) && self.selected.is_some() {
            self.toggle_playback(cx);
            return;
        }
        let Some(token) = self.token.clone() else {
            cx.emit(PlaybackEvent::Error(PlayerError::Api(
                crate::soundcloud::ApiError::Unauthorized,
            )));
            return;
        };
        let generation = self.collection_generation.bump();
        let playlist_id = id.clone();
        self.pending_collection = Some(playlist_id.clone());
        cx.emit(PlaybackEvent::StateChanged);
        let client = self.client.clone();
        self.collection_task = Some(cx.spawn(async move |this, cx| {
            let result = client.playlist(&token, &playlist_id).await;
            let _ = this.update(cx, |this, cx| {
                if this.collection_generation != generation {
                    return;
                }
                this.pending_collection = None;
                match result {
                    Ok(playlist) => {
                        if let Some(first_track) = playlist.tracks.first().cloned() {
                            this.queue_collection = Some(playlist.id);
                            this.queue_favorites_generation = None;
                            this.queue = this.make_queue_entries(playlist.tracks);
                            this.queue_index = 0;
                            this.play_order.reset(this.queue.len(), 0);
                            cx.emit(PlaybackEvent::QueueChanged);
                            this.play_track(first_track, cx);
                        } else {
                            cx.emit(PlaybackEvent::Error(PlayerError::Api(
                                crate::soundcloud::ApiError::NoPlayableStream,
                            )));
                        }
                    }
                    Err(error) => cx.emit(PlaybackEvent::Error(PlayerError::Api(error))),
                }
                cx.emit(PlaybackEvent::StateChanged);
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub fn play_track(&mut self, track: Track, cx: &mut Context<Self>) {
        let Some(token) = self.token.clone() else {
            cx.emit(PlaybackEvent::Error(PlayerError::Api(
                crate::soundcloud::ApiError::Unauthorized,
            )));
            return;
        };
        self.stop_clock();
        self.player.stop();
        self.selected = Some(track.clone());
        self.comments = Arc::from([]);
        self.waveform = CachedWaveform::default();
        self.position = Duration::ZERO;
        self.comment_timeline.set_timestamps(std::iter::empty());
        self.comment_timeline.reset(0);
        self.state = PlaybackState::Loading {
            play_when_ready: true,
        };
        self.pending_seek = None;
        let generation = self.play_generation.bump();
        self.player.set_volume(self.volume);

        let details_client = self.client.clone();
        let details_track = track.clone();
        let details_token = token.clone();
        let duration_ms = track.duration;
        self.details_task = Some(cx.spawn(async move |this, cx| {
            let (samples, comments) =
                fetch_track_details(details_client, details_token, details_track).await;
            let _ = this.update(cx, |this, cx| {
                if this.play_generation == generation {
                    this.comment_timeline.set_timestamps(
                        comments
                            .iter()
                            .enumerate()
                            .filter_map(|(ix, c)| c.timestamp.map(|ts| (ix, ts))),
                    );
                    this.waveform = CachedWaveform::build(&samples, &comments, duration_ms);
                    this.comments = Arc::from(comments);
                    cx.emit(PlaybackEvent::TrackChanged);
                    cx.notify();
                }
            });
        }));

        let stream_client = self.client.clone();
        let history_track = track.clone();
        let history_token = token.clone();
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let result = audio::prepare_track_stream(&stream_client, &token, &track).await;
            let _ = this.update(cx, |this, cx| {
                this.finish_stream_load(generation, result, history_track, history_token, cx);
            });
        }));

        cx.emit(PlaybackEvent::TrackChanged);
        cx.emit(PlaybackEvent::StateChanged);
        cx.notify();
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
            self.state,
            PlaybackState::Loading {
                play_when_ready: true
            }
        );
        self.state = PlaybackState::Idle;
        match result {
            Ok(prepared) => match self.player.play_prepared(prepared) {
                Ok(()) => {
                    if let Some(target) = self.pending_seek.take() {
                        match self.player.seek(target) {
                            Ok(outcome) => {
                                if let Some(actual) = outcome.position() {
                                    self.position = actual;
                                    self.comment_timeline
                                        .reset(seconds_to_ms(actual.as_secs_f64()));
                                }
                            }
                            Err(error) => cx.emit(PlaybackEvent::Error(error)),
                        }
                    }
                    if play_when_ready {
                        self.state = PlaybackState::Playing;
                        self.ensure_clock(cx);
                    } else {
                        self.state = PlaybackState::Paused;
                        self.player.pause();
                        self.stop_clock();
                    }
                    self.record_track_play(history_track, history_token, cx);
                }
                Err(error) => {
                    self.stop_clock();
                    cx.emit(PlaybackEvent::Error(error));
                }
            },
            Err(error) => {
                self.stop_clock();
                cx.emit(PlaybackEvent::Error(error));
            }
        }
        cx.emit(PlaybackEvent::StateChanged);
        cx.notify();
    }

    fn record_track_play(
        &mut self,
        history_track: Track,
        history_token: OAuthToken,
        cx: &Context<Self>,
    ) {
        self.session_history
            .retain(|track| track.id != history_track.id);
        self.session_history.insert(0, history_track.clone());
        let auth_generation = self.auth_generation;
        let client = self.client.clone();
        self.history_task = Some(cx.spawn(async move |this, cx| {
            let result = client.record_play(&history_token, &history_track).await;
            let _ = this.update(cx, |this, cx| {
                if this.auth_generation == auth_generation
                    && let Err(error) = result
                {
                    cx.emit(PlaybackEvent::Error(PlayerError::Api(error)));
                    cx.notify();
                }
            });
        }));
    }

    pub fn seek_fraction(&mut self, fraction: f32, cx: &mut Context<Self>) {
        let Some(duration_ms) = self.selected.as_ref().and_then(|track| track.duration) else {
            return;
        };
        let seconds = f64::from(fraction.clamp(0., 1.)) * ms_to_seconds(duration_ms);
        self.seek_to_ms(seconds_to_ms(seconds), cx);
    }

    pub fn seek_to_ms(&mut self, position_ms: u64, cx: &mut Context<Self>) {
        if self.selected.is_none() {
            return;
        }
        let target = Duration::from_millis(position_ms);
        if self.state.is_loading() {
            self.pending_seek = Some(target);
            self.position = target;
            self.comment_timeline.reset(position_ms);
            cx.emit(PlaybackEvent::PositionTick);
            cx.notify();
            return;
        }
        match self.player.seek(target) {
            Ok(outcome) => {
                if let Some(actual) = outcome.position() {
                    self.position = actual;
                    self.comment_timeline
                        .reset(seconds_to_ms(actual.as_secs_f64()));
                }
                cx.emit(PlaybackEvent::PositionTick);
            }
            Err(error) => {
                cx.emit(PlaybackEvent::Error(error));
            }
        }
        cx.notify();
    }

    pub fn shift_queue(&mut self, forward: bool, automatic: bool, cx: &mut Context<Self>) -> bool {
        let index = if forward {
            self.play_order
                .next(self.queue.len(), self.queue_index, automatic)
        } else {
            self.play_order.previous(self.queue.len(), self.queue_index)
        };
        if let Some((index, track)) =
            index.and_then(|ix| self.queue.get(ix).map(|entry| (ix, entry.track.clone())))
        {
            self.cancel_pending_collection(cx);
            self.queue_index = index;
            cx.emit(PlaybackEvent::QueueChanged);
            self.play_track(track, cx);
            true
        } else {
            false
        }
    }

    pub fn toggle_playback(&mut self, cx: &mut Context<Self>) {
        match self.state {
            PlaybackState::Loading { play_when_ready } => {
                self.state = PlaybackState::Loading {
                    play_when_ready: !play_when_ready,
                };
            }
            PlaybackState::Idle => {
                if let Some(track) = self.selected.clone() {
                    self.play_track(track, cx);
                    return;
                }
            }
            PlaybackState::Playing if self.selected.is_some() => {
                self.player.pause();
                self.comment_timeline
                    .reset(seconds_to_ms(self.position.as_secs_f64()));
                self.state = PlaybackState::Paused;
                self.stop_clock();
            }
            PlaybackState::Paused if self.selected.is_some() => {
                self.player.play();
                self.state = PlaybackState::Playing;
                self.ensure_clock(cx);
            }
            PlaybackState::Playing | PlaybackState::Paused => {}
        }
        cx.emit(PlaybackEvent::StateChanged);
        cx.notify();
    }

    pub fn set_volume(&mut self, volume: f32, cx: &mut Context<Self>) {
        self.volume = volume.clamp(0., 1.);
        self.player.set_volume(self.volume);
        cx.notify();
    }

    pub fn toggle_shuffle(&mut self, cx: &mut Context<Self>) {
        self.play_order
            .toggle_shuffle(self.queue.len(), self.queue_index);
        cx.emit(PlaybackEvent::StateChanged);
        cx.notify();
    }

    pub fn cycle_repeat(&mut self, cx: &mut Context<Self>) {
        self.play_order.cycle_repeat();
        cx.emit(PlaybackEvent::StateChanged);
        cx.notify();
    }
}
