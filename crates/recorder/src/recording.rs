//! One recording, and the part that it writes to.

use std::collections::BTreeMap;
use std::fs::{self, File};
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

/// A file beside the video that grows bit by bit. Its room is booked ahead, so that it always counts.
struct Beside {
    file: File,
    written: u64,
    booked: u64,
}

impl Beside {
    fn create(path: &Path) -> io::Result<Self> {
        Ok(Self { file: File::options().append(true).create_new(true).open(path)?, written: 0, booked: 0 })
    }

    /// Books room for `size` more bytes. Says whether there was any.
    fn make_room(&mut self, size: u64, library: &Library) -> io::Result<bool> {
        let needed = (self.written + size).saturating_sub(self.booked);
        if needed > 0 {
            let Some(booked) = library.book_beside(&self.file, self.booked, needed)? else { return Ok(false) };
            self.booked += booked;
        }
        Ok(true)
    }

    /// Adds `text` if there is room for it. Says whether there was.
    fn append(&mut self, text: &[u8], library: &Library) -> io::Result<bool> {
        if !self.make_room(text.len() as u64, library)? {
            return Ok(false);
        }
        let written = self.file.write_all(text);
        if written.is_ok() {
            self.written += text.len() as u64;
        } else {
            // Half of a line would spoil the next one.
            disk::give_back(&self.file, self.written)?;
            self.booked = self.written;
        }
        unless_full(written)
    }
}

impl Drop for Beside {
    fn drop(&mut self) {
        // The room stays booked if this fails. Nothing is lost.
        let _ = disk::give_back(&self.file, self.written);
    }
}

/// Whether something was written. A full disk is no error.
fn unless_full(written: io::Result<()>) -> io::Result<bool> {
    match written {
        Err(error) if matches!(error.kind(), ErrorKind::StorageFull | ErrorKind::QuotaExceeded) => Ok(false),
        written => written.map(|()| true),
    }
}

/// A recording that runs. It ends when it is dropped, and gives back the room that it did not use.
pub struct Recording {
    library: Arc<Library>,
    folder: PathBuf,
    part: Option<Part>,
    /// Says where each segment is.
    index: Option<Beside>,
    notes: BTreeMap<String, Beside>,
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
        Self {
            library,
            folder,
            announced,
            part: None,
            index: None,
            notes: BTreeMap::new(),
            parts: 0,
            seen: (0.0, 0.0),
            has_gap: false,
        }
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
    /// Fails if the disk has a problem other than being full or missing. The segment is then missing in the recording,
    /// as with [`Outcome::Refused`], and the next one can still be added.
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
        self.seen = (self.seen.0 + segment.len() as f64, self.seen.1 + seconds);
        let outcome = self.add(segment, key, seconds);
        if !matches!(outcome, Ok(Outcome::Saved)) {
            self.has_gap = true;
            self.close_part()?;
        }
        outcome
    }

    fn add(&mut self, segment: &[u8], key: i64, seconds: f64) -> io::Result<Outcome> {
        let size = segment.len() as u64;
        if self.part.as_ref().is_none_or(|part| part.room < size) {
            self.close_part()?;
            self.open_part(size)?;
        }
        let (Some(part), Some(index)) = (&mut self.part, &mut self.index) else { return Ok(Outcome::NoRoom) };
        if !part.is_booked && self.library.room()? < size {
            return Ok(Outcome::NoRoom);
        }
        if !unless_full(part.file.write_all(segment))? {
            return Ok(Outcome::Refused);
        }
        let place = format!("{key}\t{seconds}\t{}\t{}\t{size}\n", part.name, part.written);
        if !index.append(place.as_bytes(), &self.library)? {
            // Nobody could find the segment again.
            return Ok(Outcome::NoRoom);
        }
        part.written += size;
        part.room -= size;
        Ok(Outcome::Saved)
    }

    /// Adds something small to a file beside the video, such as chat. Says whether there was room for it.
    ///
    /// There is none before the first segment, and none while the recording waits for room.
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
    /// # let rules = recorder::Rules { limit: 1 << 20, floor: 0, step: 1 << 16, notes: 1 << 12, ..recorder::Rules::default() };
    /// # let library = recorder::Library::open(&folder, rules)?;
    /// let mut recording = library.record("channel", 500.0);
    /// recording.write(&[0; 1000], 0, 2.0)?;
    /// assert!(recording.write_note("chat.txt", b"hello\n")?);
    /// assert!(recording.folder().join("notes/chat.txt").exists());
    /// # std::fs::remove_dir_all(&folder)?;
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn write_note(&mut self, name: &str, text: &[u8]) -> io::Result<bool> {
        if !self.library.is_there() || self.part.is_none() {
            return Ok(false);
        }
        if !self.notes.contains_key(name) {
            let notes = self.folder.join(NOTES);
            fs::create_dir_all(&notes)?;
            self.notes.insert(name.to_owned(), Beside::create(&notes.join(name))?);
        }
        self.notes.get_mut(name).map_or(Ok(false), |note| note.append(text, &self.library))
    }

    /// Books the next part, if there is room. After a stop, a whole part has to fit.
    fn open_part(&mut self, segment: u64) -> io::Result<()> {
        let rules = self.library.rules();
        let rate = if self.seen.1 > rules.least { self.seen.0 / self.seen.1 } else { self.announced };
        let wanted = ((rate * rules.part) as u64).max(segment);
        let least = if self.has_gap { wanted } else { ((rate * rules.least) as u64).max(segment) };
        let mark = if self.has_gap { "-after-gap" } else { "" };
        let name = format!("{:05}{mark}.ts", self.parts);
        self.part = self.library.book(&self.folder, &name, wanted, least)?;
        if self.part.is_some() {
            self.parts += 1;
            self.has_gap = false;
            let index = self.folder.join(INDEX);
            // Somebody may have deleted the folder, and everything in it.
            if self.index.is_none() || !index.exists() {
                self.notes.clear();
                self.index = Some(Beside::create(&index)?);
            }
        }
        Ok(())
    }

    /// Gives back the room that the current part did not use, and drops a segment that is not complete.
    fn close_part(&mut self) -> io::Result<()> {
        match self.part.take() {
            Some(part) => disk::give_back(&part.file, part.written),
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
