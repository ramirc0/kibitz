//! Points in time of a stream, and the clock that says which one is due.

use std::ops::{Add, Sub};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Seconds that the picture waits after a stop, so that the next small delay does not stop it again.
const RESERVE: f64 = 2.0;

/// A moment in a stream: the date that its playlist gives, in microseconds since 1970.
///
/// Every quality of a channel carries the same dates, so a moment means the same picture in each.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Moment(pub i64);

impl Moment {
    /// What the streamer does right now.
    pub fn now() -> Self {
        Self(SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_micros() as i64))
    }
}

impl From<i64> for Moment {
    fn from(microseconds: i64) -> Self {
        Self(microseconds)
    }
}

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
pub struct Clock(Mutex<Reading>);

/// The moment that is due at `time`, and also before it.
struct Reading {
    time: Instant,
    moment: Moment,
    is_paused: bool,
    /// Seconds that it gained to be in step with the screen.
    gained: f64,
}

impl Clock {
    /// A clock on which `moment` is due at `time`.
    pub fn new(time: Instant, moment: Moment) -> Self {
        Self(Mutex::new(Reading { time, moment, is_paused: false, gained: 0.0 }))
    }

    fn reading(&self) -> MutexGuard<'_, Reading> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The moment that is due at `time`.
    pub fn due(&self, time: Instant) -> Moment {
        let Reading { time: start, moment, is_paused, .. } = *self.reading();
        if is_paused { moment } else { moment + time.saturating_duration_since(start).as_secs_f64() }
    }

    /// Goes on with what begins at `moment` and is here at `now`.
    ///
    /// If that was due before, it says how many seconds ago. The clock then stands still for a while, as a reserve.
    pub fn go_on_from(&self, moment: Moment, now: Instant) -> Option<f64> {
        let late = self.due(now) - moment;
        if late <= 0.0 {
            return None;
        }
        let mut reading = self.reading();
        *reading = Reading { time: now + Duration::from_secs_f64(RESERVE), moment, ..*reading };
        Some(late)
    }

    /// Whether the clock is paused, or waits after a stop.
    pub fn stands_still(&self, now: Instant) -> bool {
        let reading = self.reading();
        reading.is_paused || now < reading.time
    }

    /// How long the clock has run at `now` without a stop.
    pub fn has_run(&self, now: Instant) -> Duration {
        now.saturating_duration_since(self.reading().time)
    }

    /// Moves the clock ahead by `seconds`, or back if they are negative.
    pub fn shift(&self, seconds: f64) {
        let mut reading = self.reading();
        reading.moment = reading.moment + seconds;
    }

    /// Moves the clock a little, so that pictures become due halfway between two refreshes. One came `delay` seconds
    /// after it was due.
    ///
    /// A picture that is due right at a refresh would otherwise show one refresh early or late by chance. On a screen
    /// with 60 refreshes, 59.94 pictures per second would run ahead by 3.6 s in an hour, until nothing is left to
    /// show. So one of them stays for one refresh more when the clock has gained as much.
    pub fn keep_in_step(&self, delay: f64, refresh: f64) {
        let off = delay.rem_euclid(refresh) - refresh / 2.0;
        let mut reading = self.reading();
        let mut moment = reading.moment + -off * 0.02;
        if reading.gained + (moment - reading.moment) > refresh {
            moment = moment + -refresh;
        }
        // Whole microseconds, as the clock has them. The rest would add up without moving it.
        reading.gained += moment - reading.moment;
        reading.moment = moment;
    }

    /// Stops the clock at `now`, or lets it go on.
    pub fn pause_or_go_on(&self, now: Instant) {
        let moment = self.due(now);
        let mut reading = self.reading();
        *reading = Reading { time: now, moment, is_paused: !reading.is_paused, ..*reading };
    }

