//! The folder with all recordings, and the rule that decides who gets room in it.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::disk::{self, Booked};
use crate::recording::Recording;

/// Marks a folder as a recording. Nothing without it is ever deleted.
const MARK: &str = ".recording";

/// Marks a recording that is never deleted to make room.
const KEPT: &str = ".kept";

/// What happens when a limit is reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WhenFull {
    /// Recording stops until there is room again.
    Stop,
    /// The oldest recordings are deleted, as a security camera does it.
    DeleteOldest,
}

/// How much room recordings may take, and how they book it.
#[derive(Clone, Copy, Debug)]
pub struct Rules {
    /// The most bytes that all recordings take together.
    pub limit: u64,
    /// The bytes that stay free on the disk, whoever fills it.
    pub floor: u64,
    /// What happens when no room is left.
    pub when_full: WhenFull,
    /// The seconds that a part books at once.
    pub part: f64,
    /// The seconds that must fit at least, or else the recording stops.
    pub least: f64,
    /// The bytes that are booked with one call.
    pub step: u64,
}

impl Default for Rules {
    /// The limits that the app starts with. It stops at them.
    fn default() -> Self {
        Self {
            limit: 100_000_000_000,
            floor: 20_000_000_000,
            when_full: WhenFull::Stop,
            part: 600.0,
            least: 60.0,
            step: 16 << 20,
        }
    }
}

/// What all recordings of a library share.
#[derive(Default)]
struct Shared {
    running: BTreeSet<PathBuf>,
    /// Bytes that must be booked before anything else is deleted. Half of what the last deletion freed.
    unpaid: u64,
}

/// A folder with recordings.
pub struct Library {
    folder: PathBuf,
    device: u64,
    rules: Rules,
    shared: Mutex<Shared>,
}

/// A new part of a recording, and the room it has.
pub(crate) struct Part {
    pub(crate) file: File,
    /// Bytes of whole segments in the file.
    pub(crate) written: u64,
    /// Bytes that can still be written.
    pub(crate) room: u64,
    /// Whether the room is booked, so that no other program can take it.
    pub(crate) is_booked: bool,
}

impl Library {
    /// Opens the folder `folder`, which must exist.
    ///
    /// # Errors
    ///
    /// Fails if the folder is missing or cannot be read.
    ///
    /// # Examples
    ///
    /// ```
    /// use recorder::{Library, Rules};
    ///
    /// let folder = std::env::temp_dir();
    /// let library = Library::open(&folder, Rules::default())?;
    /// println!("{} bytes of recordings", library.size()?);
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn open(folder: &Path, rules: Rules) -> io::Result<Arc<Self>> {
        let folder = folder.canonicalize()?;
        let device = disk::device_of(&folder)?;
        Ok(Arc::new(Self { folder, device, rules, shared: Mutex::default() }))
    }

    /// Starts a recording. Its folder appears with its first segment.
    ///
    /// `rate` is the expected number of bytes per second. It sizes the first part, until enough has been measured.
    ///
    /// # Examples
    ///
    /// ```
    /// use recorder::{Library, Outcome, Rules};
    ///
    /// let folder = std::env::temp_dir().join(format!("record-example-{}", std::process::id()));
    /// std::fs::create_dir_all(&folder)?;
    /// let library = Library::open(&folder, Rules { limit: 1 << 20, floor: 0, step: 1 << 16, ..Rules::default() })?;
    /// let mut recording = library.record("channel", 500.0);
    /// assert_eq!(recording.write(&[0; 1000], 2.0)?, Outcome::Saved);
    /// # std::fs::remove_dir_all(&folder)?;
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn record(self: &Arc<Self>, name: &str, rate: f64) -> Recording {
        let started = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_micros();
        let folder = self.folder.join(format!("{started:017} {name}"));
        self.shared().running.insert(folder.clone());
        Recording::new(self.clone(), folder, rate, self.rules)
    }

    /// Bytes that all recordings take, with the room that they have booked.
    ///
    /// # Errors
    ///
    /// Fails if the folder cannot be read.
    ///
    /// # Examples
    ///
    /// See [`Library::open`].
    pub fn size(&self) -> io::Result<u64> {
        self.recordings()?.iter().map(|recording| size_of(recording)).sum()
    }

    /// Protects a recording from being deleted to make room.
    ///
    /// # Errors
    ///
    /// Fails if the mark cannot be written.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # let library = recorder::Library::open(std::path::Path::new("."), recorder::Rules::default())?;
    /// let mut recording = library.record("channel", 500.0);
    /// recording.write(&[0; 1000], 2.0)?;
    /// library.keep(recording.folder())?;
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn keep(&self, recording: &Path) -> io::Result<()> {
        File::create(recording.join(KEPT)).map(drop)
    }

