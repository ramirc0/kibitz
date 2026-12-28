//! Open channels, which stay warm in the background, and the screens that show them.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;

use crate::moment::{Clock, Moment};
use crate::picture::Picture;
use crate::playback::{Playback, Punctuality};
use crate::segment::{Segment, Shelf};
use crate::source::{Quality, Source};

/// Seconds between the newest segment and the picture. Segments arrive every two seconds.
const DELAY: f64 = 4.0;

/// Seconds of a stream that stay in memory.
const KEPT: f64 = 120.0;

/// Seconds of the first segment in full quality that must still be ahead, so that the second one arrives in time.
const HEAD_START: f64 = 0.75;

/// How long an offline channel is left alone.
const RETRY: Duration = Duration::from_secs(30);

/// Sets a flag when it is dropped, to end the threads that watch it.
#[derive(Default)]
pub struct EndOnDrop(pub Arc<AtomicBool>);

impl Drop for EndOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// A stream that runs right now, with its warm quality in memory.
pub struct Stream {
    /// Where its segments come from.
    pub source: Source,
    warm: Arc<Shelf>,
}

impl Stream {
    /// The oldest segment in warm quality that is in memory.
    pub fn warm_segment(&self) -> Option<Arc<Segment>> {
        self.warm.at(Moment(0), Duration::ZERO)
    }
}

/// A channel that is open in the app. It stays warm until it is dropped.
pub struct Channel {
    /// The name in its address on Twitch, or the files of a recording.
    pub name: String,
    stream: Arc<Mutex<Option<Arc<Stream>>>>,
    _end: EndOnDrop,
}

impl Channel {
    /// Opens a channel in the background and keeps it warm.
    pub fn open(name: &str) -> Self {
        let channel = Self { name: name.to_owned(), stream: Arc::default(), _end: EndOnDrop::default() };
        let (name, stream, ended) = (channel.name.clone(), channel.stream.clone(), channel._end.0.clone());
        thread::spawn(move || {
            while !ended.load(Ordering::Relaxed) {
                if let Err(error) = keep_warm(&name, &stream, &ended) {
                    log::warn!("{name}: {error:#}");
                }
                thread::sleep(RETRY);
            }
        });
        channel
    }

