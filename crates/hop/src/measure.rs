//! Measurements for the questions that the prototype answers.

use std::time::Instant;

use crate::moment::Moment;
use crate::picture::Picture;
use crate::playback::Punctuality;

/// What a run has shown.
#[derive(Default)]
pub struct Measurements {
    /// Seconds between two refreshes of the display.
    pub refresh: f64,
    /// Whether GPUI had to give up on drawing pictures straight from the graphics chip.
    pub copied: bool,
    /// Each visible channel, whether it has the best quality, and how punctual it was.
    pub punctuality: Vec<(String, bool, Punctuality)>,
    /// The hops so far.
    pub hops: Vec<Hop>,
}

/// One change of the channel.
pub struct Hop {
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
    /// Notes that a hop was asked for at `pressed`.
    pub fn hop(&mut self, pressed: Instant) {
        self.hops.push(Hop {
            pressed,
            picture: None,
            sharp: None,
            step: None,
            shown: None,
        });
    }

    /// Notes what the watched channel shows at `now`.
    pub fn show(&mut self, picture: Option<&Picture>, sharp: bool, now: Instant) {
        let (Some(hop), Some(picture)) = (self.hops.last_mut(), picture) else {
            return;
        };
        let passed = (now - hop.pressed).as_secs_f64() * 1e3;
        if hop.picture.is_none() {
            hop.picture = Some(passed);
        }
        if sharp && hop.sharp.is_none() {
            hop.sharp = Some(passed);
            hop.step = hop.shown.map(|shown| picture.moment - shown);
        }
        hop.shown = Some(picture.moment);
    }

    /// Prints the results.
    pub fn print(&self) {
        println!("refresh: {:.3} ms", self.refresh * 1e3);
        println!(
            "drawn without a copy: {}",
            if self.copied { "no" } else { "yes" }
        );
        for (name, sharp, count) in &self.punctuality {
            let quality = if *sharp { "full" } else { "warm" };
            println!(
                "{name} ({quality}): {} of {} pictures late",
                count.late, count.due
            );
        }
        if !self.hops.is_empty() {
            let count = self.hops.len();
            let shown = self.hops.iter().filter(|hop| hop.picture.is_some()).count();
            println!("hops: {shown} of {count} showed a picture");
            print_spread(
                "key to picture",
                self.hops.iter().filter_map(|hop| hop.picture),
            );
            print_spread(
                "key to best quality",
                self.hops.iter().filter_map(|hop| hop.sharp),
            );
            print_spread(
                "step at the change",
                self.hops
                    .iter()
                    .filter_map(|hop| hop.step.map(|step| step * 1e3)),
            );
        }
    }
}

/// Prints the median, the value that 95 of 100 stay below, and the largest one.
fn print_spread(name: &str, values: impl Iterator<Item = f64>) {
    let mut values: Vec<f64> = values.collect();
    values.sort_by(f64::total_cmp);
    let at = |share: f64| {
        values.get(((values.len() as f64 * share) as usize).min(values.len().saturating_sub(1)))
    };
    if let (Some(median), Some(most), Some(longest)) = (at(0.5), at(0.95), values.last()) {
        println!(
            "{name}: median {median:.1} ms, 95 of 100 within {most:.1} ms, longest {longest:.1} ms, n = {}",
            values.len()
        );
    }
}
