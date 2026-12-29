//! The log, on the terminal and in a file that stays small.

use std::backtrace::Backtrace;
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::panic;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use env_logger::{Builder, Env, Target};
use recorder::free_space_lately;

/// Bytes after which a new file begins. The one before it stays, so the log takes twice as much at most.
const FULL: u64 = 5_000_000;

/// What is logged: all that the app notes, and warnings of everything else.
const LOGGED: &str = concat!("warn,", env!("CARGO_BIN_NAME"), "=info");

/// The log of this run.
#[derive(Clone, Default)]
pub struct Log(Arc<Mutex<Option<LogFile>>>);

impl Log {
    /// Starts to log to the terminal. Crashes are logged too.
    pub fn start() -> Self {
        let log = Self::default();
        let target = Target::Pipe(Box::new(log.clone()));
        Builder::from_env(Env::default().default_filter_or(LOGGED)).target(target).init();
        panic::set_hook(Box::new(|crash| log::error!("{crash}\n{}", Backtrace::force_capture())));
        log
    }

    /// Logs to the file at `path` too, as long as the disk has more than `floor` bytes left.
    ///
    /// # Errors
    ///
    /// Fails if the file cannot be written to.
    pub fn save_to(&self, path: PathBuf, floor: u64) -> io::Result<()> {
        *self.file() = Some(LogFile::open(path, floor, FULL)?);
        Ok(())
    }

    fn file(&self) -> MutexGuard<'_, Option<LogFile>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Write for Log {
    fn write(&mut self, text: &[u8]) -> io::Result<usize> {
        // Without a terminal, the file still gets it. Nobody could log what goes wrong here.
        let _ = io::stderr().write_all(text);
        let _ = self.file().as_mut().map_or(Ok(()), |file| file.add(text));
        Ok(text.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Why something failed the last time, to log it only once while it fails in the same way.
#[derive(Default)]
pub struct Problem(String);

impl Problem {
    /// Why this try failed, unless the one before it failed for the same reason.
    pub fn if_new<T>(&mut self, tried: &anyhow::Result<T>) -> Option<String> {
        let now = tried.as_ref().map_or_else(|error| format!("{error:#}"), |_| String::new());
        let is_new = !now.is_empty() && now != self.0;
        self.0.clone_from(&now);
        is_new.then_some(now)
    }
}

struct LogFile {
    path: PathBuf,
    file: File,
    size: u64,
    /// Bytes that stay free on the disk.
    floor: u64,
    /// Bytes after which a new file begins.
    full: u64,
}

impl LogFile {
    fn open(path: PathBuf, floor: u64, full: u64) -> io::Result<Self> {
        fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
        // It names the channels that somebody watches, which is nobody else's business.
        let file = File::options().create(true).append(true).mode(0o600).open(&path)?;
        Ok(Self { size: file.metadata()?.len(), path, file, floor, full })
    }

    fn add(&mut self, text: &[u8]) -> io::Result<()> {
        let size = text.len() as u64;
        if free_space_lately(self.path.parent().unwrap_or(Path::new(".")))? < self.floor.saturating_add(size) {
            return Ok(());
        }
        if self.size + size > self.full {
            fs::rename(&self.path, self.path.with_extension("old.log"))?;
            *self = Self::open(self.path.clone(), self.floor, self.full)?;
        }
        self.file.write_all(text)?;
        self.size += size;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("log-{name}-{}", std::process::id()))
    }

    #[test]
    fn what_the_app_notes_is_logged() {
        let logger = Builder::new().parse_filters(LOGGED).build();
        let is_logged = |target| {
            log::Log::enabled(&logger, &log::Metadata::builder().level(log::Level::Info).target(target).build())
        };
        assert!(is_logged(module_path!()));
        assert!(!is_logged("zbus::proxy"));
    }

    #[test]
    fn the_same_problem_is_logged_once_in_a_row() {
        let mut problem = Problem::default();
        let mut is_logged = |tried: anyhow::Result<()>| problem.if_new(&tried).is_some();
        let offline = || Err(anyhow::anyhow!("offline"));
        assert!(is_logged(offline()) && !is_logged(offline()));
        assert!(is_logged(Err(anyhow::anyhow!("no network"))) && is_logged(offline()));
        assert!(!is_logged(Ok(())) && is_logged(offline()));
    }

    #[test]
    fn a_full_log_starts_over_and_keeps_the_one_before() {
        let folder = folder("full");
        let path = folder.join("app.log");
        let read = |name: &str| fs::read_to_string(folder.join(name)).expect("a file");
        LogFile::open(path.clone(), 0, 10).expect("a file").add(b"one\n").expect("a disk");
        let mut log = LogFile::open(path, 0, 10).expect("a file");
        log.add(b"two\n").expect("a disk");
        assert_eq!(read("app.log"), "one\ntwo\n", "the next start goes on in the same file");
        log.add(b"three\n").expect("a disk");
        assert_eq!((read("app.old.log"), read("app.log")), ("one\ntwo\n".to_owned(), "three\n".to_owned()));
        log.add(b"four and five\n").expect("a disk");
        assert_eq!(read("app.old.log"), "three\n");
        fs::remove_dir_all(folder).expect("cleaned up");
    }

    #[test]
    fn a_disk_at_its_floor_gets_no_log() {
        let folder = folder("floor");
        let mut log = LogFile::open(folder.join("app.log"), u64::MAX, 10).expect("a file");
        log.add(b"one\n").expect("a disk");
        assert_eq!(fs::read(folder.join("app.log")).expect("a file"), b"");
        fs::remove_dir_all(folder).expect("cleaned up");
    }
}
