//! Recording a channel for as long as it is live, watched or not.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;
use recorder::{Library, Outcome, Recording};
use serde::{Deserialize, Serialize};

use crate::channel::EndOnDrop;
use crate::chat::Line;
use crate::info::Info;
use crate::live::is_unreachable;
use crate::log_file::Problem;
use crate::moment::Moment;
use crate::saved::{ABOUT, CHAT, about_line, chat_line};
use crate::segment::{Segment, Shelf, Trouble};
use crate::source::{Quality, Source};

/// Seconds of a stream that wait in memory while the disk is busy.
const KEPT: f64 = 60.0;

/// Bytes per second that a recording expects before it knows better. 1080p60 takes about this much.
pub const RATE: f64 = 1_000_000.0;

/// How long a stream may be away before its recording ends.
const PATIENCE: Duration = Duration::from_secs(90);

/// Time between two tries to find a stream again.
const RETRY: Duration = Duration::from_secs(5);

/// How often chat is written to the disk.
const CHAT_INTERVAL: Duration = Duration::from_secs(5);

/// What a recording does at the moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum State {
    /// It waits for the first segment.
    Waiting,
    /// It runs.
    Running,
    /// The stream or the connection is away. It ends if the stream does not come back soon.
    Offline,
    /// It waits for room.
    NoRoom,
    /// It waits for the disk, which refuses to write.
    Refused,
    /// It waits for the disk, which is gone.
    DiskMissing,
    /// It is over.
    Ended,
}

impl State {
    /// What the viewer reads.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Waiting => "Starting",
            Self::Running => "Recording",
            Self::Offline => "Offline",
            Self::NoRoom => "Disk full",
            Self::Refused => "Disk error",
            Self::DiskMissing => "Disk missing",
            Self::Ended => "Ended",
        }
    }
}

impl From<Outcome> for State {
    fn from(outcome: Outcome) -> Self {
        match outcome {
            Outcome::Saved => Self::Running,
            Outcome::NoRoom => Self::NoRoom,
            Outcome::Refused => Self::Refused,
            Outcome::DiskMissing => Self::DiskMissing,
        }
    }
}

/// What a recording has done so far.
#[derive(Clone, Debug)]
pub struct Progress {
    /// What it does now.
    pub state: State,
    /// Bytes per second.
    pub rate: f64,
    /// Bytes that are saved so far.
    pub bytes: f64,
    /// Seconds that are saved so far.
    pub seconds: f64,
}

impl Progress {
    /// Before the first segment.
    fn new() -> Self {
        Self { state: State::Waiting, rate: RATE, bytes: 0.0, seconds: 0.0 }
    }
}

/// Something that belongs beside the video.
enum Note {
    About(Info),
    Chat(Box<Line>),
}

/// A recording that runs. It ends when this is dropped.
pub struct Recorder {
    progress: Arc<Mutex<Progress>>,
    notes: Sender<Note>,
    end: EndOnDrop,
    writer: thread::JoinHandle<()>,
}

impl Recorder {
    /// Records the channel `name` in full quality until its stream ends.
    pub fn start(name: &str, library: &Arc<Library>) -> Self {
        let end = EndOnDrop::default();
        let shelf = Arc::new(Shelf::new(KEPT, None, format!("{name}, recorded,")));
        let progress = Arc::new(Mutex::new(Progress::new()));
        let (notes, arriving) = mpsc::channel();
        // The stream can end by itself. The writer then saves what is left.
        let has_ended = Arc::new(AtomicBool::new(false));
        thread::spawn({
            let (name, shelf, ended, has_ended) = (name.to_owned(), shelf.clone(), end.0.clone(), has_ended.clone());
            move || {
                follow(&name, &shelf, &ended);
                has_ended.store(true, Ordering::Relaxed);
            }
        });
        let writer = thread::spawn({
            let recording = library.record(name, RATE);
            let (progress, ended) = (progress.clone(), end.0.clone());
            move || {
                Writer::new(recording, progress.clone(), arriving).write(&shelf, [&has_ended, &ended]);
                lock(&progress).state = State::Ended;
            }
        });
        Self { progress, notes, end, writer }
    }

