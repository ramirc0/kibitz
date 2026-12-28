//! Playing a stream: a thread decodes ahead, and the window takes the picture that is due.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;

use crate::decoder::Decoder;
use crate::moment::{Clock, Moment};
use crate::picture::Picture;
use crate::segment::Shelf;

/// Pictures decoded ahead of time.
const AHEAD: usize = 5;

/// How many pictures were due, and how many of them came late or were left out.
#[derive(Clone, Copy, Debug, Default)]
pub struct Punctuality {
    /// Pictures that were due.
    pub due: u64,
    /// Pictures that showed more than one refresh late, or were left out.
    pub late: u64,
}

/// Pictures between the thread that decodes them and the window that shows them.
#[derive(Default)]
struct Queue {
    pictures: Mutex<VecDeque<Picture>>,
    room: Condvar,
    /// Pictures that were decoded too late to show.
    left_out: AtomicU64,
    /// Whether the window has shown a picture.
    showing: AtomicBool,
    stopped: AtomicBool,
}

impl Queue {
    fn pictures(&self) -> MutexGuard<'_, VecDeque<Picture>> {
        self.pictures.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn stopped(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
    }

    /// Adds a picture as soon as there is room.
    fn push(&self, picture: Picture) {
        let mut pictures = self
            .room
            .wait_while(self.pictures(), |pictures| pictures.len() >= AHEAD && !self.stopped())
            .unwrap_or_else(PoisonError::into_inner);
        pictures.push_back(picture);
    }
}

/// Plays one stream in one quality.
pub struct Playback {
    clock: Arc<Clock>,
    queue: Arc<Queue>,
    current: Option<Picture>,
    punctuality: Punctuality,
}

impl Playback {
    /// Starts to decode what is due on `clock`, from the segments on `shelf`.
    pub fn start(shelf: Arc<Shelf>, clock: Arc<Clock>) -> Self {
        let queue = Arc::new(Queue::default());
        let playback =
            Self { clock: clock.clone(), queue: queue.clone(), current: None, punctuality: Punctuality::default() };
        thread::spawn(move || {
            if let Err(error) = decode(&shelf, &clock, &queue) {
                log::error!("decoding stopped: {error:#}");
            }
        });
        playback
    }

    /// Whether another picture is due at `now`.
    pub fn is_due(&self, now: Instant) -> bool {
        let due = self.clock.due(now);
        self.queue.pictures().front().is_some_and(|picture| picture.moment <= due)
    }

    /// The picture that is due at `now`. The screen refreshes every `refresh` seconds.
    pub fn picture(&mut self, now: Instant, refresh: f64) -> Option<Picture> {
        let due = self.clock.due(now);
        let mut pictures = self.queue.pictures();
        let count = pictures.iter().take_while(|picture| picture.moment <= due).count();
        let picture = pictures.drain(..count).next_back();
        drop(pictures);
        if let Some(picture) = picture {
            self.queue.room.notify_one();
            let delay = due - picture.moment;
            // The first picture after changing channels is not late. Its past was left out on purpose.
            let left_out = self.queue.left_out.swap(0, Ordering::Relaxed);
            if self.current.is_some() {
                self.punctuality.due += count as u64 + left_out;
                self.punctuality.late += count as u64 - 1 + left_out + u64::from(delay > refresh);
            }
            self.current = Some(picture);
            self.queue.showing.store(true, Ordering::Relaxed);
            self.keep_in_step(delay, refresh);
        }
        self.current.clone()
    }

    /// How punctual the pictures were so far.
    pub fn punctuality(&self) -> Punctuality {
        self.punctuality
    }

    /// Moves the clock a little, so that pictures become due halfway between two refreshes.
    ///
    /// A picture that is due right at a refresh would otherwise show one refresh early or late by chance.
    fn keep_in_step(&self, delay: f64, refresh: f64) {
        let off = delay.rem_euclid(refresh) - refresh / 2.0;
        self.clock.shift(-off * 0.02);
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        self.queue.stopped.store(true, Ordering::Relaxed);
        self.queue.room.notify_all();
    }
}

/// Decodes the segments one after the other until the playback is dropped.
fn decode(shelf: &Shelf, clock: &Clock, queue: &Queue) -> Result<()> {
    let mut decoder = None;
    let mut next: Option<Moment> = None;
    while !queue.stopped() {
        let from = next.unwrap_or_else(|| clock.due(Instant::now()));
        let Some(segment) = shelf.at(from, Duration::from_millis(100)) else {
            continue;
        };
        // After an ad break, a segment can begin before the end of the last one.
        if next.is_some()
            && queue.showing.load(Ordering::Relaxed)
            && let Some(late) = clock.go_on_from(segment.start.max(from), Instant::now())
        {
            log::warn!("{} stood still, because a segment came {late:.2} s late", shelf.name);
        }
        let decoder = match &mut decoder {
            Some(decoder) => decoder,
            None => decoder.insert(Decoder::new(&segment.video.parameters)?),
        };
        let interval = segment.duration / segment.video.packets.len() as f64;
        for packet in &segment.video.packets {
            decoder.feed(packet)?;
            while let Some(frame) = decoder.next_frame()? {
                let Some(moment) = frame.pts().map(Moment) else {
                    continue;
                };
                if next.is_some() && moment < from {
                    continue;
                }
                // The picture before the one that is due still shows until then.
                if moment + interval < clock.due(Instant::now()) {
                    queue.left_out.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                queue.push(Picture::new(decoder.move_to_the_chip(frame)?, moment)?);
                if queue.stopped() {
                    return Ok(());
                }
            }
        }
        next = Some(segment.end());
    }
    Ok(())
}
