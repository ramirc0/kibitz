//! What the viewer gets to see and hear, for the log.
//!
//! What goes wrong is logged when it happens, and the sums once a minute. `key=value` keeps the lines easy to evaluate.

use std::fmt::Write;
use std::time::{Duration, Instant};

use crate::channel::Screen;
use crate::moment::Moment;
use crate::playback::{Punctuality, SETTLING};
use crate::segment::Trouble;

/// Time between two lines with sums.
const MINUTE: Duration = Duration::from_secs(60);

/// Seconds without a new picture that count as a stop.
const STOP: f64 = 0.3;

/// Seconds by which the picture may be off before that counts as a jump.
const JUMP: f64 = 0.3;

/// Seconds without more missing sound after which the sound is back.
const SOUND_IS_BACK: f64 = 0.5;

/// The watched channel at one refresh of the display.
#[derive(Clone, Debug)]
pub struct Glimpse {
    /// The name of the channel.
    pub channel: String,
    /// The picture that shows.
    pub picture: Option<Moment>,
    /// Whether it has the best quality.
    pub is_sharp: bool,
    /// Whether it stands still on purpose: the viewer has paused it, or the stream is over.
    pub is_paused: bool,
    /// Whether the stream is over, as far as the app knows.
    pub is_over: bool,
    /// Whether the window comes back from out of sight.
    pub is_back: bool,
    /// Seconds of video that have arrived beyond the picture, in the best quality.
    pub full_ahead: Option<f64>,
    /// The same in the small quality, which has the sound.
    pub warm_ahead: Option<f64>,
    /// Seconds between what the streamer does and what shows.
    pub behind: f64,
    /// How punctual its pictures were so far.
    pub punctuality: Punctuality,
    /// Seconds of sound that were missing since the app started.
    pub silent: f64,
}

impl Glimpse {
    /// What `screen` shows of a channel, with the seconds of sound that were missing since the app started.
    pub fn of(channel: &str, screen: &Screen, picture: Option<Moment>, silent: f64) -> Self {
        let (full_ahead, warm_ahead) = screen.ahead();
        Self {
            channel: channel.to_owned(),
            picture,
            is_sharp: screen.is_sharp(),
            is_paused: screen.is_paused() || screen.trouble() == Some(Trouble::Over),
            is_over: screen.trouble() == Some(Trouble::Over),
            is_back: false,
            full_ahead,
            warm_ahead,
            behind: screen.behind(),
            punctuality: screen.punctuality(),
            silent,
        }
    }
}

/// What a minute added up to.
#[derive(Default)]
struct Sums {
    drawn: f64,
    still: f64,
    small: f64,
    silent: f64,
    jumps: u32,
    punctuality: Punctuality,
    /// The least that was ahead in each quality.
    full_ahead: Option<f64>,
    warm_ahead: Option<f64>,
    /// The longest time between two refreshes.
    frame: f64,
}

/// The channel that is watched, since the viewer went to it.
struct Watched {
    last: Glimpse,
    /// When the last refresh was.
    seen: Instant,
    /// When the picture that shows came.
    changed: Instant,
    is_still: bool,
    /// Since when the small stream steps in.
    small_since: Option<Instant>,
    was_sharp: bool,
    /// The missing sound before it began to be missing, and when it was missing last.
    silent_from: Option<(f64, Instant)>,
    /// Until when a jump is no mistake.
    may_jump_until: Instant,
}

/// Follows what the viewer sees.
pub struct Watching {
    watched: Option<Watched>,
    sums: Sums,
    /// When the minute began.
    began: Instant,
}

impl Watching {
    /// Starts the first minute at `now`.
    pub fn new(now: Instant) -> Self {
        Self { watched: None, sums: Sums::default(), began: now }
    }

    /// Notes that the viewer moves in the stream at `now`, so the next jump is no mistake.
    pub fn expect_a_jump(&mut self, now: Instant) {
        if let Some(watched) = &mut self.watched {
            watched.may_jump_until = now + SETTLING;
        }
    }