    /// Whether the clock stands still.
    pub fn is_paused(&self) -> bool {
        self.reading().is_paused
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clock_runs_with_time_and_can_be_shifted() {
        let now = Instant::now();
        let clock = Clock::new(now, Moment(1_000_000));
        assert_eq!(clock.due(now + Duration::from_millis(500)), Moment(1_500_000));
        clock.shift(-0.25);
        assert_eq!(clock.due(now), Moment(750_000));
    }

    /// Shows an hour of pictures on a screen. Returns how far ahead the clock got, and how often a picture stayed for
    /// longer than most, or was left out.
    fn an_hour_on_a_screen(pictures_per_second: f64, refreshes_per_second: f64) -> (f64, u32, u32) {
        let (start, refresh) = (Instant::now(), 1.0 / refreshes_per_second);
        let clock = Clock::new(start, Moment(0));
        let usual = (refreshes_per_second / pictures_per_second).round() as u32;
        let (mut shown, mut stayed, mut longer, mut left_out) = (0, 0, 0, 0);
        let refreshes = (3600.0 * refreshes_per_second) as u32;
        for number in 0..refreshes {
            let due = clock.due(start + Duration::from_secs_f64(f64::from(number) * refresh));
            let newest = ((due - Moment(0)) * pictures_per_second + 1e-4).floor() as i64;
            stayed += 1;
            if newest > shown {
                left_out += (newest - shown - 1) as u32;
                longer += u32::from(stayed > usual);
                (shown, stayed) = (newest, 0);
                clock.keep_in_step(due - Moment(0) - newest as f64 / pictures_per_second, refresh);
            }
        }
        (clock.due(start + Duration::from_secs(3600)) - Moment(0) - 3600.0, longer, left_out)
    }

    #[test]
    fn a_picture_in_step_with_the_screen_keeps_its_distance_to_the_stream() {
        for (pictures, refreshes) in [(60_000.0 / 1001.0, 60.0), (30_000.0 / 1001.0, 60.0), (60_000.0 / 1001.0, 120.0)]
        {
            let (ahead, longer, left_out) = an_hour_on_a_screen(pictures, refreshes);
            assert!(ahead < 0.05, "{ahead:.2} s closer to the end of the stream after an hour at {pictures:.2}");
            // Nobody sees one refresh every 17 s.
            assert!(longer <= 3600 / 8 && left_out == 0, "{longer} longer, {left_out} left out");
        }
        let (ahead, longer, left_out) = an_hour_on_a_screen(60.0, 60.0);
        assert!(ahead.abs() < 0.02 && longer <= 1 && left_out == 0, "{ahead}, {longer}, {left_out}");
    }

    #[test]
    fn after_a_stop_there_is_time_for_the_next_delay() {
        let now = Instant::now();
        let after = |milliseconds| now + Duration::from_millis(milliseconds);
        let clock = Clock::new(now, Moment(0));
        assert_eq!(clock.go_on_from(Moment(2_000_000), after(1_000)), None);
        assert_eq!(clock.go_on_from(Moment(2_000_000), after(5_000)), Some(3.0));
        assert_eq!(clock.due(after(6_000)), Moment(2_000_000));
        assert!(clock.stands_still(after(6_000)));
        // The next segment comes after 3.5 s and not after 2 s.
        assert_eq!(clock.go_on_from(Moment(4_000_000), after(8_500)), None);
        assert_eq!(clock.due(after(9_000)), Moment(4_000_000));
    }

    #[test]
    fn a_late_segment_does_not_end_a_pause() {
        let now = Instant::now();
        let after = |seconds| now + Duration::from_secs(seconds);
        let clock = Clock::new(now, Moment(0));
        clock.pause_or_go_on(after(3));
        assert_eq!(clock.go_on_from(Moment(2_000_000), after(4)), Some(1.0));
        assert!(clock.is_paused());
        assert_eq!(clock.due(after(9)), Moment(2_000_000));
    }

    #[test]
    fn a_paused_clock_goes_on_where_it_stopped() {
        let now = Instant::now();
        let after = |seconds| now + Duration::from_secs(seconds);
        let clock = Clock::new(now, Moment(0));
        clock.pause_or_go_on(after(2));
        assert_eq!(clock.due(after(9)), Moment(2_000_000));
        clock.pause_or_go_on(after(10));
        assert_eq!(clock.due(after(11)), Moment(3_000_000));
    }
}
