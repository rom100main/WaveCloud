use std::collections::VecDeque;
use std::time::Duration;

/// Tracks timed comments crossed by normal playback, independently of rendering or API types.
#[derive(Default)]
pub struct CommentTimeline {
    indexed: Vec<(u64, usize)>,
    last_position_ms: Option<u64>,
    shown: Option<(usize, Duration, Option<Duration>)>,
    pending: VecDeque<usize>,
}

impl CommentTimeline {
    /// Pre-indexes `(comment_index, timestamp_ms)` pairs sorted by timestamp for O(log N) updates.
    pub fn set_timestamps(&mut self, items: impl IntoIterator<Item = (usize, u64)>) {
        self.indexed = items
            .into_iter()
            .map(|(index, timestamp)| (timestamp, index))
            .collect();
        self.indexed.sort_unstable();
    }

    pub fn reset(&mut self, position_ms: u64) {
        self.last_position_ms = position_ms.checked_sub(1);
        self.shown = None;
        self.pending.clear();
    }

    pub fn update(&mut self, position_ms: u64, now: Duration) {
        let mut previous = self
            .last_position_ms
            .unwrap_or_else(|| position_ms.saturating_sub(1));
        // A jump means a seek or a track change, not a traversal of every comment in between.
        if position_ms < previous || position_ms.saturating_sub(previous) > 2_000 {
            self.reset(position_ms);
            previous = self.last_position_ms.unwrap_or(previous);
        }
        let start = if self.last_position_ms.is_none() {
            0
        } else {
            self.indexed.partition_point(|&(ts, _)| ts <= previous)
        };
        let end = self.indexed.partition_point(|&(ts, _)| ts <= position_ms);
        if let Some(crossed) = self.indexed.get(start..end) {
            self.pending.extend(crossed.iter().map(|&(_, index)| index));
        }
        self.last_position_ms = Some(position_ms);
        if let Some((index, started, closing)) = self.shown {
            let elapsed = now.saturating_sub(started);
            if let Some(closing) = closing {
                if now.saturating_sub(closing) >= Duration::from_millis(200) {
                    self.shown = None;
                }
            } else if elapsed >= Duration::from_millis(3700)
                || (!self.pending.is_empty() && elapsed >= Duration::from_secs(1))
            {
                self.shown = Some((index, started, Some(now)));
            }
        }
        if self.shown.is_none() {
            self.shown = self.pending.pop_front().map(|index| (index, now, None));
        }
    }

    #[must_use]
    pub fn active(&self) -> Option<(usize, bool)> {
        self.shown
            .map(|(index, _, closing)| (index, closing.is_some()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comment_remains_for_at_least_one_second_and_at_most_four() {
        let mut timeline = CommentTimeline::default();
        timeline.set_timestamps([(0, 1000), (1, 1200)]);
        timeline.reset(0);
        timeline.update(1000, Duration::ZERO);
        assert_eq!(timeline.active(), Some((0, false)));
        timeline.update(1200, Duration::from_millis(200));
        assert_eq!(timeline.active(), Some((0, false)));
        timeline.update(2000, Duration::from_secs(1));
        assert_eq!(timeline.active(), Some((0, true)));
        timeline.update(2200, Duration::from_millis(1200));
        assert_eq!(timeline.active(), Some((1, false)));
        timeline.update(3500, Duration::from_millis(2500));
        timeline.update(4800, Duration::from_millis(3800));
        assert_eq!(timeline.active(), Some((1, false)));
        timeline.update(4900, Duration::from_millis(3900));
        timeline.update(5900, Duration::from_millis(4900));
        assert_eq!(timeline.active(), Some((1, true)));
        timeline.update(6100, Duration::from_millis(5100));
        assert_eq!(timeline.active(), None);
    }

    #[test]
    fn seeking_does_not_replay_skipped_comments() {
        let mut timeline = CommentTimeline::default();
        timeline.set_timestamps([(0, 1000), (1, 4000)]);
        timeline.reset(0);
        timeline.update(1000, Duration::ZERO);
        timeline.reset(3500);
        timeline.update(4000, Duration::from_secs(1));
        assert_eq!(timeline.active(), Some((1, false)));
    }
}
