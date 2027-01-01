//! Commands for scripts. They ask the app that runs, and some also work without one.

use std::fmt::Write as _;
use std::io::{self, Write as _};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command as Process, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use chrono::{DateTime, FixedOffset, Local};
use clap::Subcommand;
use gpui::FontFallbacks;
use recorder::{Library, Room};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::app::rules;
use crate::info::{self, duration, size};
use crate::instance::{self, Request};
use crate::mp4;
use crate::program::Program;
use crate::record::State;
use crate::saved::read_about;
use crate::settings::RECORDINGS;
use crate::setup::{Setup, config_folder, expanded, state_folder};

/// Time between two looks at something that the app is doing.
const LOOK_INTERVAL: Duration = Duration::from_millis(200);

/// How long the app may take to start.
const START: Duration = Duration::from_secs(15);

/// How long the first segment of a recording may take.
const FIRST_SEGMENT: Duration = Duration::from_secs(45);

/// How long a recording may take to be written once it ends.
const LAST_SEGMENT: Duration = Duration::from_secs(20);

/// What a script can ask for.
#[derive(Subcommand)]
pub enum ShellCommand {
    /// Record a channel, also without a window
    Record {
        /// The channel. With --stop, all of them without one.
        #[arg(required_unless_present = "stop")]
        channel: Option<String>,
        /// End the recording and print its folder
        #[arg(long)]
        stop: bool,
    },
    /// List the recordings
    Recordings {
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Show what plays and what records
    Status {
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Do what a command does after `:` in the app
    Run {
        /// The command, such as `theme.name paper`
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        command: Vec<String>,
    },
}

/// A recording, as scripts see it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Recording {
    /// The channel.
    pub channel: String,
    /// When it began.
    pub started: DateTime<FixedOffset>,
    /// Its length.
    pub seconds: f64,
    /// The room that it takes.
    pub bytes: u64,
    /// The title of the stream at the start.
    pub title: String,
    /// The games or topics, in their order.
    pub categories: Vec<String>,
    /// Where its files are.
    pub folder: PathBuf,
    /// The MP4 file, if it was exported.
    pub mp4: Option<PathBuf>,
    /// Whether it still grows.
    pub running: bool,
    /// Whether it is safe from being deleted to make room.
    pub kept: bool,
}

/// An open tab, as scripts see it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OpenTab {
    /// The channel.
    pub channel: String,
    /// Whether it is a recording that plays.
    pub is_recording: bool,
    /// Whether the channel is live.
    pub live: bool,
    /// The title of the stream.
    pub title: String,
    /// The game or topic.
    pub category: String,
    /// How many people watch.
    pub viewers: u64,
}

/// A recording that runs, as scripts see it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunningRecording {
    /// The channel.
    pub channel: String,
    /// What it does now.
    pub state: State,
    /// Its length so far.
    pub seconds: f64,
    /// Bytes so far.
    pub bytes: u64,
    /// Bytes for each second.
    pub bytes_per_second: u64,
}

/// How much room recordings have, as scripts see it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct RoomLeft {
    /// Bytes that all recordings take.
    pub used: u64,
    /// Bytes that are free on the disk.
    pub free: u64,
    /// Bytes that can still be recorded.
    pub left: u64,
}

impl From<Room> for RoomLeft {
    fn from(Room { used, free, left }: Room) -> Self {
        Self { used, free, left }
    }
}

/// What goes on, as scripts see it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Status {
    /// Whether the app runs.
    pub running: bool,
    /// Whether it has a window.
    pub window: bool,
    /// The channel whose picture shows.
    pub watching: Option<String>,
    /// The open tabs.
    pub tabs: Vec<OpenTab>,
    /// The recordings that run.
    pub recording: Vec<RunningRecording>,
    /// The room for recordings.
    pub room: Option<RoomLeft>,
}

/// The recordings in `library`, the newest first.
///
/// # Errors
///
/// Fails if the folder cannot be read.
pub fn recordings_in(library: &Library) -> io::Result<Vec<Recording>> {
    let all = library.saved()?.into_iter().filter(|saved| !saved.is_discarded).map(|saved| {
        let about = read_about(&saved.folder);
        Recording {
            channel: saved.name,
            started: DateTime::<Local>::from(saved.started).fixed_offset(),
            seconds: saved.seconds,
            bytes: saved.size,
            title: about.title.to_string(),
            categories: about.categories.iter().map(ToString::to_string).collect(),
            mp4: mp4::saved_in(&saved.folder),
            folder: saved.folder,
            running: saved.is_running,
            kept: saved.is_kept,
        }
    });
    Ok(all.collect())
}

