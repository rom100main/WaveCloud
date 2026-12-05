use std::collections::VecDeque;

const MIN_HISTORY_CAP: usize = 256;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RepeatMode {
    #[default]
    Off,
    Queue,
    One,
}

impl RepeatMode {
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Off => Self::Queue,
            Self::Queue => Self::One,
            Self::One => Self::Off,
        }
    }
}

pub struct PlayOrder {
    shuffle: bool,
    repeat: RepeatMode,
    history: VecDeque<usize>,
    cursor: usize,
    remaining: Vec<usize>,
    known_len: usize,
    rng: fastrand::Rng,
}

impl Default for PlayOrder {
    fn default() -> Self {
        Self {
            shuffle: false,
            repeat: RepeatMode::Off,
            history: VecDeque::new(),
            cursor: 0,
            remaining: Vec::new(),
            known_len: 0,
            rng: fastrand::Rng::new(),
        }
    }
}

impl PlayOrder {
    #[cfg(test)]
    #[must_use]
    pub fn with_seed(seed: u64) -> Self {
        Self {
            rng: fastrand::Rng::with_seed(seed),
            ..Self::default()
        }
    }

    #[must_use]
    pub const fn is_shuffle(&self) -> bool {
        self.shuffle
    }

    #[must_use]
    pub const fn repeat_mode(&self) -> RepeatMode {
        self.repeat
    }

    pub const fn cycle_repeat(&mut self) -> RepeatMode {
        self.repeat = self.repeat.next();
        self.repeat
    }

    /// Reset after replacing a queue or explicitly selecting a track.
    pub fn reset(&mut self, len: usize, current: usize) {
        self.known_len = len;
        self.history.clear();
        self.remaining = (0..len).filter(|index| *index != current).collect();
        if current < len {
            self.history.push_back(current);
        }
        self.cursor = 0;
    }

    pub fn toggle_shuffle(&mut self, len: usize, current: usize) {
        self.shuffle = !self.shuffle;
        self.reset(len, current);
    }

    fn include_appended(&mut self, len: usize, current: usize) {
        if len < self.known_len || self.history.get(self.cursor) != Some(&current) {
            self.reset(len, current);
        } else {
            self.remaining.extend(self.known_len..len);
            self.known_len = len;
        }
    }

    fn push_history(&mut self, index: usize, len: usize) {
        let cap = len.saturating_mul(2).max(MIN_HISTORY_CAP);
        while self.history.len() >= cap {
            let _ = self.history.pop_front();
        }
        self.history.push_back(index);
        self.cursor = self.history.len().saturating_sub(1);
    }

    pub fn next(&mut self, len: usize, current: usize, automatic: bool) -> Option<usize> {
        if current >= len {
            return None;
        }
        if automatic && self.repeat == RepeatMode::One {
            return Some(current);
        }
        if !self.shuffle {
            return current
                .checked_add(1)
                .filter(|&next| next < len)
                .or_else(|| (self.repeat == RepeatMode::Queue).then_some(0));
        }

        self.include_appended(len, current);
        if let Some(next_cursor) = self.cursor.checked_add(1)
            && let Some(&index) = self.history.get(next_cursor)
        {
            self.cursor = next_cursor;
            return Some(index);
        }
        if self.remaining.is_empty() && self.repeat == RepeatMode::Queue {
            self.remaining = (0..len).filter(|index| *index != current).collect();
            if self.remaining.is_empty() {
                return Some(current);
            }
        }
        if self.remaining.is_empty() {
            return None;
        }
        let slot = self.rng.usize(..self.remaining.len());
        let next = self.remaining.swap_remove(slot);
        self.push_history(next, len);
        Some(next)
    }

    pub fn previous(&mut self, len: usize, current: usize) -> Option<usize> {
        if current >= len {
            return None;
        }
        if !self.shuffle {
            return current.checked_sub(1).or_else(|| {
                (self.repeat == RepeatMode::Queue)
                    .then(|| len.checked_sub(1))
                    .flatten()
            });
        }
        self.include_appended(len, current);
        let previous_cursor = self.cursor.checked_sub(1)?;
        let &index = self.history.get(previous_cursor)?;
        self.cursor = previous_cursor;
        Some(index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeat_modes_handle_end_and_manual_navigation() {
        let mut order = PlayOrder::with_seed(7);
        assert_eq!(order.next(3, 2, true), None);
        assert_eq!(order.cycle_repeat(), RepeatMode::Queue);
        assert_eq!(order.next(3, 2, true), Some(0));
        assert_eq!(order.previous(3, 0), Some(2));
        assert_eq!(order.cycle_repeat(), RepeatMode::One);
        assert_eq!(order.next(3, 1, true), Some(1));
        assert_eq!(order.next(3, 1, false), Some(2));
        assert_eq!(order.cycle_repeat(), RepeatMode::Off);
        assert_eq!(order.next(0, 0, true), None);
    }

    #[test]
    fn shuffle_visits_each_track_deterministically_and_bounds_history() {
        let mut order = PlayOrder::with_seed(42);
        order.toggle_shuffle(4, 0);
        let mut current = 0;
        let mut seen = vec![current];
        for _ in 0..3 {
            let next = order.next(4, current, true);
            assert!(next.is_some());
            if let Some(next) = next {
                current = next;
                assert!(!seen.contains(&current));
                seen.push(current);
            }
        }
        assert_eq!(order.next(4, current, true), None);
        let previous = order.previous(4, current);
        assert!(previous.is_some());
        if let Some(previous) = previous {
            assert_eq!(order.next(4, previous, false), Some(current));
        }
        assert_eq!(order.next(5, current, true), Some(4));
        order.cycle_repeat();
        for _ in 0..400 {
            if let Some(next) = order.next(5, current, true) {
                current = next;
            }
        }
        assert!(order.history.len() <= MIN_HISTORY_CAP);
    }
}
