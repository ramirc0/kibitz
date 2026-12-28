//! Points in time of a stream, and the clock that says which one is due.

use std::ops::{Add, Sub};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

/// A moment in a stream: the date that its playlist gives, in microseconds since 1970.
///
/// Every quality of a channel carries the same dates, so a moment means the same picture in each.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Moment(pub i64);

impl Add<f64> for Moment {
    type Output = Moment;

    fn add(self, seconds: f64) -> Moment {
        Moment(self.0 + (seconds * 1e6).round() as i64)
    }
}

impl Sub for Moment {
    type Output = f64;

    fn sub(self, earlier: Moment) -> f64 {
        (self.0 - earlier.0) as f64 / 1e6
    }
}

/// Says which moment of a stream is due now.
pub struct Clock(Mutex<(Instant, Moment)>);

impl Clock {
    /// A clock on which `moment` is due at `time`.
    pub fn new(time: Instant, moment: Moment) -> Self {
        Self(Mutex::new((time, moment)))
    }

    /// The moment that is due at `time`.
    pub fn due(&self, time: Instant) -> Moment {
        let (start, moment) = *self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if time >= start {
            moment + (time - start).as_secs_f64()
        } else {
            moment + -(start - time).as_secs_f64()
        }
    }

    /// Moves the clock ahead by `seconds`, or back if they are negative.
    pub fn shift(&self, seconds: f64) {
        let mut anchor = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        anchor.1 = anchor.1 + seconds;
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn the_clock_runs_with_time_and_can_be_shifted() {
        let now = Instant::now();
        let clock = Clock::new(now, Moment(1_000_000));
        assert_eq!(
            clock.due(now + Duration::from_millis(500)),
            Moment(1_500_000)
        );
        clock.shift(-0.25);
        assert_eq!(clock.due(now), Moment(750_000));
    }
}
