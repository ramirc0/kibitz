//! One app at a time. Another start hands its channels to the one that runs, which may have no window.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{fs, io, thread};

use futures::channel::mpsc::UnboundedSender;

/// Channels to go to. The window comes to the front, also without any.
pub type Request = Vec<String>;

/// What a start of the app finds.
pub enum Instance {
    /// This is the only app. Requests arrive until this is dropped.
    Only(Socket),
    /// Another one runs and has the request now.
    Other,
}

/// Where the app listens. The file goes away when this is dropped.
pub struct Socket(PathBuf);

impl Drop for Socket {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

impl Instance {
    /// Hands `request` to the app that listens at `file`, or listens there itself.
    ///
    /// # Errors
    ///
    /// Fails if the socket cannot be made.
    pub fn find(file: &Path, request: &Request, requests: UnboundedSender<Request>) -> io::Result<Self> {
        if let Ok(mut other) = UnixStream::connect(file) {
            writeln!(other, "{}", request.join(" "))?;
            return Ok(Self::Other);
        }
        if let Some(folder) = file.parent() {
            fs::create_dir_all(folder)?;
        }
        // Nobody listens there, so an app that crashed has left it.
        let _ = fs::remove_file(file);
        let listener = UnixListener::bind(file)?;
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                if let Some(request) = read(&stream)
                    && requests.unbounded_send(request).is_err()
                {
                    return;
                }
            }
        });
        Ok(Self::Only(Socket(file.to_owned())))
    }
}

fn read(stream: &UnixStream) -> Option<Request> {
    // macOS refuses this once the other side has hung up. Then there is nothing to wait for either.
    let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).ok()?;
    Some(line.split_whitespace().map(str::to_owned).collect())
}

#[cfg(test)]
mod tests {
    use futures::StreamExt;
    use futures::channel::mpsc::unbounded;
    use futures::executor::block_on;

    use super::*;

    #[test]
    fn the_second_start_hands_its_channels_to_the_first() {
        let file = std::env::temp_dir().join(format!("instance-{}/socket", std::process::id()));
        let (sender, mut requests) = unbounded();
        let first = Instance::find(&file, &Vec::new(), sender.clone()).expect("a socket");
        let second = Instance::find(&file, &vec!["one".to_owned(), "two".to_owned()], sender.clone());
        assert!(matches!(second, Ok(Instance::Other)));
        assert_eq!(block_on(requests.next()), Some(vec!["one".to_owned(), "two".to_owned()]));

        drop(first);
        assert!(!file.exists());
        // A crash leaves the file behind.
        fs::write(&file, "").expect("a file");
        assert!(matches!(Instance::find(&file, &Vec::new(), sender), Ok(Instance::Only(_))));
        fs::remove_dir_all(file.parent().expect("a folder")).expect("cleaned up");
    }
}