impl ShellCommand {
    /// Does it, and prints what came of it.
    ///
    /// # Errors
    ///
    /// Fails if the app says no, if it does not run but has to, or if Twitch does not know the channel.
    pub fn run(self) -> Result<()> {
        match self {
            Self::Record { channel, stop: true } => stop(channel.map(|name| name.to_lowercase())),
            Self::Record { channel, .. } => record(&channel.unwrap_or_default().to_lowercase()),
            Self::Recordings { json } => {
                let recordings = recordings()?;
                if json {
                    print_json(&recordings)
                } else {
                    print(&recordings.iter().map(line_about).collect::<String>())
                }
            }
            Self::Status { json } => {
                let status = ask::<Status>(&Request::Status)?;
                let is_running = status.is_some();
                let status = status.unwrap_or_default();
                if json {
                    print_json(&status)?
                } else {
                    print(&lines_about(&status))?
                }
                if is_running { Ok(()) } else { bail!("The app does not run") }
            }
            Self::Run { command } => match ask::<Option<String>>(&Request::Run(command.join(" ")))? {
                Some(note) => print(&note.map(|note| format!("{note}\n")).unwrap_or_default()),
                None => bail!("The app does not run"),
            },
        }
    }
}

/// Asks the app that runs. Nothing comes back if none does.
fn ask<T: DeserializeOwned>(request: &Request) -> Result<Option<T>> {
    let answer = instance::ask(&state_folder().join("socket"), request);
    match answer.context("The app does not answer. It may be an older version")? {
        Some(Ok(value)) => Ok(Some(serde_json::from_value(value)?)),
        Some(Err(problem)) => bail!(problem),
        None => Ok(None),
    }
}

/// Looks again and again until `look` finds something.
fn wait_for<T>(most: Duration, mut look: impl FnMut() -> Result<Option<T>>) -> Result<Option<T>> {
    let start = Instant::now();
    while start.elapsed() < most {
        if let Some(found) = look()? {
            return Ok(Some(found));
        }
        thread::sleep(LOOK_INTERVAL);
    }
    Ok(None)
}

fn record(channel: &str) -> Result<()> {
    check_is_live(channel)?;
    let request = Request::Record(channel.to_owned());
    let is_new = match ask::<bool>(&request)? {
        Some(is_new) => is_new,
        None => {
            start_app()?;
            wait_for(START, || ask(&request))?.context("The app does not start")?
        }
    };
    let progress = wait_for(FIRST_SEGMENT, || {
        let status = ask::<Status>(&Request::Status)?.context("The app has quit")?;
        let running = status.recording.into_iter().find(|running| running.channel == channel);
        let running = running.with_context(|| format!("The recording of {channel} has ended already"))?;
        Ok(Some(running).filter(|running| running.state != State::Waiting))
    })?;
    let problem = match progress.map(|running| running.state) {
        Some(State::Running) => return print(&format!("Recording {channel}\n")),
        Some(State::NoRoom) => "There is no room",
        Some(State::Refused) => "The disk refuses to write",
        Some(State::DiskMissing) => "The disk is gone",
        Some(State::Waiting | State::Offline | State::Ended) | None => "No video arrives",
    };
    if is_new {
        ask::<Vec<String>>(&Request::Stop(Some(channel.to_owned())))?;
    }
    bail!("{channel} is not recorded. {problem}")
}

fn stop(channel: Option<String>) -> Result<()> {
    let Some(stopped) = ask::<Vec<String>>(&Request::Stop(channel))? else { bail!("The app does not run") };
    // A script wants the whole file.
    let saved = wait_for(LAST_SEGMENT, || {
        let all = recordings()?;
        let is_written = !all.iter().any(|one| one.running && stopped.contains(&one.channel));
        Ok(is_written.then_some(all))
    })?;
    let saved = saved.context("The recording is still being written")?;
    let newest = |name: &String| saved.iter().find(|recording| recording.channel == *name);
    print(&stopped.iter().filter_map(newest).fold(String::new(), |mut text, recording| {
        let _ = writeln!(text, "{}", recording.folder.display());
        text
    }))
}

