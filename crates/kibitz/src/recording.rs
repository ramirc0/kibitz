//! Recordings that play like a live channel, for tests without a network.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;

use crate::moment::{Clock, Moment};
use crate::segment::{Segment, Shelf, read_recording};
use crate::source::Quality;

/// Two recordings of the same stretch of a stream, one in each quality.
pub struct Recording {
    warm: Vec<Segment>,
    full: Vec<Segment>,
    /// The clock of the pretended broadcast.
    live: Clock,
}

impl Recording {
    /// Reads both files. The first segment is live right now.
    pub fn open(warm: &Path, full: &Path) -> Result<Self> {
        let mut warm = read_recording(warm, Moment(0))?;
        let mut full = read_recording(full, Moment(0))?;
        let count = warm.len().min(full.len());
        warm.truncate(count);
        full.truncate(count);
        let live = Clock::new(Instant::now(), warm[0].end());
        Ok(Self { warm, full, live })
    }

    /// Both qualities of a stream that is live since the first segment.
    pub fn live(warm: Vec<Segment>, full: Vec<Segment>) -> Self {
        let live = Clock::new(Instant::now(), Moment::now());
        Self { warm, full, live }
    }

    /// Puts segments on `shelf`, each one when its last picture is live. It starts over at the end of the file.
    pub fn follow(&self, quality: Quality, shelf: &Shelf, from: Option<Moment>, ended: &AtomicBool) {
        let segments = match quality {
            Quality::Warm => &self.warm,
            Quality::UpTo(_) | Quality::Recorded => &self.full,
        };
        let length: f64 = self.warm.iter().map(|segment| segment.duration).sum();
        for round in 0.. {
            for segment in segments {
                let ahead = f64::from(round) * length;
                if from.is_some_and(|from| segment.end() + ahead <= from) {
                    continue;
                }
                let early = segment.end() + ahead - self.live.due(Instant::now());
                if early > 0.0 {
                    shelf.begin();
                    thread::sleep(Duration::from_secs_f64(early));
                }
                if ended.load(Ordering::Relaxed) {
                    return;
                }
                shelf.put(segment.moved(ahead));
            }
        }
    }
}
