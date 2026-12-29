//! The folder with all recordings, and the rule that decides who gets room in it.

use std::collections::{BTreeSet, HashMap};
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::added::Added;
use crate::disk::{self, Booked, if_there};
use crate::recording::Recording;
use crate::rewind::Piece;

/// Marks a folder as a recording. Nothing without it is ever deleted.
const MARK: &str = ".recording";

/// Marks a recording that is never deleted to make room.
const KEPT: &str = ".kept";

/// Marks a recording that somebody deleted. It goes when they are sure, or when its room is needed.
const DISCARDED: &str = ".deleted";

/// Says where each segment of a recording is.
pub(crate) const INDEX: &str = "index.tsv";

/// The folder for what belongs to a recording besides its video.
pub(crate) const NOTES: &str = "notes";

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
    /// The bytes that a file beside the video books at once, such as its index or its chat.
    pub notes: u64,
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
            notes: 4 << 20,
        }
    }
}

impl Rules {
    /// Bytes that stay free for what lies beside a video. Its index has to grow with it, and chat should.
    fn spare(&self, block: u64) -> u64 {
        2 * self.notes.next_multiple_of(block)
    }
}

/// The recordings that must stay, whatever needs their room.
#[derive(Default)]
struct InUse {
    running: BTreeSet<PathBuf>,
    /// Several can play the same one.
    playing: Vec<PathBuf>,
}

/// A recording in a library.
#[derive(Clone, Debug)]
pub struct Saved {
    /// Where its files are.
    pub folder: PathBuf,
    /// The name that it was recorded under.
    pub name: String,
    /// When it began.
    pub started: SystemTime,
    /// Its length in seconds, without what is missing or was deleted.
    pub seconds: f64,
    /// Bytes that it takes, with the room that it has booked.
    pub size: u64,
    /// Whether it is safe from being deleted to make room.
    pub is_kept: bool,
    /// Whether it still grows.
    pub is_running: bool,
    /// Whether somebody deleted it. It can still come back.
    pub is_discarded: bool,
}

/// How much room a library has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Room {
    /// Bytes that all recordings take.
    pub used: u64,
    /// Bytes that are free on the disk.
    pub free: u64,
    /// Bytes that can still be recorded before the nearer one of both limits.
    pub left: u64,
}

/// Protects a recording from being deleted while it plays. The protection ends when this is dropped.
pub struct Playing {
    library: Arc<Library>,
    recording: PathBuf,
}

impl Drop for Playing {
    fn drop(&mut self) {
        let playing = &mut self.library.in_use().playing;
        if let Some(place) = playing.iter().position(|recording| *recording == self.recording) {
            playing.swap_remove(place);
        }
    }
}

/// A folder with recordings.
pub struct Library {
    folder: PathBuf,
    device: AtomicU64,
    rules: Mutex<Rules>,
    /// Bytes that must be booked before anything else is deleted. Half of what the last deletion freed.
    ///
    /// Whoever books room holds it, which can take as long as the disk does.
    unpaid: Mutex<u64>,
    /// Nobody holds it for more than a moment.
    in_use: Mutex<InUse>,
}

/// A new part of a recording, and the room it has.
pub(crate) struct Part {
    pub(crate) file: File,
    /// The name of the file.
    pub(crate) name: String,
    /// Bytes of whole segments in the file.
    pub(crate) written: u64,
    /// Bytes that can still be written.
    pub(crate) room: u64,
    /// Whether the room is booked, so that no other program can take it.
    pub(crate) is_booked: bool,
}

