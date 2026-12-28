//! How fast chat moves: the messages of each stretch of ten seconds.

use std::collections::BTreeMap;
use std::ops::Range;

/// Milliseconds of one stretch.
const STRETCH: i64 = 10_000;

/// Milliseconds after which a stretch is forgotten.
const KEPT: i64 = 3 * 3_600_000;

/// The messages of a channel by time.
#[derive(Clone, Debug, Default)]
pub struct Pace(BTreeMap<i64, u32>);

impl Pace {
    /// Counts the messages with these times, in milliseconds since 1970.
    pub fn of(times: impl Iterator<Item = i64>) -> Self {
        let mut pace = Self::default();
        times.for_each(|time| *pace.0.entry(time / STRETCH).or_default() += 1);
        pace
    }

    /// Counts one more message.
    pub fn note(&mut self, time: i64) {
        *self.0.entry(time / STRETCH).or_default() += 1;
        while self.0.first_key_value().is_some_and(|(first, _)| *first < (time - KEPT) / STRETCH) {
            self.0.pop_first();
        }
    }

    /// The messages in each of the last `count` stretches before `now`, the oldest first.
    pub fn lately(&self, now: i64, count: usize) -> Vec<f32> {
        let last = now / STRETCH;
        let stretches = last - count as i64..last;
        stretches.map(|stretch| self.0.get(&stretch).copied().unwrap_or(0) as f32).collect()
    }

    /// The messages in each of `count` equal parts of a time.
    pub fn over(&self, time: Range<i64>, count: usize) -> Vec<f32> {
        let mut parts = vec![0.0; count];
        let length = (time.end - time.start).max(1) as f64;
        for (stretch, messages) in self.0.range(time.start / STRETCH..=time.end / STRETCH) {
            let part = (stretch * STRETCH + STRETCH / 2 - time.start) as f64 / length * count as f64;
            if let Some(sum) = parts.get_mut(part.max(0.0) as usize) {
                *sum += *messages as f32;
            }
        }
        parts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_counted_by_their_time() {
        let mut pace = Pace::of([5_000, 9_000, 12_000].into_iter());
        pace.note(25_000);
        assert_eq!(pace.lately(30_000, 4), [0.0, 2.0, 1.0, 1.0]);
        assert_eq!(pace.over(0..40_000, 2), [3.0, 1.0]);
        pace.note(25_000 + KEPT);
        assert_eq!(pace.lately(30_000, 3), [0.0, 0.0, 1.0]);
    }
}