    /// Lets it end soon.
    pub fn end(&self) {
        self.end.0.store(true, Ordering::Relaxed);
    }

    /// Whether everything is written, after its end.
    pub fn is_written(&self) -> bool {
        self.writer.is_finished()
    }

    /// Waits until everything is written, once it ends.
    pub fn wait(self) {
        let _ = self.writer.join();
    }

    /// What it has done so far.
    pub fn progress(&self) -> Progress {
        lock(&self.progress).clone()
    }

    /// Saves what the channel says about its stream.
    pub fn note_about(&self, info: Info) {
        let _ = self.notes.send(Note::About(info));
    }

    /// Saves a message.
    pub fn note_chat(&self, line: Line) {
        let _ = self.notes.send(Note::Chat(Box::new(line)));
    }
}

fn lock(progress: &Mutex<Progress>) -> MutexGuard<'_, Progress> {
    progress.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Since when Twitch says that there is no stream. Without a connection, nobody knows.
#[derive(Default)]
struct Absence(Option<Instant>);

impl Absence {
    /// Notes what came of looking for the stream at `now`.
    fn note<T>(&mut self, found: &Result<T>, now: Instant) {
        match found {
            Err(error) if !is_unreachable(error) => drop(self.0.get_or_insert(now)),
            _ => self.0 = None,
        }
    }

    fn is_over(&self, now: Instant) -> bool {
        self.0.is_some_and(|since| now - since >= PATIENCE)
    }
}

/// Puts a stream on `shelf`, and looks for it again when it breaks off.
fn follow(name: &str, shelf: &Shelf, ended: &AtomicBool) {
    let (mut before, mut absence, mut problem) = (None::<Source>, Absence::default(), Problem::default());
    while !ended.load(Ordering::Relaxed) && !absence.is_over(Instant::now()) {
        let source = before.as_ref().map_or_else(|| Source::open(name), |before| before.again(name));
        absence.note(&source, Instant::now());
        if let Some(problem) = problem.if_new(&source) {
            log::info!("the recording of {name} waits for its stream: {problem}");
        }
        if let Ok(source) = source {
            shelf.note_trouble(None);
            if let Err(error) = source.follow(Quality::Recorded, shelf, shelf.newest(), ended) {
                log::warn!("the recording of {name} lost its stream: {error:#}");
            }
            before = Some(source);
        }
        if !ended.load(Ordering::Relaxed) {
            shelf.note_trouble(Some(Trouble::Lost(Instant::now())));
            thread::sleep(RETRY);
        }
    }
}

/// Writes what is on a shelf to the disk.
struct Writer {
    recording: Recording,
    progress: Arc<Mutex<Progress>>,
    notes: Receiver<Note>,
    /// What the channel said about its stream, as far as it is not written yet.
    about: Vec<u8>,
    /// Messages that are not written yet.
    chat: Vec<u8>,
}

impl Writer {
    fn new(recording: Recording, progress: Arc<Mutex<Progress>>, notes: Receiver<Note>) -> Self {
        Self { recording, progress, notes, about: Vec::new(), chat: Vec::new() }
    }

    /// Writes until one of `ends` says that nothing follows.
    fn write(mut self, shelf: &Shelf, ends: [&AtomicBool; 2]) {
        let mut next = Moment(0);
        let mut notes_written: Option<Instant> = None;
        loop {
            let is_last = ends.iter().any(|end| end.load(Ordering::Relaxed));
            let segment = shelf.at(next, if is_last { Duration::ZERO } else { Duration::from_millis(500) });
            if let Some(segment) = &segment {
                self.save(segment);
                next = segment.end();
            } else if matches!(shelf.trouble(), Some(Trouble::Lost(_))) {
                let mut progress = lock(&self.progress);
                if progress.state == State::Running {
                    progress.state = State::Offline;
                }
            }
            let is_time = notes_written.is_none_or(|time| time.elapsed() >= CHAT_INTERVAL);
            if is_last || is_time || !self.about.is_empty() {
                self.write_notes();
                notes_written = Some(Instant::now());
            }
            if is_last && segment.is_none() {
                return;
            }
        }
    }