impl Library {
    /// Opens the folder `folder`, which must exist. Nothing else may record there at the time.
    ///
    /// # Errors
    ///
    /// Fails if the folder is missing.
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
        let device = disk::device_of(&folder)?.into();
        let rules = Mutex::new(rules);
        Ok(Arc::new(Self { folder, device, rules, unpaid: Mutex::default(), in_use: Mutex::default() }))
    }

    /// Gives back the room that a crash left booked. This looks at every file, which can take a while.
    ///
    /// # Errors
    ///
    /// Fails if a file cannot be read or changed.
    ///
    /// # Examples
    ///
    /// ```
    /// # use recorder::{Library, Rules};
    /// let library = Library::open(&std::env::temp_dir(), Rules::default())?;
    /// std::thread::spawn(move || library.recover());
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn recover(&self) -> io::Result<()> {
        for recording in self.recordings()? {
            for file in files_of(&recording)? {
                // Nobody can begin to write to it meanwhile.
                let in_use = self.in_use();
                if !in_use.has(&recording) {
                    give_back_unused(&file)?;
                }
            }
        }
        Ok(())
    }

    /// Uses other rules from now on.
    ///
    /// A lower limit deletes nothing by itself. Nothing is recorded until [`Library::trim`] or somebody makes room.
    ///
    /// # Examples
    ///
    /// ```
    /// use recorder::{Library, Rules};
    ///
    /// let library = Library::open(&std::env::temp_dir(), Rules::default())?;
    /// library.follow(Rules { limit: 50_000_000_000, ..Rules::default() });
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn follow(&self, rules: Rules) {
        *self.rules.lock().unwrap_or_else(PoisonError::into_inner) = rules;
    }

    pub(crate) fn rules(&self) -> Rules {
        *self.rules.lock().unwrap_or_else(PoisonError::into_inner)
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
    /// let library = Library::open(&folder, Rules { limit: 1 << 20, floor: 0, step: 1 << 16, notes: 1 << 12, ..Rules::default() })?;
    /// let mut recording = library.record("channel", 500.0);
    /// assert_eq!(recording.write(&[0; 1000], 0, 2.0)?, Outcome::Saved);
    /// # std::fs::remove_dir_all(&folder)?;
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn record(self: &Arc<Self>, name: &str, rate: f64) -> Recording {
        let mut started = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_micros();
        let folder = loop {
            let folder = self.folder.join(format!("{started:017} {name}"));
            if self.in_use().running.insert(folder.clone()) {
                break folder;
            }
            started += 1;
        };
        Recording::new(self.clone(), folder, rate)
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
    /// recording.write(&[0; 1000], 0, 2.0)?;
    /// library.keep(recording.folder())?;
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn keep(&self, recording: &Path) -> io::Result<()> {
        File::create(recording.join(KEPT)).map(drop)
    }

    /// Ends the protection that [`Library::keep`] gives.
    ///
    /// # Errors
    ///
    /// Fails if the mark cannot be removed.
    ///
    /// # Examples
    ///
    /// See [`Library::saved`].
    pub fn release(&self, recording: &Path) -> io::Result<()> {
        if_there(fs::remove_file(recording.join(KEPT))).map(drop)
    }

    /// Protects a recording for as long as it plays.
    ///
    /// # Examples
    ///
    /// ```
    /// # use recorder::{Library, Rules};
    /// # let library = Library::open(&std::env::temp_dir(), Rules::default())?;
    /// for recording in library.saved()? {
    ///     let _playing = library.play(&recording.folder);
    /// }
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn play(self: &Arc<Self>, recording: &Path) -> Playing {
        self.in_use().playing.push(recording.to_owned());
        Playing { library: self.clone(), recording: recording.to_owned() }
    }

    /// Adds a file of at most `size` bytes to a recording, and books its room. There is none if that does not fit.
    ///
    /// The file counts for the limit, and it goes with its recording. Nothing is deleted for it.
    ///
    /// # Errors
    ///
    /// Fails if there is a file with this name, or if the disk cannot be written to.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::io::Write;
    /// use recorder::{Library, Rules};
    ///
    /// let folder = std::env::temp_dir().join(format!("add-example-{}", std::process::id()));
    /// std::fs::create_dir_all(&folder)?;
    /// let library = Library::open(&folder, Rules { limit: 1 << 20, floor: 0, step: 1 << 16, notes: 1 << 12, ..Rules::default() })?;
    /// let mut recording = library.record("channel", 500.0);
    /// recording.write(&[0; 1000], 0, 2.0)?;
    /// if let Some((path, mut file)) = library.add_file(recording.folder(), "remarks.txt", 100)? {
    ///     file.write_all(b"The best round starts after an hour.")?;
    ///     println!("{} is written", path.display());
    /// }
    /// assert!(library.add_file(recording.folder(), "video.mp4", 1 << 30)?.is_none());
    /// # std::fs::remove_dir_all(&folder)?;
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn add_file(&self, recording: &Path, name: &str, size: u64) -> io::Result<Option<(PathBuf, Added)>> {
        // Nobody else books meanwhile.
        let _unpaid = self.unpaid();
        let block = disk::block_size(&self.folder)?;
        let wanted = size.next_multiple_of(block);
        let rules = self.rules();
        if self.room()? < wanted + rules.spare(block) {
            return Ok(None);
        }
        let notes = recording.join(NOTES);
        fs::create_dir_all(&notes)?;
        let path = notes.join(name);
        let file = disk::create_booked(&path, wanted, wanted, rules.step)?;
        Ok(file.map(|(file, _)| (path, Added::new(file, size))))
    }

    /// Marks a recording as deleted. It takes its room until [`Library::delete_discarded`], or until the room is needed.
    ///
    /// # Errors
    ///
    /// Fails if the mark cannot be written.
    ///
    /// # Examples
    ///
    /// See [`Library::saved`].
    pub fn discard(&self, recording: &Path) -> io::Result<()> {
        File::create(recording.join(DISCARDED)).map(drop)
    }

    /// Brings back a recording that was marked as deleted.
    ///
    /// # Errors
    ///
    /// Fails if the recording is gone.
    ///
    /// # Examples
    ///
    /// See [`Library::saved`].
    pub fn restore(&self, recording: &Path) -> io::Result<()> {
        fs::remove_file(recording.join(DISCARDED))
    }

    /// Deletes every recording that was marked as deleted, unless it runs or plays.
    ///
    /// # Errors
    ///
    /// Fails if a file cannot be deleted.
    ///
    /// # Examples
    ///
    /// See [`Library::saved`].
    pub fn delete_discarded(&self) -> io::Result<()> {
        self.free_discarded().map(drop)
    }

    /// All recordings, the newest first.
    ///
    /// # Errors
    ///
    /// Fails if the folder cannot be read.
    ///
    /// # Examples
    ///
    /// ```
    /// use recorder::{Library, Rules};
    ///
    /// let folder = std::env::temp_dir().join(format!("saved-example-{}", std::process::id()));
    /// std::fs::create_dir_all(&folder)?;
    /// let library = Library::open(&folder, Rules { limit: 1 << 20, floor: 0, step: 1 << 16, notes: 1 << 12, ..Rules::default() })?;
    /// library.record("channel", 500.0).write(&[0; 1000], 0, 2.0)?;
    ///
    /// let saved = &library.saved()?[0];
    /// assert_eq!((saved.name.as_str(), saved.seconds), ("channel", 2.0));
    /// library.keep(&saved.folder)?;
    /// library.release(&saved.folder)?;
    ///
    /// library.discard(&saved.folder)?;
    /// library.restore(&saved.folder)?;
    /// library.discard(&saved.folder)?;
    /// library.delete_discarded()?;
    /// assert!(library.saved()?.is_empty());
    /// # std::fs::remove_dir_all(&folder)?;
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn saved(&self) -> io::Result<Vec<Saved>> {
        let running = self.in_use().running.clone();
        let mut saved = Vec::new();
        for folder in self.recordings()?.into_iter().rev() {
            let written = folder.file_name().unwrap_or_default().to_string_lossy();
            let (started, name) = written.split_once(' ').unwrap_or(("", &written));
            saved.push(Saved {
                name: name.to_owned(),
                started: UNIX_EPOCH + Duration::from_micros(started.parse().unwrap_or(0)),
                seconds: self.pieces::<i64>(&folder)?.iter().map(|piece| piece.seconds).sum(),
                size: size_of(&folder)?,
                is_kept: folder.join(KEPT).exists(),
                is_running: running.contains(&folder),
                is_discarded: folder.join(DISCARDED).exists(),
                folder,
            });
        }
        Ok(saved)
    }

    /// The segments of a recording that are still there, the first one first.
    ///
    /// # Errors
    ///
    /// Fails if the recording cannot be read.
    ///
    /// # Examples
    ///
    /// ```
    /// use recorder::{Library, Rules};
    ///
    /// let folder = std::env::temp_dir().join(format!("pieces-example-{}", std::process::id()));
    /// std::fs::create_dir_all(&folder)?;
    /// let library = Library::open(&folder, Rules { limit: 1 << 20, floor: 0, step: 1 << 16, notes: 1 << 12, ..Rules::default() })?;
    /// let mut recording = library.record("channel", 500.0);
    /// recording.write(b"first", 1_000, 2.0)?;
    /// recording.write(b"second", 3_000, 2.0)?;
    ///
    /// let pieces = library.pieces::<i64>(recording.folder())?;
    /// assert_eq!((pieces[1].key, pieces[1].read()?), (3_000, b"second".to_vec()));
    /// # std::fs::remove_dir_all(&folder)?;
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn pieces<K: From<i64>>(&self, recording: &Path) -> io::Result<Vec<Piece<K>>> {
        let index = if_there(fs::read(recording.join(INDEX)))?.unwrap_or_default();
        let named = |part: PathBuf| Some((part.file_name()?.to_str()?.to_owned(), part));
        let parts: HashMap<String, PathBuf> = parts_of(recording)?.into_iter().filter_map(named).collect();
        let read = |line: &str| {
            let mut fields = line.split('\t');
            let (key, seconds) = (fields.next()?.parse::<i64>().ok()?, fields.next()?.parse().ok()?);
            let path = parts.get(fields.next()?)?.clone();
            let (offset, size) = (fields.next()?.parse().ok()?, fields.next()?.parse().ok()?);
            Some(Piece { key: K::from(key), seconds, offset, size, path })
        };
        // After a power cut, a line can hold anything.
        Ok(String::from_utf8_lossy(&index).lines().filter_map(read).collect())
    }

    /// How much room there is, as the system last counted it. On Btrfs, that can be 30 seconds ago.
    ///
    /// # Errors
    ///
    /// Fails if the disk cannot be asked.
    ///
    /// # Examples
    ///
    /// ```
    /// # use recorder::{Library, Rules};
    /// let library = Library::open(&std::env::temp_dir(), Rules::default())?;
    /// println!("{} bytes left", library.room_left()?.left);
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn room_left(&self) -> io::Result<Room> {
        let (rules, used) = (self.rules(), self.size()?);
        let free = disk::free_space_lately(&self.folder)?;
        let left = rules.limit.saturating_sub(used).min(free.saturating_sub(rules.floor));
        Ok(Room { used, free, left })
    }

    /// The oldest recordings, which have to go until the rest fits below the limit.
    ///
    /// Those that were marked as deleted go before them, and are not on this list.
    ///
    /// # Errors
    ///
    /// Fails if the folder cannot be read.
    ///
    /// # Examples
    ///
    /// See [`Library::trim`].
    pub fn beyond_limit(&self) -> io::Result<Vec<PathBuf>> {
        let unused = self.recordings()?.into_iter().filter(|recording| !self.in_use().has(recording));
        let (discarded, others): (Vec<_>, Vec<_>) = unused.partition(|recording| recording.join(DISCARDED).exists());
        let mut surplus = self.size()?.saturating_sub(self.rules().limit);
        for recording in discarded {
            surplus = surplus.saturating_sub(size_of(&recording)?);
        }
        let mut goes = Vec::new();
        for recording in others {
            if surplus > 0 && !recording.join(KEPT).exists() {
                surplus = surplus.saturating_sub(size_of(&recording)?);
                goes.push(recording);
            }
        }
        Ok(goes)
    }

    /// Deletes the recordings on the list `named`, if they are still beyond the limit.
    ///
    /// # Errors
    ///
    /// Fails if a file cannot be deleted.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # use recorder::{Library, Rules};
    /// # let library = Library::open(std::path::Path::new("."), Rules::default())?;
    /// library.follow(Rules { limit: 50_000_000_000, ..Rules::default() });
    /// let named = library.beyond_limit()?;
    /// println!("{} recordings go", named.len());
    /// library.trim(&named)?;
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn trim(&self, named: &[PathBuf]) -> io::Result<()> {
        self.free_discarded()?;
        self.beyond_limit()?.iter().filter(|recording| named.contains(recording)).try_for_each(|gone| delete(gone))
    }

    /// Whether the disk is there. Without it, an empty folder can stay behind on another one.
    ///
    /// A disk that comes back can have another number, but it still has the recordings.
    pub(crate) fn is_there(&self) -> bool {
        let Ok(device) = disk::device_of(&self.folder) else { return false };
        let is_there = device == self.device.load(Ordering::Relaxed)
            || self.recordings().is_ok_and(|recordings| !recordings.is_empty());
        if is_there {
            self.device.store(device, Ordering::Relaxed);
        }
        is_there
    }

    /// Bytes that recordings may still take: up to their limit, or down to the floor of the disk.
    pub(crate) fn room(&self) -> io::Result<u64> {
        let rules = self.rules();
        let below_limit = rules.limit.saturating_sub(self.size()?);
        let above_floor = disk::free_space(&self.folder)?.saturating_sub(rules.floor);
        Ok(below_limit.min(above_floor))
    }

    /// Books `wanted` bytes for a new part of `recording`, or fewer. There is no part if fewer than `least` fit.
    pub(crate) fn book(&self, recording: &Path, name: &str, wanted: u64, least: u64) -> io::Result<Option<Part>> {
        let mut unpaid = self.unpaid();
        // Disks hand out whole blocks.
        let block = disk::block_size(&self.folder)?;
        let wanted = wanted.next_multiple_of(block);
        let rules = self.rules();
        let beside = rules.spare(block);
        let wanted_in_all = wanted + beside;
        let mut room = self.room()?;
        if room < wanted_in_all && self.free_discarded()? {
            room = self.room()?;
        }
        // Somebody has lowered the limit. What goes for that is not decided here.
        let is_beyond_limit = self.size()? > rules.limit;
        if room < wanted_in_all && *unpaid == 0 && !is_beyond_limit && rules.when_full == WhenFull::DeleteOldest {
            *unpaid = self.make_room(wanted_in_all)? / 2;
            room = self.room()?;
        }
        let fitting = wanted.min(room.saturating_sub(beside) / block * block);
        if fitting < least {
            return Ok(None);
        }
        if !recording.exists() {
            fs::create_dir(recording)?;
        }
        File::create(recording.join(MARK))?;
        let Some((file, booked)) = disk::create_booked(&recording.join(name), fitting, least, rules.step)? else {
            return Ok(None);
        };
        let (room, is_booked) = match booked {
            Booked::Bytes(booked) => (booked, true),
            Booked::Impossible => (fitting, false),
        };
        *unpaid = unpaid.saturating_sub(room);
        Ok(Some(Part { file, name: name.to_owned(), written: 0, room, is_booked }))
    }

    /// Books at least `needed` bytes behind the first `before` ones of a file beside the video. Says how many it got.
    pub(crate) fn book_beside(&self, file: &File, before: u64, needed: u64) -> io::Result<Option<u64>> {
        let mut unpaid = self.unpaid();
        let block = disk::block_size(&self.folder)?;
        let wanted = needed.max(self.rules().notes).next_multiple_of(block);
        if self.room()? < wanted {
            return Ok(None);
        }
        let booked = match disk::book(file, before, wanted, wanted)? {
            Booked::Bytes(booked) => booked,
            Booked::Impossible => wanted,
        };
        *unpaid = unpaid.saturating_sub(booked);
        Ok(Some(booked).filter(|booked| *booked >= needed))
    }

    /// Notes that a recording has ended.
    pub(crate) fn end(&self, recording: &Path) {
        self.in_use().running.remove(recording);
    }

    /// Deletes until `wanted` bytes are free or nothing is left to delete. Says how many bytes that were.
    fn make_room(&self, wanted: u64) -> io::Result<u64> {
        let mut freed = 0;
        while freed < wanted {
            let size = match self.delete_oldest()? {
                0 => self.cut_beginning()?,
                size => size,
            };
            if size == 0 {
                break;
            }
            freed += size;
        }
        Ok(freed)
    }

    /// Deletes what somebody marked as deleted. Says whether there was anything.
    fn free_discarded(&self) -> io::Result<bool> {
        let mut was_there = false;
        for recording in self.recordings()? {
            if recording.join(DISCARDED).exists() && !self.in_use().has(&recording) {
                delete(&recording)?;
                was_there = true;
            }
        }
        Ok(was_there)
    }

    /// Deletes the oldest recording that is neither in use nor kept, and says how large it was.
    fn delete_oldest(&self) -> io::Result<u64> {
        for recording in self.recordings()? {
            let size = size_of(&recording)?;
            if size == 0 || self.in_use().has(&recording) || recording.join(KEPT).exists() {
                continue;
            }
            delete(&recording)?;
            return Ok(size);
        }
        Ok(0)
    }

    /// Deletes the first part of the largest running recording that is neither kept nor playing. Says how large it was.
    ///
    /// The newest two parts stay. One of them is being written.
    fn cut_beginning(&self) -> io::Result<u64> {
        let only_runs = |recording: &PathBuf| {
            let in_use = self.in_use();
            in_use.running.contains(recording) && !in_use.plays(recording)
        };
        let mut largest = None;
        for recording in self.recordings()?.into_iter().filter(only_runs) {
            if let [first, _, _, ..] = &parts_of(&recording)?[..]
                && !recording.join(KEPT).exists()
            {
                largest = largest.max(Some((size_of(&recording)?, first.clone())));
            }
        }
        let Some((_, first)) = largest else { return Ok(0) };
        let size = disk::taken_by(&first)?;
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

    fn unpaid(&self) -> MutexGuard<'_, u64> {
        self.unpaid.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn in_use(&self) -> MutexGuard<'_, InUse> {
        self.in_use.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl InUse {
    fn has(&self, recording: &Path) -> bool {
        self.running.contains(recording) || self.plays(recording)
    }

    fn plays(&self, recording: &Path) -> bool {
        self.playing.iter().any(|playing| playing == recording)
    }
}

/// Deletes what the recorder has written into the folder of a recording.
fn delete(recording: &Path) -> io::Result<()> {
    for part in parts_of(recording)? {
        if_there(fs::remove_file(part))?;
    }
    if_there(fs::remove_dir_all(recording.join(NOTES)))?;
    for file in [INDEX, KEPT, DISCARDED, MARK] {
        if_there(fs::remove_file(recording.join(file)))?;
    }
    // Something else may lie in this folder. Then it stays.
    let _ = fs::remove_dir(recording);
    Ok(())
}

/// Gives back the room that a file has booked and not used.
fn give_back_unused(file: &Path) -> io::Result<()> {
    let Some(written) = if_there(file.metadata())? else { return Ok(()) };
    if disk::taken_by(file)? > written.len().next_multiple_of(written.blksize()) {
        disk::give_back(&File::options().write(true).open(file)?, written.len())?;
    }
    Ok(())
}

/// Bytes that a recording takes, with what lies beside its video.
fn size_of(recording: &Path) -> io::Result<u64> {
    files_of(recording)?.iter().map(|file| disk::taken_by(file)).sum()
}

/// The parts of a recording, its index and its notes.
fn files_of(recording: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = parts_of(recording)?;
    let index = recording.join(INDEX);
    if index.exists() {
        files.push(index);
    }
    for note in if_there(fs::read_dir(recording.join(NOTES)))?.into_iter().flatten() {
        files.push(note?.path());
    }
    Ok(files)
}

/// The parts of a recording, the first one first.
fn parts_of(recording: &Path) -> io::Result<Vec<PathBuf>> {
    let mut parts = Vec::new();
    for entry in if_there(fs::read_dir(recording))?.into_iter().flatten() {
        let path = entry?.path();
        if path.extension().is_some_and(|extension| extension == "ts") {
            parts.push(path);
        }
    }
    parts.sort();
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::thread;

    use super::*;
    use crate::Outcome;

    /// The window starts and plays recordings, and booking can take as long as the disk does.
    #[test]
    fn nobody_waits_while_room_is_booked() {
        let library = Library::open(&std::env::temp_dir(), Rules::default()).expect("a folder");
        let booking = library.unpaid();
        let (done, waits) = mpsc::channel();
        thread::spawn({
            let library = library.clone();
            move || {
                let recording = library.record("channel", 500.0);
                drop(library.play(recording.folder()));
                drop(recording);
                done.send(())
            }
        });
        let waited = waits.recv_timeout(Duration::from_millis(500));
        drop(booking);
        assert_eq!(waited, Ok(()));
    }

    #[test]
    fn a_disk_can_come_back_with_another_number() {
        let folder = std::env::temp_dir().join(format!("recorder-number-{}", std::process::id()));
        let away = folder.with_extension("away");
        fs::create_dir(&folder).expect("a new folder");
        let rules = Rules { limit: 1 << 20, floor: 0, step: 1 << 16, notes: 1 << 12, ..Rules::default() };
        let library = Library::open(&folder, rules).expect("a folder");
        let mut recording = library.record("channel", 500.0);
        let mut write = |second| recording.write(&[0; 1000], second, 2.0).expect("a disk");
        assert_eq!(write(0), Outcome::Saved);

        library.device.store(0, Ordering::Relaxed);
        fs::rename(&folder, &away).expect("unplugged");
        fs::create_dir(&folder).expect("what stays behind");
        assert_eq!(write(2), Outcome::DiskMissing);
        assert_eq!(fs::read_dir(&folder).expect("a folder").count(), 0);

        fs::remove_dir(&folder).expect("nothing in it");
        fs::rename(&away, &folder).expect("plugged in again");
        assert_eq!(write(4), Outcome::Saved);
        assert_eq!(library.pieces::<i64>(recording.folder()).expect("an index").len(), 2);
        fs::remove_dir_all(folder).expect("cleaned up");
    }
}
