//! One app at a time. Another start, or a command from a shell, asks the one that runs, which may have no window.

use std::fs::{self, File, TryLockError};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{io, thread};

use futures::channel::mpsc::UnboundedSender;
use futures::channel::oneshot;
use futures::executor::block_on;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// How long the app may take for an answer.
const PATIENCE: Duration = Duration::from_secs(30);

/// What the app that runs can be asked for.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Request {
    /// Go to these channels. The window comes to the front, also without any.
    Open(Vec<String>),
    /// Record a channel.
    Record(String),
    /// End the recording of a channel, or all recordings.
    Stop(Option<String>),
    /// List the recordings.
    Recordings,
    /// Say what goes on.
    Status,
    /// Do what this command does after a `:`.
    Run(String),
}

/// What comes back: something to print, or what went wrong.
pub type Answer = Result<Value, String>;

/// A request, and who waits for the answer.
pub struct Call {
    /// What is wanted.
    pub request: Request,
    asker: Option<oneshot::Sender<Answer>>,
}

impl Call {
    /// A wish to go to these channels, from inside the app.
    pub fn open(channels: Vec<String>) -> Self {
        Self { request: Request::Open(channels), asker: None }
    }

    /// Hands the answer to whoever waits for it.
    pub fn answer(self, answer: Answer) {
        if let Some(asker) = self.asker {
            let _ = asker.send(answer);
        }
    }
}

/// Where the app listens. The file goes away when this is dropped.
pub struct Socket {
    file: PathBuf,
    /// Only one app can hold this, even if several start at once. The system lets go of it after a crash.
    _lock: File,
}

impl Drop for Socket {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.file);
    }
}

impl Socket {
    /// Listens at `file`, unless another app does or is about to.
    ///
    /// # Errors
    ///
    /// Fails if the socket cannot be made.
    pub fn open(file: &Path, calls: UnboundedSender<Call>) -> io::Result<Option<Self>> {
        if let Some(folder) = file.parent() {
            fs::create_dir_all(folder)?;
        }
        let lock = File::create(file.with_extension("lock"))?;
        // Some network drives know no locks.
        if let Err(TryLockError::WouldBlock) = lock.try_lock() {
            return Ok(None);
        }
        // An app that crashed has left it.
        let _ = fs::remove_file(file);
        let listener = UnixListener::bind(file)?;
        // Whoever can write to it controls the app.
        fs::set_permissions(file, fs::Permissions::from_mode(0o600))?;
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let calls = calls.clone();
                thread::spawn(move || {
                    if let Err(error) = serve(&stream, &calls) {
                        log::info!("a request got no answer: {error}");
                    }
                });
            }
        });
        Ok(Some(Self { file: file.to_owned(), _lock: lock }))
    }
}

fn serve(mut stream: &UnixStream, calls: &UnboundedSender<Call>) -> io::Result<()> {
    // macOS refuses this once the other side has hung up. Then there is nothing to wait for either.
    let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line)?;
    let answer = match serde_json::from_str(&line) {
        Ok(request) => {
            let (asker, answer) = oneshot::channel();
            let _ = calls.unbounded_send(Call { request, asker: Some(asker) });
            block_on(answer).unwrap_or_else(|_| Err("The app has quit".to_owned()))
        }
        Err(_) => Err("The app does not know this command".to_owned()),
    };
    writeln!(stream, "{}", serde_json::to_string(&answer)?)
}

/// Asks the app that listens at `file`. Nothing comes back if none does.
///
/// # Errors
///
/// Fails if the app does not answer.
pub fn ask(file: &Path, request: &Request) -> io::Result<Option<Answer>> {
    let Ok(mut app) = UnixStream::connect(file) else { return Ok(None) };
    app.set_read_timeout(Some(PATIENCE))?;
    writeln!(app, "{}", serde_json::to_string(request)?)?;
    let mut line = String::new();
    BufReader::new(app).read_line(&mut line)?;
    Ok(Some(serde_json::from_str(&line)?))
}

#[cfg(test)]
mod tests {
    use futures::StreamExt;
    use futures::channel::mpsc::unbounded;

    use super::*;

    #[test]
    fn only_one_of_several_starts_listens() {
        let folder = std::env::temp_dir().join(format!("starts-{}", std::process::id()));
        let file = folder.join("socket");
        let starts = || {
            let start = || Socket::open(&file, unbounded().0).expect("a folder");
            thread::scope(|scope| {
                let starts: Vec<_> = (0..8).map(|_| scope.spawn(start)).collect();
                starts.into_iter().filter_map(|start| start.join().expect("no panic")).collect::<Vec<_>>()
            })
        };
        for _ in 0..20 {
            let sockets = starts();
            assert_eq!(sockets.len(), 1);
            assert!(UnixStream::connect(&file).is_ok());
        }
        fs::remove_dir_all(folder).expect("cleaned up");
    }

    #[test]
    fn the_running_app_answers_and_leaves_no_socket() {
        let file = std::env::temp_dir().join(format!("instance-{}/socket", std::process::id()));
        assert!(matches!(ask(&file, &Request::Status), Ok(None)));
        // A crash leaves the file behind.
        fs::create_dir_all(file.parent().expect("a folder")).expect("a folder");
        fs::write(&file, "").expect("a file");
        assert!(matches!(ask(&file, &Request::Status), Ok(None)));

        let (sender, mut calls) = unbounded();
        let socket = Socket::open(&file, sender).expect("a folder").expect("a socket");
        assert_eq!(fs::metadata(&file).expect("a socket").permissions().mode() & 0o777, 0o600);
        thread::spawn(move || {
            while let Some(call) = block_on(calls.next()) {
                let answer = match &call.request {
                    Request::Open(channels) => Ok(channels.join(" ").into()),
                    _ => Err("no".to_owned()),
                };
                call.answer(answer);
            }
        });
        let open = Request::Open(vec!["one".to_owned(), "two".to_owned()]);
        assert_eq!(ask(&file, &open).expect("an answer"), Some(Ok("one two".into())));
        assert_eq!(ask(&file, &Request::Status).expect("an answer"), Some(Err("no".to_owned())));

        drop(socket);
        assert!(!file.exists());
        fs::remove_dir_all(file.parent().expect("a folder")).expect("cleaned up");
    }
}
