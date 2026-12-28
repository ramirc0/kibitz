//! Where streams come from: from Twitch, or from recordings.

use std::path::Path;
use std::sync::atomic::AtomicBool;

use anyhow::Result;

use crate::live::Session;
use crate::moment::Moment;
use crate::recording::Recording;
use crate::segment::Shelf;
use crate::stage;

/// The qualities in which the app uses a stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    /// 360p, for channels in the background.
    Warm,
    /// The best quality on offer whose pictures have at most this many lines.
    UpTo(u32),
    /// The best quality throughout, for recordings. They can wait for a copy that comes later.
    Recorded,
}

impl Quality {
    /// The best quality on offer.
    pub const BEST: Self = Self::UpTo(u32::MAX);
}

/// Where the segments of a channel come from.
pub enum Source {
    /// A live channel.
    Twitch(Session),
    /// Video from files that plays in a loop.
    Recording(Recording),
    /// A recording of the viewer, which is on disk as a whole.
    Saved,
}

impl Source {
    /// Opens the live channel with this name, or the recordings in `WARM:FULL`.
    pub fn open(name: &str) -> Result<Self> {
        if let Some(stream) = stage::stream(name) {
            return stream.map(Self::Recording);
        }
        match name.split_once(':') {
            Some((warm, full)) => Recording::open(Path::new(warm), Path::new(full)).map(Self::Recording),
            None => Session::open(name).map(Self::Twitch),
        }
    }

    /// Puts the segments of one quality on `shelf` until the stream ends or `ended` is set.
    ///
    /// It begins with the segment that holds `from`, or else with the newest ones.
    pub fn follow(&self, quality: Quality, shelf: &Shelf, from: Option<Moment>, ended: &AtomicBool) -> Result<()> {
        match self {
            Self::Twitch(session) => session.follow(quality, shelf, from, ended),
            Self::Recording(recording) => {
                recording.follow(quality, shelf, from, ended);
                Ok(())
            }
            Self::Saved => Ok(()),
        }
    }
}
