//! Open channels, which stay warm in the background, and the screens that show them.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;

use crate::moment::Clock;
use crate::picture::Picture;
use crate::playback::{Playback, Punctuality};
use crate::segment::Shelf;
use crate::source::{Quality, Source};

/// Seconds between the newest segment and the picture. Segments arrive every two seconds.
const DELAY: f64 = 4.0;

/// Seconds of a stream that stay in memory.
const KEPT: f64 = 20.0;

/// How long an offline channel is left alone.
const RETRY: Duration = Duration::from_secs(30);

/// Sets a flag when it is dropped, to end the threads that watch it.
#[derive(Default)]
struct EndOnDrop(Arc<AtomicBool>);

impl Drop for EndOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// A stream that runs right now, with its warm quality in memory.
pub struct Stream {
    source: Source,
    warm: Arc<Shelf>,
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
        let channel = Self {
            name: name.to_owned(),
            stream: Arc::default(),
            _end: EndOnDrop::default(),
        };
        let (name, stream, ended) = (
            channel.name.clone(),
            channel.stream.clone(),
            channel._end.0.clone(),
        );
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
        self.stream
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// Follows a channel in warm quality until its stream ends.
fn keep_warm(name: &str, slot: &Mutex<Option<Arc<Stream>>>, ended: &AtomicBool) -> Result<()> {
    let stream = Arc::new(Stream {
        source: Source::open(name)?,
        warm: Arc::new(Shelf::new(KEPT)),
    });
    *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(stream.clone());
    let result = stream
        .source
        .follow(Quality::Warm, &stream.warm, None, ended);
    *slot.lock().unwrap_or_else(PoisonError::into_inner) = None;
    result
}

/// Shows a stream: at once in warm quality, and in full quality when asked to.
pub struct Screen {
    stream: Arc<Stream>,
    clock: Arc<Clock>,
    playback: Playback,
    /// The playback in full quality, until its first picture is due.
    sharper: Option<Playback>,
    full: Option<EndOnDrop>,
}

impl Screen {
    /// Starts to decode what is in memory. There is no screen before the first segment.
    pub fn open(stream: Arc<Stream>) -> Option<Self> {
        let clock = Arc::new(stream.warm.clock(DELAY)?);
        let playback = Playback::start(stream.warm.clone(), clock.clone());
        Some(Self {
            stream,
            clock,
            playback,
            sharper: None,
            full: None,
        })
    }

    /// Starts to download the best quality. It takes over by itself.
    pub fn sharpen(&mut self) {
        if self.full.is_some() {
            return;
        }
        let shelf = Arc::new(Shelf::new(KEPT));
        let end = EndOnDrop::default();
        let (stream, ended, from) = (
            self.stream.clone(),
            end.0.clone(),
            self.clock.due(Instant::now()),
        );
        self.sharper = Some(Playback::start(shelf.clone(), self.clock.clone()));
        self.full = Some(end);
        thread::spawn(move || {
            if let Err(error) = stream
                .source
                .follow(Quality::Full, &shelf, Some(from), &ended)
            {
                log::warn!("full quality ended: {error:#}");
            }
        });
    }

    /// Whether another picture is due at `now`.
    pub fn is_due(&self, now: Instant) -> bool {
        self.playback.is_due(now)
            || self
                .sharper
                .as_ref()
                .is_some_and(|sharper| sharper.is_due(now))
    }

    /// The picture that is due at `now`. The display refreshes every `refresh` seconds.
    pub fn picture(&mut self, now: Instant, refresh: f64) -> Option<Picture> {
        // Both qualities run on one clock. What is due in full quality is the picture that would have come next.
        if let Some(sharper) = self.sharper.take_if(|sharper| sharper.is_due(now)) {
            self.playback = sharper;
        }
        self.playback.picture(now, refresh)
    }

    /// Whether the picture has the best quality.
    pub fn is_sharp(&self) -> bool {
        self.full.is_some() && self.sharper.is_none()
    }

    /// How punctual the pictures were so far.
    pub fn punctuality(&self) -> Punctuality {
        self.playback.punctuality()
    }
}