    /// Notes what shows at `now`. This belongs to every refresh. Returns what has happened, for the log.
    pub fn note(&mut self, glimpse: Option<Glimpse>, now: Instant) -> Vec<String> {
        let Some(glimpse) = glimpse else {
            self.watched = None;
            return Vec::new();
        };
        let mut happened = Vec::new();
        let is_same = |watched: &&mut Watched| watched.last.channel == glimpse.channel;
        let Some(watched) = self.watched.as_mut().filter(is_same) else {
            happened.push(format!("watch channel={} event=begins", glimpse.channel));
            self.watched = Some(Watched {
                seen: now,
                changed: now,
                is_still: false,
                small_since: None,
                was_sharp: glimpse.is_sharp,
                silent_from: None,
                may_jump_until: now + SETTLING,
                last: glimpse,
            });
            return happened;
        };
        let mut tell = |event: &str, seconds: Option<f64>| {
            let mut line = format!("watch channel={} event={event}", glimpse.channel);
            if let Some(seconds) = seconds {
                let _ = write!(line, " seconds={seconds:.2}");
            }
            happened.push(line);
        };
        if glimpse.is_over != watched.last.is_over {
            tell(if glimpse.is_over { "over" } else { "live-again" }, None);
        }
        let sums = &mut self.sums;
        let frame = (now - watched.seen).as_secs_f64();
        let is_drawn = !glimpse.is_back;
        if is_drawn {
            sums.drawn += frame;
            sums.frame = sums.frame.max(frame);
        } else {
            tell("not-drawn", Some(frame));
        }

        let passed = (now - watched.changed).as_secs_f64();
        let is_new = glimpse.picture != watched.last.picture;
        if watched.is_still && is_drawn && !glimpse.is_paused {
            sums.still += frame;
        }
        if glimpse.is_paused || !is_drawn {
            // Time went on without the picture, so it may jump.
            (watched.is_still, watched.changed, watched.may_jump_until) = (false, now, now + SETTLING);
        } else if is_new {
            if watched.is_still {
                tell("goes-on", Some(passed));
            }
            if let (Some(picture), Some(before)) = (glimpse.picture, watched.last.picture) {
                let jump = picture - before - passed;
                // After a stop, the picture goes on where it was.
                let is_jump = picture < before || jump > JUMP;
                if is_jump && now > watched.may_jump_until {
                    sums.jumps += 1;
                    tell("jump", Some(jump));
                }
            }
            (watched.is_still, watched.changed) = (false, now);
        } else if !watched.is_still && watched.last.picture.is_some() && passed > STOP {
            watched.is_still = true;
            sums.still += passed;
            tell("still", None);
        }

        if glimpse.is_sharp {
            if let Some(since) = watched.small_since.take() {
                tell("full", Some((now - since).as_secs_f64()));
            }
            watched.was_sharp = true;
        } else if watched.was_sharp {
            if watched.small_since.is_none() {
                watched.small_since = Some(now);
                tell("small", None);
            } else if is_drawn {
                sums.small += frame;
            }
        }

        let missing = if glimpse.is_paused { 0.0 } else { glimpse.silent - watched.last.silent };
        if missing > 0.0 {
            sums.silent += missing;
            let from = watched.silent_from.map_or(watched.last.silent, |(from, _)| from);
            watched.silent_from = Some((from, now));
        } else if let Some((from, _)) =
            watched.silent_from.take_if(|(_, last)| (now - *last).as_secs_f64() > SOUND_IS_BACK)
        {
            tell("silent", Some(glimpse.silent - from));
        }

        if is_drawn && !glimpse.is_paused {
            let least = |least: &mut Option<f64>, ahead: Option<f64>| {
                *least = least.map_or(ahead, |least| Some(ahead.map_or(least, |ahead| ahead.min(least))));
            };
            least(&mut sums.full_ahead, glimpse.full_ahead.filter(|_| watched.was_sharp));
            least(&mut sums.warm_ahead, glimpse.warm_ahead);
        }
        let (count, before) = (glimpse.punctuality, watched.last.punctuality);
        // Another stream of the channel counts from the start.
        let before = if count.due < before.due { Punctuality::default() } else { before };
        sums.punctuality.due += count.due - before.due;
        sums.punctuality.late += count.late.saturating_sub(before.late);
        (watched.last, watched.seen) = (glimpse, now);
        happened
    }

