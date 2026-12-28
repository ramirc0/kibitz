//! One recording, and the part that it writes to.

use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::disk;
use crate::library::{INDEX, Library, NOTES, Part};

/// What became of a segment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// It is in the recording.
    Saved,
    /// It is missing in the recording, because there is no room. The next part is marked as coming after a gap.
    NoRoom,
    /// It is missing in the recording, because the disk refused it. A quota can do that.
    Refused,
    /// It is missing in the recording, because the disk is gone.
    DiskMissing,
}

/// A recording that runs. It ends when it is dropped, and gives back the room that it did not use.
pub struct Recording {
    library: Arc<Library>,
    folder: PathBuf,
    part: Option<Part>,
    /// The number of parts so far.
    parts: u32,
    /// Bytes per second that were announced. They count until there is a measurement.
    announced: f64,
    /// Bytes and seconds so far, for the size of the next part.
    seen: (f64, f64),
    /// Whether segments are missing since the last part.
    has_gap: bool,
}

impl Recording {
    pub(crate) fn new(library: Arc<Library>, folder: PathBuf, announced: f64) -> Self {
        Self { library, folder, announced, part: None, parts: 0, seen: (0.0, 0.0), has_gap: false }
    }

    /// The folder with the parts of this recording.
    ///
    /// # Examples
    ///
    /// See [`Library::keep`].
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Adds the next segment, which lasts `seconds`. `key` is what [`Library::pieces`] gives back for it.
    ///
    /// # Errors
    ///
    /// Fails if the disk has a problem other than being full or missing.
    ///
    /// # Examples
    ///
    /// See [`Library::record`].
    pub fn write(&mut self, segment: &[u8], key: i64, seconds: f64) -> io::Result<Outcome> {
        if !self.library.is_there() {
            self.part = None;
            self.has_gap = true;
            return Ok(Outcome::DiskMissing);
        }
        let size = segment.len() as u64;
        self.seen = (self.seen.0 + size as f64, self.seen.1 + seconds);
        if self.part.as_ref().is_none_or(|part| part.room < size) {
            self.close_part()?;
            self.part = self.next_part(size)?;
        }
        let Some(part) = &mut self.part else {
            self.has_gap = true;
            return Ok(Outcome::NoRoom);
        };
        let fits = part.is_booked || self.library.room()? >= size;
        let written = if fits { part.file.write_all(segment) } else { Err(ErrorKind::StorageFull.into()) };
        match written {
            Ok(()) => {
                let place = format!("{key}\t{seconds}\t{}\t{}\t{size}\n", part.name, part.written);
                part.written += size;
                part.room -= size;
                self.append(INDEX, place.as_bytes())?;
                Ok(Outcome::Saved)
            }
            Err(error) if matches!(error.kind(), ErrorKind::StorageFull | ErrorKind::QuotaExceeded) => {
                self.close_part()?;
                self.has_gap = true;
                Ok(if fits { Outcome::Refused } else { Outcome::NoRoom })
            }
            Err(error) => Err(error),
        }
    }

    /// Adds something small to a file beside the video, such as chat. Says whether there was room for it.
    ///
    /// The recording must have a segment already.
    ///
    /// # Errors
    ///
    /// Fails if the disk has a problem other than being full or missing.
    ///
    /// # Examples
    ///
    /// ```
    /// # let folder = std::env::temp_dir().join(format!("note-example-{}", std::process::id()));
    /// # std::fs::create_dir_all(&folder)?;
    /// # let rules = recorder::Rules { limit: 1 << 20, floor: 0, step: 1 << 16, ..recorder::Rules::default() };
    /// # let library = recorder::Library::open(&folder, rules)?;
    /// let mut recording = library.record("channel", 500.0);
    /// recording.write(&[0; 1000], 0, 2.0)?;
    /// assert!(recording.write_note("chat.txt", b"hello\n")?);
    /// assert!(recording.folder().join("notes/chat.txt").exists());
    /// # std::fs::remove_dir_all(&folder)?;
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn write_note(&self, name: &str, text: &[u8]) -> io::Result<bool> {
        if !self.library.is_there() || !self.folder.exists() {
            return Ok(false);
        }
        fs::create_dir_all(self.folder.join(NOTES))?;
        self.append(&format!("{NOTES}/{name}"), text)
    }

    fn append(&self, name: &str, text: &[u8]) -> io::Result<bool> {
        let free = disk::free_space_lately(&self.folder)?;
        if free < self.library.rules().floor + text.len() as u64 {
            return Ok(false);
        }
        let mut file = OpenOptions::new().create(true).append(true).open(self.folder.join(name))?;
        match file.write_all(text) {
            Ok(()) => Ok(true),
            Err(error) if matches!(error.kind(), ErrorKind::StorageFull | ErrorKind::QuotaExceeded) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Books the next part. After a stop, a whole part has to fit.
    fn next_part(&mut self, segment: u64) -> io::Result<Option<Part>> {
        let rules = self.library.rules();
        let rate = if self.seen.1 > rules.least { self.seen.0 / self.seen.1 } else { self.announced };
        let wanted = ((rate * rules.part) as u64).max(segment);
        let least = if self.has_gap { wanted } else { ((rate * rules.least) as u64).max(segment) };
        let mark = if self.has_gap { "-after-gap" } else { "" };
        let name = format!("{:05}{mark}.ts", self.parts);
        let part = self.library.book(&self.folder, &name, wanted, least)?;
        if part.is_some() {
            self.parts += 1;
            self.has_gap = false;
        }
        Ok(part)
    }

    /// Gives back the room that the current part did not use, and drops a segment that is not complete.
    fn close_part(&mut self) -> io::Result<()> {
        match self.part.take() {
            Some(part) => part.file.set_len(part.written),
            None => Ok(()),
        }
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        // The room stays booked if this fails. Nothing is lost.
        let _ = self.close_part();
        self.library.end(&self.folder);
    }
}