/// All recordings. While the app runs, only it may open the library.
fn recordings() -> Result<Vec<Recording>> {
    if let Some(recordings) = ask(&Request::Recordings)? {
        return Ok(recordings);
    }
    let settings = Setup::open(&config_folder(), FontFallbacks::from_fonts(Vec::new()))?.settings;
    let folder = expanded(&settings.text(&RECORDINGS));
    if !folder.exists() {
        return Ok(Vec::new());
    }
    let library = Library::open(&folder, rules(&settings)).with_context(|| folder.display().to_string())?;
    recordings_in(&library).with_context(|| folder.display().to_string())
}

/// Asks Twitch, because a recording of a channel that is offline would only wait.
fn check_is_live(channel: &str) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let http = reqwest::Client::builder().timeout(Duration::from_secs(20)).build()?;
    let about = runtime.block_on(info::about(&http, &[channel.to_owned()])).context("Twitch does not answer")?;
    match about.first() {
        None => bail!("There is no channel {channel}"),
        Some((_, info)) if info.since.is_none() => bail!("{channel} is not live"),
        Some(_) => Ok(()),
    }
}

/// Starts the app without a window. It outlives the shell.
fn start_app() -> Result<()> {
    let mut app = Process::new(Program::running().path());
    app.arg("--background").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0);
    app.spawn().context("The app does not start")?;
    Ok(())
}

fn line_about(recording: &Recording) -> String {
    let started = recording.started.format("%Y-%m-%d %H:%M");
    let (length, bytes) = (duration(recording.seconds), size(recording.bytes));
    let running = if recording.running { "  (recording)" } else { "" };
    format!("{started}  {length:>8}  {bytes:>8}  {}  {}{running}\n", recording.channel, recording.title)
}

fn lines_about(status: &Status) -> String {
    let mut text = String::new();
    for tab in status.tabs.iter().filter(|tab| Some(&tab.channel) == status.watching.as_ref()) {
        let _ = writeln!(text, "Watching   {}  {}", tab.channel, tab.title);
    }
    for running in &status.recording {
        let (length, bytes) = (duration(running.seconds), size(running.bytes));
        let _ = writeln!(text, "{:<9}  {}  {length}  {bytes}", running.state.label(), running.channel);
    }
    if let Some(room) = &status.room {
        let _ = writeln!(text, "Room left  {}", size(room.left));
    }
    text
}

fn print_json(value: &impl Serialize) -> Result<()> {
    print(&format!("{}\n", serde_json::to_string_pretty(value)?))
}

/// Prints a text. A reader such as `head` may have seen enough before its end.
fn print(text: &str) -> Result<()> {
    match io::stdout().write_all(text.as_bytes()) {
        Err(error) if error.kind() != io::ErrorKind::BrokenPipe => Err(error.into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::env;

    use serde_json::json;

    use super::*;

    #[test]
    fn a_running_recording_has_plain_names_for_scripts() {
        let running = RunningRecording {
            channel: "nightferry".to_owned(),
            state: State::NoRoom,
            seconds: 2.0,
            bytes: 1_000,
            bytes_per_second: 500,
        };
        let expected = json!({
            "channel": "nightferry", "state": "no-room", "seconds": 2.0, "bytes": 1000, "bytes_per_second": 500,
        });
        assert_eq!(serde_json::to_value(running).expect("JSON"), expected);
    }

    #[test]
    fn recordings_are_listed_without_discarded_ones() {
        let folder = env::temp_dir().join(format!("shell-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("a folder");
        let rules = recorder::Rules { limit: 1 << 20, floor: 0, step: 1 << 16, notes: 1 << 12, ..Default::default() };
        let library = Library::open(&folder, rules).expect("a library");
        for name in ["one", "two"] {
            library.record(name, 500.0).write(&[0; 1000], 0, 2.0).expect("written");
        }
        let gone = library.saved().expect("a list").into_iter().find(|saved| saved.name == "one").expect("one");
        library.discard(&gone.folder).expect("discarded");
        let listed = recordings_in(&library).expect("a list");
        assert_eq!(listed.len(), 1);
        assert_eq!((listed[0].channel.as_str(), listed[0].seconds, listed[0].running), ("two", 2.0, false));
        std::fs::remove_dir_all(&folder).expect("cleaned up");
    }
}
