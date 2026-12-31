//! Measures decoding and changing channels without a window.

use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;
use ffmpeg_next::codec::Parameters;
use recorder::{RewindLimits, Rules};
use tokio::runtime::Runtime;

use crate::account;
use crate::channel::{Channel, PastFolder, SHORT_DELAY, Screen, is_outdated};
use crate::decoder::Decoder;
use crate::live;
use crate::measure::{Measurements, effort};
use crate::segment::Segment;
use crate::setup::cache_folder;
use crate::sound::Sound;
use crate::source::Quality;
use crate::watching::{Glimpse, Watching};

/// Seconds between two pictures of a display with 60 Hz.
const REFRESH: f64 = 1.0 / 60.0;

/// Seconds after which a channel should have its first segments.
const PATIENCE: f64 = 10.0;

/// Decodes all channels at once for `seconds`, the first one in full quality, and with its sound at volume zero. The
/// log says what a viewer of the first one would have noticed. Then changes channels `changes` times. The picture is
/// `delay` seconds behind. Close to the stream, the viewer is signed in to the website as in the app.
pub fn measure(names: &[String], seconds: f64, changes: u32, delay: f64) -> Result<()> {
    if delay <= SHORT_DELAY {
        live::stay_close(true);
        live::use_website_token(Runtime::new()?.block_on(account::website_token()));
    }
    let past = Arc::new(PastFolder::open(&cache_folder(), RewindLimits::new(Rules::default().floor, 1800.0)));
    let channels: Vec<Channel> = names.iter().map(|name| Channel::open(name, &past)).collect();
    channels.iter().for_each(|channel| channel.stay_warm(true));
    thread::sleep(Duration::from_secs_f64(PATIENCE));
    for stream in channels.iter().filter_map(Channel::stream) {
        let Some(segment) = stream.warm_segment() else { continue };
        for (place, open) in [("chip", Decoder::on_the_chip as fn(&_) -> _), ("CPU", Decoder::on_the_cpu)] {
            match decode(&segment, open) {
                Ok((opened, first, all, count)) => println!(
                    "{place}: open {opened:.1} ms, first picture {first:.1} ms, all {count} pictures {all:.1} ms"
                ),
                Err(error) => println!("{place}: {error:#}"),
            }
        }
    }
    let screen = |channel: &Channel| channel.stream().and_then(|stream| Screen::open(stream, delay));
    let mut screens: Vec<_> = channels.iter().map(screen).collect();
    if let Some(Some(first)) = screens.first_mut() {
        first.sharpen(Quality::BEST);
    }
    let mut results = Measurements { refresh: REFRESH, ..Measurements::default() };
    let mut shown = vec![(None, Instant::now()); screens.len()];
    let mut longest = Duration::ZERO;
    let sound = Sound::start(0.0);
    let mut watching = Watching::new(Instant::now());
    watch(seconds, |now| {
        // A stream that went on is another one.
        if let (Some(first), Some(channel)) = (screens.first_mut(), channels.first())
            && is_outdated(first.as_ref().map(Screen::stream), channel.stream().as_ref())
            && let Some(mut new) = screen(channel)
        {
            new.sharpen(Quality::BEST);
            *first = Some(new);
        }
        for (screen, shown) in screens.iter_mut().zip(&mut shown) {
            let Some(screen) = screen else { continue };
            screen.keep_going(now);
            let moment = screen.picture(now, REFRESH).map(|picture| picture.moment);
            if shown.0 != moment {
                *shown = (moment, now);
            }
            longest = longest.max(now - shown.1);
        }
        if let (Some(Some(first)), Some(channel)) = (screens.first(), channels.first()) {
            sound.follow(Some(first.sound()));
            let glimpse = Glimpse::of(&channel.name, first, shown[0].0, sound.missing());
            watching.note(Some(glimpse), now).iter().for_each(|event| log::info!("{event}"));
        }
        if let Some(sums) = watching.minute(now) {
            let (processor, memory) = effort();
            let has_speakers = sound.has_speakers();
            log::info!("{sums} delay={delay:.0} speakers={has_speakers} cpu_s={processor:.1} peak_mb={memory:.0}");
        }
        false
    });
    println!("longest time without a new picture: {:.2} s", longest.as_secs_f64());
    for (channel, screen) in channels.iter().zip(&screens) {
        if let Some(screen) = screen {
            results.punctuality.push((channel.name.clone(), screen.is_sharp(), screen.punctuality()));
        }
    }
    drop((screens, sound));
    for channel in channels.iter().cycle().take(changes as usize) {
        let pressed = Instant::now();
        results.note_change(pressed);
        let mut screen = screen(channel);
        watch(1.0, |now| {
            let picture = screen.as_mut().and_then(|screen| screen.picture(now, REFRESH));
            results.show(picture.as_ref(), false, now);
            picture.is_some()
        });
    }
    results.print();
    past.delete();
    Ok(())
}

/// Decodes a segment as fast as it goes. Returns milliseconds until the decoder was open, until the first picture and
/// until the last one, and the number of pictures.
fn decode(segment: &Segment, open: fn(&Parameters) -> Result<Decoder>) -> Result<(f64, f64, f64, usize)> {
    let start = Instant::now();
    let passed = || start.elapsed().as_secs_f64() * 1e3;
    let mut decoder = open(&segment.video.parameters)?;
    let opened = passed();
    let (mut first, mut count) = (None, 0);
    for packet in &segment.video.packets {
        decoder.feed(packet)?;
        while decoder.next_frame()?.is_some() {
            first = first.or_else(|| Some(passed()));
            count += 1;
        }
    }
    Ok((opened, first.unwrap_or(f64::NAN), passed(), count))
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
