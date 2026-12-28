//! A file that somebody adds to a recording later.

use std::fs::File;
use std::io::{self, ErrorKind, Seek, SeekFrom, Write};

use crate::disk;

/// A file beside the video of a recording, whose room is booked. It takes no byte more than that.
///
/// What it has not used comes back when it is dropped.
///
/// # Examples
///
/// See [`Library::add_file`](crate::Library::add_file).
pub struct Added {
    file: File,
    size: u64,
}

impl Added {
    pub(crate) fn new(file: File, size: u64) -> Self {
        Self { file, size }
    }
}

impl Write for Added {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let left = self.size.saturating_sub(self.file.stream_position()?);
        if left == 0 && !bytes.is_empty() {
            return Err(ErrorKind::StorageFull.into());
        }
        self.file.write(&bytes[..bytes.len().min(left as usize)])
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

impl Seek for Added {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.file.seek(position)
    }
}

impl Drop for Added {
    fn drop(&mut self) {
        // The room stays booked if this fails. Nothing is lost.
        let _ = self.file.metadata().and_then(|written| disk::give_back(&self.file, written.len()));
    }
}
