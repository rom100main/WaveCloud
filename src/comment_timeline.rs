use std::collections::VecDeque;
use std::time::Duration;

use crate::api::Comment;

/// Tracks comments crossed by normal playback, independently of rendering.
#[derive(Default)]
pub struct CommentTimeline {
    last_position_ms: Option<u64>,
    shown: Option<(usize, Duration, Option<Duration>)>,
    pending: VecDeque<usize>,
}

impl CommentTimeline {
    pub fn reset(&mut self, position_ms: u64) {
        self.last_position_ms = position_ms.checked_sub(1);
        self.shown = None;
        self.pending.clear();
    }

    pub fn update(&mut self, position_ms: u64, now: Duration, comments: &[Comment]) {
        let mut previous = self
            .last_position_ms
            .unwrap_or_else(|| position_ms.saturating_sub(1));
        // A jump means a seek or a track change, not a traversal of every comment in between.
        if position_ms < previous || position_ms.saturating_sub(previous) > 2_000 {
            self.reset(position_ms);
            previous = self.last_position_ms.unwrap_or(previous);
        }
        let includes_zero = self.last_position_ms.is_none();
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

    pub fn active(&self) -> Option<(usize, bool)> {
        self.shown
            .map(|(index, _, closing)| (index, closing.is_some()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn comments(timestamps: &[u64]) -> Vec<Comment> {
        let items: Vec<Comment> = timestamps
            .iter()
            .filter_map(|timestamp| {
                serde_json::from_value(json!({
                    "body": "hi",
                    "timestamp": timestamp,
                    "user": { "id": 1, "username": "listener" }
                }))
                .ok()
            })
            .collect();
        assert_eq!(items.len(), timestamps.len());
        items
    }

    #[test]
    fn comment_remains_for_at_least_one_second_and_at_most_four() {
        let mut timeline = CommentTimeline::default();
        let items = comments(&[1000, 1200]);
        timeline.reset(0);
        timeline.update(1000, Duration::ZERO, &items);
        assert_eq!(timeline.active(), Some((0, false)));
        timeline.update(1200, Duration::from_millis(200), &items);
        assert_eq!(timeline.active(), Some((0, false)));
        timeline.update(2000, Duration::from_secs(1), &items);
        assert_eq!(timeline.active(), Some((0, true)));
        timeline.update(2200, Duration::from_millis(1200), &items);
        assert_eq!(timeline.active(), Some((1, false)));
        timeline.update(3500, Duration::from_millis(2500), &items);
        timeline.update(4800, Duration::from_millis(3800), &items);
        assert_eq!(timeline.active(), Some((1, false)));
        timeline.update(4900, Duration::from_millis(3900), &items);
        timeline.update(5900, Duration::from_millis(4900), &items);
        assert_eq!(timeline.active(), Some((1, true)));
        timeline.update(6100, Duration::from_millis(5100), &items);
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
        assert_eq!(timeline.active(), Some((1, false)));
    }
}
