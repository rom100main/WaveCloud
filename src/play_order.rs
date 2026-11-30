#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RepeatMode {
    #[default]
    Off,
    Queue,
    One,
}

impl RepeatMode {
    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::Queue,
            Self::Queue => Self::One,
            Self::One => Self::Off,
        }
    }
}

#[derive(Default)]
pub struct PlayOrder {
    pub shuffle: bool,
    pub repeat: RepeatMode,
    history: Vec<usize>,
    cursor: usize,
    remaining: Vec<usize>,
    known_len: usize,
}

impl PlayOrder {
    /// Reset after replacing a queue or explicitly selecting a track.
    pub fn reset(&mut self, len: usize, current: usize) {
        self.known_len = len;
        self.history.clear();
        self.remaining = (0..len).filter(|index| *index != current).collect();
        if current < len {
            self.history.push(current);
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

    pub fn next(&mut self, len: usize, current: usize, automatic: bool) -> Option<usize> {
        if current >= len {
            return None;
        }
        if automatic && self.repeat == RepeatMode::One {
            return Some(current);
        }
        if !self.shuffle {
            return if current + 1 < len {
                Some(current + 1)
            } else if self.repeat == RepeatMode::Queue {
                Some(0)
            } else {
                None
            };
        }

        self.include_appended(len, current);
        if self.cursor + 1 < self.history.len() {
            self.cursor += 1;
            return Some(self.history[self.cursor]);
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
        let slot = rand::random_range(0..self.remaining.len());
        let next = self.remaining.swap_remove(slot);
        self.history.push(next);
        self.cursor += 1;
        Some(next)
    }

    pub fn previous(&mut self, len: usize, current: usize) -> Option<usize> {
        if current >= len {
            return None;
        }
        if !self.shuffle {
            return if current > 0 {
                Some(current - 1)
            } else if self.repeat == RepeatMode::Queue {
                Some(len - 1)
            } else {
                None
            };
        }
        self.include_appended(len, current);
        if self.cursor == 0 {
            None
        } else {
            self.cursor -= 1;
            Some(self.history[self.cursor])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeat_modes_handle_end_and_manual_navigation() {
        let mut order = PlayOrder::default();
        assert_eq!(order.next(3, 2, true), None);
        order.repeat = order.repeat.next();
        assert_eq!(order.next(3, 2, true), Some(0));
        assert_eq!(order.previous(3, 0), Some(2));
        order.repeat = order.repeat.next();
        assert_eq!(order.next(3, 1, true), Some(1));
        assert_eq!(order.next(3, 1, false), Some(2));
        assert_eq!(order.repeat.next(), RepeatMode::Off);
        assert_eq!(order.next(0, 0, true), None);
    }

    #[test]
    fn shuffle_visits_each_track_and_supports_history_and_appends() {
        let mut order = PlayOrder::default();
        order.toggle_shuffle(4, 0);
        let mut current = 0;
        let mut seen = vec![current];
        for _ in 0..3 {
            current = order.next(4, current, true).unwrap();
            assert!(!seen.contains(&current));
            seen.push(current);
        }
        assert_eq!(order.next(4, current, true), None);
        let previous = order.previous(4, current).unwrap();
        assert_eq!(order.next(4, previous, false), Some(current));
        assert_eq!(order.next(5, current, true), Some(4));
        order.repeat = RepeatMode::Queue;
        let next = order.next(5, 4, true).unwrap();
        assert_ne!(next, 4);
        order.reset(2, 1);
        assert_eq!(order.next(2, 1, true), Some(0));
    }
}