    /// The sums of the last minute, once it is over at `now`. A window that is not drawn gets them too.
    pub fn minute(&mut self, now: Instant) -> Option<String> {
        if now - self.began < MINUTE {
            return None;
        }
        let sums = std::mem::take(&mut self.sums);
        self.began = now;
        let watched = self.watched.as_ref();
        let ahead = |ahead: Option<f64>| ahead.map_or("-".to_owned(), |ahead| format!("{ahead:.2}"));
        Some(format!(
            "watch channel={} minute drawn={:.1} still={:.2} small={:.1} silent={:.2} jumps={} late={} due={} \
             full_ahead={} warm_ahead={} behind={:.1} frame_ms={:.0}",
            watched.map_or("-", |watched| &watched.last.channel),
            sums.drawn,
            sums.still,
            sums.small,
            sums.silent,
            sums.jumps,
            sums.punctuality.late,
            sums.punctuality.due,
            ahead(sums.full_ahead),
            ahead(sums.warm_ahead),
            watched.map_or(0.0, |watched| watched.last.behind),
            sums.frame * 1e3,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A channel with ten pictures per second, and what is logged about it.
    struct Trial {
        watching: Watching,
        glimpse: Glimpse,
        now: Instant,
        log: Vec<String>,
    }

    impl Trial {
        fn start() -> Self {
            let now = Instant::now();
            let glimpse = Glimpse {
                channel: "ferry".to_owned(),
                picture: Some(Moment(0)),
                is_sharp: true,
                is_paused: false,
                is_over: false,
                is_back: false,
                full_ahead: Some(5.0),
                warm_ahead: Some(6.0),
                behind: 14.0,
                punctuality: Punctuality::default(),
                silent: 0.0,
            };
            let mut trial = Self { watching: Watching::new(now), glimpse, now, log: Vec::new() };
            trial.run(2.0, true);
            assert_eq!(trial.logged(), ["event=begins"]);
            trial
        }

        /// Lets time pass, in which the picture moves or not.
        fn run(&mut self, seconds: f64, moves: bool) {
            for _ in 0..(seconds * 10.0).round() as u32 {
                self.now += Duration::from_millis(100);
                if moves {
                    self.jump(0.1);
                }
                self.log.extend(self.watching.note(Some(self.glimpse.clone()), self.now));
            }
        }

        fn jump(&mut self, seconds: f64) {
            self.glimpse.picture = self.glimpse.picture.map(|picture| picture + seconds);
        }

        fn logged(&mut self) -> Vec<String> {
            self.log.drain(..).map(|line| line.replace("watch channel=ferry ", "")).collect()
        }
    }

    #[test]
    fn a_picture_that_runs_well_logs_only_the_minute() {
        let mut trial = Trial::start();
        assert_eq!(trial.watching.minute(trial.now), None);
        trial.glimpse.punctuality = Punctuality { due: 600, late: 2 };
        trial.run(58.5, true);
        assert!(trial.logged().is_empty());
        assert_eq!(
            trial.watching.minute(trial.now).expect("a minute"),
            "watch channel=ferry minute drawn=60.4 still=0.00 small=0.0 silent=0.00 jumps=0 late=2 due=600 \
             full_ahead=5.00 warm_ahead=6.00 behind=14.0 frame_ms=100"
        );
    }

    #[test]
    fn a_stop_is_logged_with_its_length() {
        let mut trial = Trial::start();
        trial.run(2.0, false);
        trial.run(1.0, true);
        assert_eq!(trial.logged(), ["event=still", "event=goes-on seconds=2.10"]);
        trial.now += MINUTE;
        assert!(trial.watching.minute(trial.now).expect("a minute").contains(" still=2.10 "));
    }

    #[test]
    fn the_small_stream_is_logged_until_full_quality_is_back() {
        let mut trial = Trial::start();
        (trial.glimpse.is_sharp, trial.glimpse.full_ahead) = (false, Some(-1.5));
        trial.run(1.0, true);
        (trial.glimpse.is_sharp, trial.glimpse.full_ahead) = (true, Some(8.0));
        trial.run(1.0, true);
        assert_eq!(trial.logged(), ["event=small", "event=full seconds=1.00"]);
        trial.now += MINUTE;
        assert!(trial.watching.minute(trial.now).expect("a minute").contains(" full_ahead=-1.50 "));
    }

    #[test]
    fn a_jump_is_logged_unless_the_viewer_made_it() {
        let mut trial = Trial::start();
        trial.jump(-16.0);
        trial.run(1.0, true);
        trial.jump(2.0);
        trial.run(1.0, true);
        assert_eq!(trial.logged(), ["event=jump seconds=-16.00", "event=jump seconds=2.00"]);
        trial.watching.expect_a_jump(trial.now);
        trial.jump(-16.0);
        trial.run(1.0, true);
        assert!(trial.logged().is_empty());
    }

    #[test]
    fn a_pause_is_no_stop() {
        let mut trial = Trial::start();
        trial.glimpse.is_paused = true;
        trial.run(5.0, false);
        trial.glimpse.is_paused = false;
        trial.run(1.0, true);
        assert!(trial.logged().is_empty());
    }

    #[test]
    fn the_end_of_a_stream_is_logged() {
        let mut trial = Trial::start();
        for is_over in [true, false] {
            (trial.glimpse.is_over, trial.glimpse.is_paused) = (is_over, is_over);
            trial.run(5.0, !is_over);
        }
        assert_eq!(trial.logged(), ["event=over", "event=live-again"]);
    }

    #[test]
    fn a_window_that_was_hidden_is_neither_a_stop_nor_a_jump() {
        let mut trial = Trial::start();
        for (seconds, event) in [(30.0, "event=not-drawn seconds=30.10"), (0.5, "event=not-drawn seconds=0.60")] {
            trial.now += Duration::from_secs_f64(seconds);
            trial.glimpse.is_back = true;
            trial.run(0.1, false);
            trial.glimpse.is_back = false;
            // The window has a few pictures from before.
            trial.run(0.3, true);
            trial.jump(seconds - 0.2);
            trial.run(1.0, true);
            assert_eq!(trial.logged(), [event]);
        }
    }

    #[test]
    fn missing_sound_is_logged_once_it_is_back() {
        let mut trial = Trial::start();
        for _ in 0..3 {
            trial.glimpse.silent += 0.1;
            trial.run(0.1, true);
        }
        trial.run(1.0, true);
        assert_eq!(trial.logged(), ["event=silent seconds=0.30"]);
    }
}