    fn save(&mut self, segment: &Segment) {
        let outcome = self.recording.write(&segment.bytes, segment.start.0, segment.duration);
        let mut progress = lock(&self.progress);
        let before = progress.state;
        progress.state = match outcome {
            Ok(outcome) => outcome.into(),
            Err(error) => {
                if before != State::Refused {
                    log::warn!("the disk refuses to write: {error}");
                }
                State::Refused
            }
        };
        if progress.state == State::Running {
            progress.bytes += segment.bytes.len() as f64;
            progress.seconds += segment.duration;
            progress.rate = progress.bytes / progress.seconds.max(1.0);
        } else {
            // Nobody misses the chat where the video is missing.
            self.chat.clear();
        }
    }

    fn write_notes(&mut self) {
        for note in self.notes.try_iter() {
            match note {
                Note::About(info) => self.about.extend(about_line(&info).as_bytes()),
                Note::Chat(line) => self.chat.extend(chat_line(&line).as_bytes()),
            }
        }
        for (name, text) in [(ABOUT, &mut self.about), (CHAT, &mut self.chat)] {
            if text.is_empty() {
                continue;
            }
            match self.recording.write_note(name, text) {
                Ok(true) => text.clear(),
                // There is no room now, or nothing of the video yet.
                Ok(false) => {}
                Err(error) => {
                    log::warn!("{name} of a recording has a gap: {error}");
                    text.clear();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use recorder::{Rules, WhenFull};

    use super::*;
    use crate::saved::read_about;

    const ROOMY: Rules =
        Rules { limit: 1 << 30, floor: 0, when_full: WhenFull::Stop, part: 20.0, least: 2.0, step: 4096, notes: 4096 };

    /// A recording that gets its segments from a test.
    struct Trial {
        library: Arc<Library>,
        /// The folder of the recording.
        folder: PathBuf,
        shelf: Shelf,
        notes: Sender<Note>,
        progress: Arc<Mutex<Progress>>,
    }

    impl Trial {
        fn run(name: &str, rules: Rules, test: impl FnOnce(&Self)) {
            let folder = std::env::temp_dir().join(format!("record-{name}-{}", std::process::id()));
            fs::create_dir(&folder).expect("a new folder");
            let library = Library::open(&folder, rules).expect("a folder");
            let (notes, arriving) = mpsc::channel();
            let progress = Arc::new(Mutex::new(Progress::new()));
            let recording = library.record("channel", 1000.0);
            let shelf = Shelf::new(KEPT, None, String::new());
            let trial =
                Self { library, folder: recording.folder().to_owned(), shelf, notes, progress: progress.clone() };
            let ended = Arc::new(AtomicBool::new(false));
            thread::scope(|scope| {
                // Also when the test fails.
                let _end = EndOnDrop(ended.clone());
                scope.spawn(|| Writer::new(recording, progress, arriving).write(&trial.shelf, [&ended; 2]));
                test(&trial);
            });
            fs::remove_dir_all(folder).expect("cleaned up");
        }

        fn segment_at(&self, second: i64) {
            let empty = Segment::empty(Moment(second * 1_000_000), 2.0);
            self.shelf.put(Segment { bytes: vec![1; 2000], ..empty });
        }

        /// Waits until the recording is in this state.
        fn reaches(&self, state: State) -> Progress {
            let start = Instant::now();
            while lock(&self.progress).state != state && start.elapsed() < Duration::from_secs(3) {
                thread::sleep(Duration::from_millis(5));
            }
            let progress = lock(&self.progress).clone();
            assert_eq!(progress.state, state);
            progress
        }
    }

    #[test]
    fn an_error_of_the_disk_does_not_end_a_recording() {
        Trial::run("error", ROOMY, |trial| {
            // Its index cannot be made, because something else has the name.
            let in_the_way = trial.folder.join("index.tsv");
            fs::create_dir_all(&in_the_way).expect("a folder");
            trial.segment_at(0);
            trial.reaches(State::Refused);
            fs::remove_dir(&in_the_way).expect("no longer there");
            trial.segment_at(2);
            trial.reaches(State::Running);
        });
    }

    #[test]
    fn only_what_is_saved_counts() {
        Trial::run("counted", Rules { limit: 0, ..ROOMY }, |trial| {
            trial.segment_at(0);
            let progress = trial.reaches(State::NoRoom);
            assert_eq!((progress.bytes, progress.seconds, progress.rate), (0.0, 0.0, RATE));
            trial.library.follow(ROOMY);
            trial.segment_at(2);
            let progress = trial.reaches(State::Running);
            assert_eq!((progress.bytes, progress.seconds, progress.rate), (2000.0, 2.0, 1000.0));
        });
    }

    #[test]
    fn a_title_waits_until_there_is_room() {
        Trial::run("title", Rules { limit: 0, ..ROOMY }, |trial| {
            let info = Info { title: "A long night".into(), ..Info::default() };
            trial.notes.send(Note::About(info)).expect("a recording");
            trial.segment_at(0);
            trial.reaches(State::NoRoom);
            // By now, it was tried once.
            thread::sleep(Duration::from_millis(700));
            trial.library.follow(ROOMY);
            trial.segment_at(2);
            trial.reaches(State::Running);
            thread::sleep(Duration::from_millis(700));
            assert_eq!(read_about(&trial.folder).title, "A long night");
        });
    }

    #[test]
    fn nothing_is_recorded_without_a_connection() {
        Trial::run("lost", ROOMY, |trial| {
            trial.segment_at(0);
            trial.reaches(State::Running);
            trial.shelf.note_trouble(Some(Trouble::Lost(Instant::now())));
            trial.reaches(State::Offline);
            trial.shelf.note_trouble(None);
            trial.segment_at(2);
            trial.reaches(State::Running);
        });
    }

    #[test]
    fn time_without_a_connection_does_not_end_a_recording() {
        let (start, mut absence) = (Instant::now(), Absence::default());
        let mut is_over_after = |answers: &[(u64, &Result<()>)]| {
            absence.0 = None;
            let answers = answers.iter().map(|(second, answer)| (start + Duration::from_secs(*second), answer));
            answers.fold(false, |is_over, (now, answer)| {
                absence.note(answer, now);
                is_over || absence.is_over(now)
            })
        };
        let offline = Err(anyhow::anyhow!("Twitch answered 404"));
        let unreachable = Err(std::io::Error::from(std::io::ErrorKind::TimedOut).into());
        assert!(is_over_after(&[(0, &offline), (90, &offline)]));
        assert!(!is_over_after(&[(0, &offline), (30, &Ok(())), (90, &offline)]), "it came back");
        assert!(!is_over_after(&[(0, &unreachable), (900, &unreachable), (905, &offline)]));
    }

    #[test]
    fn a_stream_that_breaks_off_is_away() {
        let (shelf, end) = (Arc::new(Shelf::new(KEPT, None, String::new())), EndOnDrop::default());
        thread::spawn({
            let (shelf, ended) = (shelf.clone(), end.0.clone());
            move || follow("missing:missing", &shelf, &ended)
        });
        let start = Instant::now();
        while shelf.trouble().is_none() && start.elapsed() < Duration::from_secs(2) {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(matches!(shelf.trouble(), Some(Trouble::Lost(_))));
    }
}
