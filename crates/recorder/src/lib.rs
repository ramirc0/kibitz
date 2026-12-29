//! Records streams to a folder without ever filling its disk.
//!
//! A recording is a folder of parts. Each part books its room on the disk before anything is written to it, so
//! other programs cannot take that room away. When a part is full, the next one is booked after a fresh look at the
//! disk. If no room is left, the oldest recordings go or the recording stops, as [`Rules::when_full`] says.

mod added;
mod disk;
mod library;
mod recording;
mod rewind;

pub use added::Added;
pub use disk::free_space_lately;
pub use library::{Library, Playing, Room, Rules, Saved, WhenFull};
pub use recording::{Outcome, Recording};
pub use rewind::{Piece, Rewind, RewindLimits};
