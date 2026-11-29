use std::collections::VecDeque;
use std::time::Duration;

use crate::api::Comment;

/// Tracks comments crossed by normal playback, independently of rendering.
#[derive(Default)]
pub struct CommentTimeline {
    last_position_ms: Option<u64>,
    shown: Option<(usize, Duration)>,
    pending: VecDeque<usize>,
}

impl CommentTimeline {
    pub fn reset(&mut self, position_ms: u64) {
        self.last_position_ms = position_ms.checked_sub(1);
        self.shown = None;
        self.pending.clear();
    }

    pub fn update(&mut self, position_ms: u64, now: Duration, comments: &[Comment]) {
        let previous = self
            .last_position_ms
            .unwrap_or_else(|| position_ms.saturating_sub(1));
        // A jump means a seek or a track change, not a traversal of every comment in between.
        if position_ms < previous || position_ms.saturating_sub(previous) > 2_000 {
            self.reset(position_ms);
        }
        let includes_zero = self.last_position_ms.is_none();
        let previous = self.last_position_ms.unwrap_or(previous);
        let mut crossed: Vec<_> = comments
            .iter()
            .enumerate()
            .filter_map(|(index, comment)| {
                let timestamp = comment.timestamp?;
                ((timestamp > previous || (includes_zero && timestamp == 0))
                    && timestamp <= position_ms)
                    .then_some((timestamp, index))
            })
            .collect();
        crossed.sort_unstable();
        self.pending
            .extend(crossed.into_iter().map(|(_, index)| index));
        self.last_position_ms = Some(position_ms);
        if let Some((_, started)) = self.shown {
            let elapsed = now.saturating_sub(started);
            // The player samples every 100 ms, so start expiry one tick before
            // four seconds to keep the on-screen lifetime within the limit.
            if elapsed >= Duration::from_millis(3900)
                || (!self.pending.is_empty() && elapsed >= Duration::from_secs(1))
            {
                self.shown = None;
            }
        }
        if self.shown.is_none() {
            self.shown = self.pending.pop_front().map(|index| (index, now));
        }
    }

    pub fn active(&self) -> Option<usize> {
        self.shown.map(|(index, _)| index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn comments(timestamps: &[u64]) -> Vec<Comment> {
        timestamps.iter().map(|timestamp| serde_json::from_value(json!({"body":"hi","timestamp":timestamp,"user":{"id":1,"username":"listener"}})).unwrap()).collect()
    }

    #[test]
    fn comment_remains_for_at_least_one_second_and_at_most_four() {
        let mut timeline = CommentTimeline::default();
        let items = comments(&[1000, 1200]);
        timeline.reset(0);
        timeline.update(1000, Duration::ZERO, &items);
        assert_eq!(timeline.active(), Some(0));
        timeline.update(1200, Duration::from_millis(200), &items);
        assert_eq!(timeline.active(), Some(0));
        timeline.update(2000, Duration::from_secs(1), &items);
        assert_eq!(timeline.active(), Some(1));
        timeline.update(3500, Duration::from_millis(2500), &items);
        timeline.update(4800, Duration::from_millis(3800), &items);
        assert_eq!(timeline.active(), Some(1));
        timeline.update(4900, Duration::from_millis(3900), &items);
        assert_eq!(timeline.active(), Some(1));
        timeline.update(5800, Duration::from_millis(4800), &items);
        assert_eq!(timeline.active(), Some(1));
        timeline.update(5900, Duration::from_millis(4900), &items);
        assert_eq!(timeline.active(), None);
    }

    #[test]
    fn seeking_does_not_replay_skipped_comments() {
        let mut timeline = CommentTimeline::default();
        let items = comments(&[1000, 4000]);
        timeline.reset(0);
        timeline.update(1000, Duration::ZERO, &items);
        timeline.reset(3500);
        timeline.update(4000, Duration::from_secs(1), &items);
        assert_eq!(timeline.active(), Some(1));
    }
}