    /// The stream, if the channel is live.
    pub fn stream(&self) -> Option<Arc<Stream>> {
        self.stream.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

/// Follows a channel in warm quality until its stream ends.
fn keep_warm(name: &str, slot: &Mutex<Option<Arc<Stream>>>, ended: &AtomicBool) -> Result<()> {
    let stream =
        Arc::new(Stream { source: Source::open(name)?, warm: Arc::new(Shelf::new(KEPT, format!("{name}, warm,"))) });
    *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(stream.clone());
    let result = stream.source.follow(Quality::Warm, &stream.warm, None, ended);
    *slot.lock().unwrap_or_else(PoisonError::into_inner) = None;
    result
}

/// Whether a channel runs another stream than the one that is `used`. While it is offline, the old one stays.
pub fn is_outdated<T>(used: Option<&Arc<T>>, live: Option<&Arc<T>>) -> bool {
    live.is_some_and(|live| used.is_none_or(|used| !Arc::ptr_eq(used, live)))
}

/// Shows a stream: at once in warm quality, and in full quality when asked to.
pub struct Screen {
    stream: Arc<Stream>,
    clock: Arc<Clock>,
    playback: Playback,
    /// The playback in full quality, until its first picture is due.
    sharper: Option<Playback>,
    full: Option<Full>,
    is_sharp: bool,
}

/// The best quality of a stream, which loads while somebody watches.
struct Full {
    shelf: Arc<Shelf>,
    _end: EndOnDrop,
}

impl Screen {
    /// Starts to decode what is in memory. There is no screen before the first segment.
    pub fn open(stream: Arc<Stream>) -> Option<Self> {
        let clock = Arc::new(stream.warm.clock(DELAY)?);
        let playback = Playback::start(stream.warm.clone(), clock.clone());
        Some(Self { stream, clock, playback, sharper: None, full: None, is_sharp: false })
    }

    /// The stream that it shows.
    pub fn stream(&self) -> &Arc<Stream> {
        &self.stream
    }

    /// Starts to download the best quality. It takes over by itself.
    pub fn sharpen(&mut self) {
        if self.full.is_some() {
            return;
        }
        let shelf = Arc::new(Shelf::new(KEPT, self.stream.warm.name.replace("warm", "full")));
        let end = EndOnDrop::default();
        let from = self.clock.due(Instant::now()) + HEAD_START;
        let (stream, ended) = (self.stream.clone(), end.0.clone());
        self.sharper = Some(Playback::start(shelf.clone(), self.clock.clone()));
        self.full = Some(Full { shelf: shelf.clone(), _end: end });
        thread::spawn(move || {
            if let Err(error) = stream.source.follow(Quality::Full, &shelf, Some(from), &ended) {
                log::warn!("full quality ended: {error:#}");
            }
        });
    }

    /// Whether another picture is due at `now`.
    pub fn is_due(&self, now: Instant) -> bool {
        self.playback.is_due(now) || self.sharper.as_ref().is_some_and(|sharper| sharper.is_due(now))
    }

    /// The picture that is due at `now`. The display refreshes every `refresh` seconds.
    pub fn picture(&mut self, now: Instant, refresh: f64) -> Option<Picture> {
        // Both qualities run on one clock. What is due in full quality is the picture that would have come next.
        if let Some(sharper) = self.sharper.take_if(|sharper| sharper.is_due(now)) {
            self.playback = sharper;
            self.is_sharp = true;
        }
        self.playback.picture(now, refresh)
    }

    /// Goes back by `seconds`, or ahead if they are negative, as far as memory reaches.
    pub fn go_back(&mut self, seconds: f64) {
        self.go_to(self.clock.due(Instant::now()) + -seconds);
    }

    /// Goes to a moment, or to the closest one in memory.
    pub fn go_to(&mut self, moment: Moment) {
        let now = Instant::now();
        let (Some(live), Some(oldest)) = (self.stream.warm.clock(DELAY), self.stream.warm.oldest()) else { return };
        let moment = moment.min(live.due(now)).max(oldest);
        self.clock.shift(moment - self.clock.due(now));
        let full = self.full.as_ref().map(|full| &full.shelf);
        let sharp = full.filter(|shelf| shelf.holds(moment));
        self.playback = Playback::start(sharp.unwrap_or(&self.stream.warm).clone(), self.clock.clone());
        self.is_sharp = sharp.is_some();
        // Full quality comes back where its part in memory begins.
        self.sharper = full.filter(|_| sharp.is_none()).map(|shelf| Playback::start(shelf.clone(), self.clock.clone()));
    }

    /// Goes to the oldest moment in memory.
    pub fn go_to_oldest(&mut self) {
        self.go_to(Moment(0));
    }

    /// Goes back to what is live.
    pub fn go_live(&mut self) {
        self.go_to(Moment(i64::MAX / 2));
    }

    /// Stops at this picture, or goes on.
    pub fn pause_or_go_on(&mut self) {
        self.clock.pause_or_go_on(Instant::now());
    }

    /// Whether the picture stands still because the viewer wanted it.
    pub fn is_paused(&self) -> bool {
        self.clock.is_paused()
    }

    /// Seconds behind the newest picture that could show.
    pub fn behind(&self) -> f64 {
        let now = Instant::now();
        self.stream.warm.clock(DELAY).map_or(0.0, |live| live.due(now) - self.clock.due(now))
    }

    /// The moment that shows.
    pub fn moment(&self) -> Moment {
        self.clock.due(Instant::now())
    }

    /// The clock it runs on, and the segments with its sound.
    pub fn sound(&self) -> (Arc<Shelf>, Arc<Clock>) {
        (self.stream.warm.clone(), self.clock.clone())
    }

    /// The last `seconds` before the moment that shows, in the best quality that is in memory.
    pub fn last_segments(&self, seconds: f64) -> Vec<Arc<Segment>> {
        let (end, start) = (self.moment(), self.moment() + -seconds);
        let full = self.full.as_ref().map(|full| &full.shelf).filter(|shelf| shelf.holds(start));
        let mut segments = full.unwrap_or(&self.stream.warm).since(start);
        segments.retain(|segment| segment.start < end);
        segments
    }

    /// The format, size and bitrate of what shows, with a name for each.
    pub fn facts(&self) -> Vec<(String, String)> {
        let shelf = self.full.as_ref().filter(|_| self.is_sharp).map_or(&self.stream.warm, |full| &full.shelf);
        let Some(segment) = shelf.at(self.moment(), Duration::ZERO) else { return Vec::new() };
        let bits = segment.bytes.len() as f64 * 8.0;
        let rate = segment.video.packets.len() as f64 / segment.duration;
        vec![
            ("Format".to_owned(), segment.video.description()),
            ("Pictures".to_owned(), format!("{rate:.0} per second")),
            ("Bitrate".to_owned(), format!("{:.1} Mbps", bits / segment.duration / 1e6)),
        ]
    }

    /// Whether the picture has the best quality.
    pub fn is_sharp(&self) -> bool {
        self.is_sharp
    }

    /// How punctual the pictures were so far.
    pub fn punctuality(&self) -> Punctuality {
        self.playback.punctuality()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stream_that_comes_back_replaces_the_old_one() {
        let (old, new) = (Arc::new(()), Arc::new(()));
        assert!(is_outdated(None, Some(&old)));
        assert!(!is_outdated(Some(&old), Some(&old)));
        assert!(!is_outdated(Some(&old), None));
        assert!(is_outdated(Some(&old), Some(&new)));
    }
}
