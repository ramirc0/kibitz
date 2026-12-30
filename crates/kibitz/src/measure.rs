//! How punctual the pictures of a run were, and how fast it changed channels.

use std::time::Instant;

use crate::moment::Moment;
use crate::picture::Picture;
use crate::playback::Punctuality;

/// Seconds that the processor has worked for the app, and the most memory that it took so far in megabytes.
pub fn effort() -> (f64, f64) {
    // SAFETY: zero is a value of every field, and the call only writes to `usage`.
    let usage = unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &raw mut usage);
        usage
    };
    let seconds = |time: libc::timeval| time.tv_sec as f64 + time.tv_usec as f64 / 1e6;
    // Linux counts in kilobytes, and macOS in bytes.
    let unit = if cfg!(target_os = "macos") { 1e6 } else { 1e3 };
    (seconds(usage.ru_utime) + seconds(usage.ru_stime), usage.ru_maxrss as f64 / unit)
}

/// What a run has shown.
#[derive(Default)]
pub struct Measurements {
    /// Seconds between two refreshes of the display.
    pub refresh: f64,
    /// Whether GPUI had to give up on drawing pictures straight from the graphics chip.
    pub copied: bool,
    /// Each visible channel, whether it has the best quality, and how punctual it was.
    pub punctuality: Vec<(String, bool, Punctuality)>,
    /// Each channel, and how many messages its chat brought.
    pub messages: Vec<(String, usize)>,
    /// The changes so far.
    pub changes: Vec<Change>,
}

/// One change of the channel.
pub struct Change {
    /// When the key was pressed.
    pressed: Instant,
    /// Milliseconds until the first picture.
    pub picture: Option<f64>,
    /// Milliseconds until the best quality took over.
    pub sharp: Option<f64>,
    /// Seconds of the stream between the last picture before that and the first one after it.
    pub step: Option<f64>,
    /// The picture that shows.
    shown: Option<Moment>,
}

impl Measurements {
    /// Notes that a change was asked for at `pressed`.
    pub fn note_change(&mut self, pressed: Instant) {
        self.changes.push(Change { pressed, picture: None, sharp: None, step: None, shown: None });
    }

    /// Notes what the watched channel shows at `now`.
    pub fn show(&mut self, picture: Option<&Picture>, sharp: bool, now: Instant) {
        let (Some(change), Some(picture)) = (self.changes.last_mut(), picture) else {
            return;
        };
        let passed = (now - change.pressed).as_secs_f64() * 1e3;
        if change.picture.is_none() {
            change.picture = Some(passed);
        }
        if sharp && change.sharp.is_none() {
            change.sharp = Some(passed);
            change.step = change.shown.map(|shown| picture.moment - shown);
        }
        change.shown = Some(picture.moment);
    }

    /// Prints the results.
    pub fn print(&self) {
        println!("refresh: {:.3} ms", self.refresh * 1e3);
        println!("drawn without a copy: {}", if self.copied { "no" } else { "yes" });
        for (name, sharp, count) in &self.punctuality {
            let quality = if *sharp { "full" } else { "warm" };
            println!("{name} ({quality}): {} of {} pictures late", count.late, count.due);
        }
        for (name, count) in &self.messages {
            println!("{name}: {count} messages");
        }
        if !self.changes.is_empty() {
            let count = self.changes.len();
            let shown = self.changes.iter().filter(|change| change.picture.is_some()).count();
            println!("changes: {shown} of {count} showed a picture");
            print_spread("key to picture", self.changes.iter().filter_map(|change| change.picture));
            print_spread("key to best quality", self.changes.iter().filter_map(|change| change.sharp));
            print_spread(
                "step at the change",
                self.changes.iter().filter_map(|change| change.step.map(|step| step * 1e3)),
            );
        }
    }
}

/// Prints the median, the value that 95 of 100 stay below, and the largest one.
fn print_spread(name: &str, values: impl Iterator<Item = f64>) {
    let mut values: Vec<f64> = values.collect();
    values.sort_by(f64::total_cmp);
    let at = |share: f64| values.get(((values.len() as f64 * share) as usize).min(values.len().saturating_sub(1)));
    if let (Some(median), Some(most), Some(longest)) = (at(0.5), at(0.95), values.last()) {
        println!(
            "{name}: median {median:.1} ms, 95 of 100 within {most:.1} ms, longest {longest:.1} ms, n = {}",
            values.len()
        );
    }
}
