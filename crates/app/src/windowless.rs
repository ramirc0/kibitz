//! Measures decoding and changing channels without a window.

use std::thread;
use std::time::{Duration, Instant};

use crate::channel::{Channel, Screen};
use crate::measure::Measurements;

/// Seconds between two pictures of a display with 60 Hz.
const REFRESH: f64 = 1.0 / 60.0;

/// Seconds after which a channel should have its first segments.
const PATIENCE: f64 = 10.0;

/// Decodes all channels at once for `seconds`, the first one in full quality. Then changes channels `hops` times.
pub fn measure(names: &[String], seconds: f64, hops: u32) {
    let channels: Vec<Channel> = names.iter().map(|name| Channel::open(name)).collect();
    thread::sleep(Duration::from_secs_f64(PATIENCE));
    let screen = |channel: &Channel| channel.stream().and_then(Screen::open);
    let mut screens: Vec<_> = channels.iter().map(screen).collect();
    if let Some(Some(first)) = screens.first_mut() {
        first.sharpen();
    }
    let mut results = Measurements { refresh: REFRESH, ..Measurements::default() };
    watch(seconds, |now| {
        for screen in screens.iter_mut().flatten() {
            screen.picture(now, REFRESH);
        }
        false
    });
    for (channel, screen) in channels.iter().zip(&screens) {
        if let Some(screen) = screen {
            results.punctuality.push((channel.name.clone(), screen.is_sharp(), screen.punctuality()));
        }
    }
    drop(screens);
    for channel in channels.iter().cycle().take(hops as usize) {
        let pressed = Instant::now();
        results.hop(pressed);
        let mut screen = screen(channel);
        watch(1.0, |now| {
            let picture = screen.as_mut().and_then(|screen| screen.picture(now, REFRESH));
            results.show(picture.as_ref(), false, now);
            picture.is_some()
        });
    }
    results.print();
}

/// Calls `show` as often as a display would, until it returns true or the time is over.
fn watch(seconds: f64, mut show: impl FnMut(Instant) -> bool) {
    let start = Instant::now();
    let mut next = start;
    while start.elapsed().as_secs_f64() < seconds && !show(Instant::now()) {
        next += Duration::from_secs_f64(REFRESH);
        thread::sleep(next.saturating_duration_since(Instant::now()));
    }
}
