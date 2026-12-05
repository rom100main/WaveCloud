//! Audio output device seam (`AudioOutput`), production `RodioOutput`, and
//! headless `FakeAudioOutput` for deterministic testing.
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::PlayerError;

/// Boxed audio sample source accepted by [`AudioOutput`].
pub type BoxedAudioSource = Box<dyn rodio::Source + Send>;

/// Abstraction over hardware audio playback.
pub trait AudioOutput: Send {
    /// Replaces the currently playing audio source with `source`.
    ///
    /// # Errors
    /// Returns [`PlayerError::AudioDeviceUnavailable`] if the output device cannot be opened.
    fn play_source(&mut self, source: BoxedAudioSource, paused: bool) -> Result<(), PlayerError>;

    fn play(&self);
    fn pause(&self);
    fn stop(&mut self);
    fn position(&self) -> Duration;
    fn set_volume(&mut self, volume: f32);

    /// Attempts to seek within the currently attached audio source, returning
    /// `true` if the seek succeeded.
    fn try_seek(&self, target: Duration) -> bool;

    fn is_empty(&self) -> bool;
    fn is_paused(&self) -> bool;
}

/// Production [`AudioOutput`] backed by `rodio`.
pub struct RodioOutput {
    sink: Option<rodio::MixerDeviceSink>,
    player: Option<rodio::Player>,
    volume: f32,
}

impl Default for RodioOutput {
    fn default() -> Self {
        Self::new()
    }
}

impl RodioOutput {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            sink: None,
            player: None,
            volume: 0.8,
        }
    }

    fn ensure_sink(&mut self) -> Result<&rodio::MixerDeviceSink, PlayerError> {
        if self.sink.is_none() {
            let mut sink = rodio::DeviceSinkBuilder::open_default_sink()
                .map_err(|_| PlayerError::AudioDeviceUnavailable)?;
            sink.log_on_drop(false);
            self.sink = Some(sink);
        }
        self.sink
            .as_ref()
            .ok_or(PlayerError::AudioDeviceUnavailable)
    }
}

impl AudioOutput for RodioOutput {
    fn play_source(&mut self, source: BoxedAudioSource, paused: bool) -> Result<(), PlayerError> {
        let volume = self.volume;
        let next = rodio::Player::connect_new(self.ensure_sink()?.mixer());
        next.set_volume(volume);
        if paused {
            next.pause();
        }
        next.append(source);
        if let Some(previous) = self.player.replace(next) {
            previous.stop();
        }
        Ok(())
    }

    fn play(&self) {
        if let Some(player) = &self.player {
            player.play();
        }
    }

    fn pause(&self) {
        if let Some(player) = &self.player {
            player.pause();
        }
    }

    fn stop(&mut self) {
        if let Some(player) = self.player.take() {
            player.stop();
        }
    }

    fn position(&self) -> Duration {
        self.player
            .as_ref()
            .map_or(Duration::ZERO, rodio::Player::get_pos)
    }

    fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0., 1.);
        if let Some(player) = &self.player {
            player.set_volume(self.volume);
        }
    }

    fn try_seek(&self, target: Duration) -> bool {
        self.player
            .as_ref()
            .is_some_and(|player| player.try_seek(target).is_ok())
    }

    fn is_empty(&self) -> bool {
        self.player.as_ref().is_some_and(rodio::Player::empty)
    }

    fn is_paused(&self) -> bool {
        self.player.as_ref().is_some_and(rodio::Player::is_paused)
    }
}

impl Drop for RodioOutput {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Configurable test behavior flags for [`FakeAudioOutput`].
#[derive(Clone, Copy, Debug)]
pub struct FakeAudioBehavior {
    pub seek_succeeds: bool,
    pub fail_play_source: bool,
}

impl Default for FakeAudioBehavior {
    fn default() -> Self {
        Self {
            seek_succeeds: true,
            fail_play_source: false,
        }
    }
}

/// Shared observable state for [`FakeAudioOutput`].
#[derive(Debug)]
pub struct FakeAudioState {
    pub position: Duration,
    pub empty: bool,
    pub paused: bool,
    pub behavior: FakeAudioBehavior,
    pub volume: f32,
    pub play_source_count: usize,
    pub play_count: usize,
    pub pause_count: usize,
    pub stop_count: usize,
    pub seek_targets: Vec<Duration>,
}

impl Default for FakeAudioState {
    fn default() -> Self {
        Self {
            position: Duration::ZERO,
            empty: false,
            paused: false,
            behavior: FakeAudioBehavior::default(),
            volume: 0.8,
            play_source_count: 0,
            play_count: 0,
            pause_count: 0,
            stop_count: 0,
            seek_targets: Vec::new(),
        }
    }
}

/// Headless [`AudioOutput`] for unit and integration tests without audio hardware.
#[derive(Clone, Default)]
pub struct FakeAudioOutput {
    state: Arc<Mutex<FakeAudioState>>,
}

impl FakeAudioOutput {
    #[must_use]
    pub fn new() -> (Self, Arc<Mutex<FakeAudioState>>) {
        let state = Arc::new(Mutex::new(FakeAudioState::default()));
        (
            Self {
                state: Arc::clone(&state),
            },
            state,
        )
    }
}

impl AudioOutput for FakeAudioOutput {
    fn play_source(&mut self, _source: BoxedAudioSource, paused: bool) -> Result<(), PlayerError> {
        let Ok(mut state) = self.state.lock() else {
            return Err(PlayerError::AudioDeviceUnavailable);
        };
        if state.behavior.fail_play_source {
            return Err(PlayerError::AudioDeviceUnavailable);
        }
        state.play_source_count = state.play_source_count.saturating_add(1);
        state.paused = paused;
        state.empty = false;
        state.position = Duration::ZERO;
        Ok(())
    }

    fn play(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.play_count = state.play_count.saturating_add(1);
            state.paused = false;
        }
    }

    fn pause(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.pause_count = state.pause_count.saturating_add(1);
            state.paused = true;
        }
    }

    fn stop(&mut self) {
        if let Ok(mut state) = self.state.lock() {
            state.stop_count = state.stop_count.saturating_add(1);
            state.empty = true;
            state.paused = false;
            state.position = Duration::ZERO;
        }
    }

    fn position(&self) -> Duration {
        self.state
            .lock()
            .map_or(Duration::ZERO, |state| state.position)
    }

    fn set_volume(&mut self, volume: f32) {
        if let Ok(mut state) = self.state.lock() {
            state.volume = volume.clamp(0., 1.);
        }
    }

    fn try_seek(&self, target: Duration) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        state.seek_targets.push(target);
        if state.behavior.seek_succeeds {
            state.position = target;
            true
        } else {
            false
        }
    }

    fn is_empty(&self) -> bool {
        self.state.lock().map_or(true, |state| state.empty)
    }

    fn is_paused(&self) -> bool {
        self.state.lock().is_ok_and(|state| state.paused)
    }
}