    /// Whether the disk is still the one on which the library was opened.
    pub(crate) fn is_there(&self) -> bool {
        disk::device_of(&self.folder).is_ok_and(|device| device == self.device)
    }

    /// Bytes that recordings may still take: up to their limit, or down to the floor of the disk.
    pub(crate) fn room(&self) -> io::Result<u64> {
        let below_limit = self.rules.limit.saturating_sub(self.size()?);
        let above_floor = disk::free_space(&self.folder)?.saturating_sub(self.rules.floor);
        Ok(below_limit.min(above_floor))
    }

    /// Books `wanted` bytes for a new part of `recording`, or fewer. There is no part if fewer than `least` fit.
    pub(crate) fn book(&self, recording: &Path, name: &str, wanted: u64, least: u64) -> io::Result<Option<Part>> {
        let mut shared = self.shared();
        // Disks hand out whole blocks.
        let block = disk::block_size(&self.folder)?;
        let wanted = wanted.next_multiple_of(block);
        let mut room = self.room()?;
        if room < wanted && shared.unpaid == 0 && self.rules.when_full == WhenFull::DeleteOldest {
            let freed = self.make_room(wanted, &shared.running)?;
            shared.unpaid = freed / 2;
            room = self.room()?;
        }
        let fitting = wanted.min(room / block * block);
        if fitting < least {
            return Ok(None);
        }
        if !recording.exists() {
            fs::create_dir(recording)?;
            File::create(recording.join(MARK))?;
        }
        let path = recording.join(name);
        let file = File::create_new(&path)?;
        let (room, is_booked) = match disk::book(&file, fitting, self.rules.step)? {
            Booked::Bytes(booked) => (booked, true),
            Booked::Impossible => (fitting, false),
        };
        if room < least {
            fs::remove_file(path)?;
            return Ok(None);
        }
        shared.unpaid = shared.unpaid.saturating_sub(room);
        Ok(Some(Part { file, written: 0, room, is_booked }))
    }

    /// Notes that a recording has ended.
    pub(crate) fn end(&self, recording: &Path) {
        self.shared().running.remove(recording);
    }

    /// Deletes until `wanted` bytes are free or nothing is left to delete. Says how many bytes that were.
    fn make_room(&self, wanted: u64, running: &BTreeSet<PathBuf>) -> io::Result<u64> {
        let mut freed = 0;
        while freed < wanted {
            let size = match self.delete_oldest(running)? {
                0 => self.cut_beginning(running)?,
                size => size,
            };
            if size == 0 {
                break;
            }
            freed += size;
        }
        Ok(freed)
    }

    /// Deletes the oldest recording that is neither running nor kept, and says how large it was.
    fn delete_oldest(&self, running: &BTreeSet<PathBuf>) -> io::Result<u64> {
        for recording in self.recordings()? {
            let size = size_of(&recording)?;
            if size == 0 || running.contains(&recording) || recording.join(KEPT).exists() {
                continue;
            }
            for part in parts_of(&recording)? {
                fs::remove_file(part)?;
            }
            fs::remove_file(recording.join(MARK))?;
            // Something else may lie in this folder. Then it stays.
            let _ = fs::remove_dir(&recording);
            return Ok(size);
        }
        Ok(0)
    }

    /// Deletes the first part of the largest running recording, and says how large it was.
    ///
    /// The newest two parts stay. One of them is being written.
    fn cut_beginning(&self, running: &BTreeSet<PathBuf>) -> io::Result<u64> {
        let mut largest = (0, Vec::new());
        for recording in self.recordings()?.iter().filter(|recording| running.contains(*recording)) {
            let size = size_of(recording)?;
            if size > largest.0 {
                largest = (size, parts_of(recording)?);
            }
        }
        let [first, _, _, ..] = &largest.1[..] else {
            return Ok(0);
        };
        let size = disk::taken_by(first)?;
        fs::remove_file(first)?;
        Ok(size)
    }

    /// The folders of all recordings, the oldest first.
    fn recordings(&self) -> io::Result<Vec<PathBuf>> {
        let mut recordings = Vec::new();
        for entry in fs::read_dir(&self.folder)? {
            let path = entry?.path();
            if path.join(MARK).exists() {
                recordings.push(path);
            }
        }
        recordings.sort();
        Ok(recordings)
    }

    fn shared(&self) -> MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Bytes that the parts of a recording take.
fn size_of(recording: &Path) -> io::Result<u64> {
    parts_of(recording)?.iter().map(|part| disk::taken_by(part)).sum()
}

/// The parts of a recording, the first one first.
fn parts_of(recording: &Path) -> io::Result<Vec<PathBuf>> {
    let mut parts = Vec::new();
    for entry in fs::read_dir(recording)? {
        let path = entry?.path();
        if path.extension().is_some_and(|extension| extension == "ts") {
            parts.push(path);
        }
    }
    parts.sort();
    Ok(parts)
}
