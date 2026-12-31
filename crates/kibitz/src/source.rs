//! Where streams come from: from Twitch, or from recordings.

use std::path::Path;
use std::sync::atomic::AtomicBool;

#[cfg(test)]
use anyhow::Context;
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
    /// A live channel whose sessions break after one segment of two seconds. This many are left.
    #[cfg(test)]
    Fragile(u32),
    /// A live channel whose sessions bring nothing. Its streamer is away. This many are left.
    #[cfg(test)]
    Silent(u32),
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

    /// Opens the channel `name` again after its session broke, and goes on with the clock of the stream.
    pub fn again(&self, name: &str) -> Result<Self> {
        match self {
            Self::Twitch(session) => session.again().map(Self::Twitch),
            #[cfg(test)]
            Self::Fragile(left) => Ok(Self::Fragile(left.checked_sub(1).context("offline")?)),
            #[cfg(test)]
            Self::Silent(left) => Ok(Self::Silent(left.checked_sub(1).context("offline")?)),
            _ => Self::open(name),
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
            #[cfg(test)]
            Self::Fragile(left) => {
                if *left > 0 {
                    shelf.put(crate::segment::Segment::empty(from.unwrap_or(Moment(0)), 2.0));
                }
                anyhow::bail!("broken")
            }
            #[cfg(test)]
            Self::Silent(_) => {
                std::thread::sleep(std::time::Duration::from_millis(100));
                Err(crate::live::Silence.into())
            }
        }
    }
}
