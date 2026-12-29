//! Recording a channel for as long as it is live, watched or not.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;
use recorder::{Library, Outcome, Recording};
use serde::{Deserialize, Serialize};

use crate::channel::EndOnDrop;
use crate::chat::Line;
use crate::info::Info;
use crate::moment::Moment;
use crate::saved::{ABOUT, CHAT, about_line, chat_line};
use crate::segment::Shelf;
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
    /// The stream is away. It ends if the stream does not come back soon.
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

/// What a recording has done so far.
#[derive(Clone, Debug)]
pub struct Progress {
    /// What it does now.
    pub state: State,
    /// Bytes per second.
    pub rate: f64,
    /// Bytes so far.
    pub bytes: f64,
    /// Seconds so far.
    pub seconds: f64,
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
        let progress = Progress { state: State::Waiting, rate: RATE, bytes: 0.0, seconds: 0.0 };
        let progress = Arc::new(Mutex::new(progress));
        let (notes, arriving) = mpsc::channel();
        // The stream can end by itself. The writer then saves what is left.
        let has_ended = Arc::new(AtomicBool::new(false));
        thread::spawn({
            let (name, shelf, ended, has_ended) = (name.to_owned(), shelf.clone(), end.0.clone(), has_ended.clone());
            let progress = progress.clone();
            move || {
                follow(&name, &shelf, &ended, &progress);
                has_ended.store(true, Ordering::Relaxed);
            }
        });
        let writer = thread::spawn({
            let recording = library.record(name, RATE);
            let (name, progress, ended) = (name.to_owned(), progress.clone(), end.0.clone());
            move || {
                let writer = Writer { recording, progress: progress.clone(), notes: arriving, chat: Vec::new() };
                if let Err(error) = writer.write(&shelf, [&has_ended, &ended]) {
                    log::error!("the recording of {name} failed: {error:#}");
                }
                progress.lock().unwrap_or_else(PoisonError::into_inner).state = State::Ended;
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
        self.progress.lock().unwrap_or_else(PoisonError::into_inner).clone()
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

/// Puts a stream on `shelf`, and looks for it again when it breaks off.
fn follow(name: &str, shelf: &Shelf, ended: &AtomicBool, progress: &Mutex<Progress>) {
    let mut lost = Instant::now();
    while !ended.load(Ordering::Relaxed) && lost.elapsed() < PATIENCE {
        match Source::open(name) {
            Ok(source) => {
                let from = shelf.newest();
                if let Err(error) = source.follow(Quality::Recorded, shelf, from, ended) {
                    log::warn!("the recording of {name} lost its stream: {error:#}");
                }
                lost = Instant::now();
            }
            Err(error) => log::info!("the recording of {name} waits for its stream: {error:#}"),
        }
        if !ended.load(Ordering::Relaxed) {
            let mut progress = progress.lock().unwrap_or_else(PoisonError::into_inner);
            if progress.state == State::Running {
                progress.state = State::Offline;
            }
            drop(progress);
            thread::sleep(RETRY);
        }
    }
}

/// Writes what is on a shelf to the disk.
struct Writer {
    recording: Recording,
    progress: Arc<Mutex<Progress>>,
    notes: Receiver<Note>,
    /// Messages that are not written yet.
    chat: Vec<u8>,
}

impl Writer {
    /// Writes until one of `ends` says that nothing follows.
    fn write(mut self, shelf: &Shelf, ends: [&AtomicBool; 2]) -> Result<()> {
        let (mut bytes, mut seconds) = (0.0, 0.0);
        let mut next = Moment(0);
        let mut notes_written: Option<Instant> = None;
        loop {
            let is_last = ends.iter().any(|end| end.load(Ordering::Relaxed));
            let segment = shelf.at(next, if is_last { Duration::ZERO } else { Duration::from_millis(500) });
            if let Some(segment) = &segment {
                let outcome = self.recording.write(&segment.bytes, segment.start.0, segment.duration)?;
                next = segment.end();
                bytes += segment.bytes.len() as f64;
                seconds += segment.duration;
                self.report(outcome, bytes, seconds);
            }
            // The folder appears with the first segment.
            if seconds > 0.0 && (is_last || notes_written.is_none_or(|time| time.elapsed() >= CHAT_INTERVAL)) {
                self.write_notes()?;
                notes_written = Some(Instant::now());
            }
            if is_last && segment.is_none() {
                return Ok(());
            }
        }
    }

    fn report(&self, outcome: Outcome, bytes: f64, seconds: f64) {
        let state = match outcome {
            Outcome::Saved => State::Running,
            Outcome::NoRoom => State::NoRoom,
            Outcome::Refused => State::Refused,
            Outcome::DiskMissing => State::DiskMissing,
        };
        let progress = Progress { state, rate: bytes / seconds.max(1.0), bytes, seconds };
        *self.progress.lock().unwrap_or_else(PoisonError::into_inner) = progress;
    }

    fn write_notes(&mut self) -> Result<()> {
        loop {
            match self.notes.try_recv() {
                Ok(Note::About(info)) => {
                    self.recording.write_note(ABOUT, about_line(&info).as_bytes())?;
                }
                Ok(Note::Chat(line)) => self.chat.extend(chat_line(&line).as_bytes()),
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
            }
        }
        if !self.chat.is_empty() {
            self.recording.write_note(CHAT, &self.chat)?;
            self.chat.clear();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stream_that_is_away_is_not_called_recording() {
        let progress = Progress { state: State::Running, rate: RATE, bytes: 1.0, seconds: 1.0 };
        let progress = Arc::new(Mutex::new(progress));
        let ended = Arc::new(AtomicBool::new(false));
        thread::spawn({
            let (progress, ended) = (progress.clone(), ended.clone());
            move || follow("missing:missing", &Shelf::new(KEPT, None, String::new()), &ended, &progress)
        });
        let start = Instant::now();
        let state = || progress.lock().expect("no panic").state;
        while state() == State::Running && start.elapsed() < Duration::from_secs(2) {
            thread::sleep(Duration::from_millis(10));
        }
        ended.store(true, Ordering::Relaxed);
        assert_eq!(state(), State::Offline);
    }
}
