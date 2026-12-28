//! Which channels are recorded, and what the viewer has to know about that.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context as _, Result, bail};
use gpui::{Context, SharedString};
use recorder::{Library, Outcome, Room, Saved};

use super::{App, Page, rules};
use crate::alerts::Alert;
use crate::autostart::start_with_computer;
use crate::awake::Awake;
use crate::chat::Line;
use crate::info::{Info, duration};
use crate::moment::Moment;
use crate::mp4;
use crate::record::{RATE, Recorder, State};
use crate::saved::{ABOUT, CHAT, about_line, chat_line};
use crate::segment::Arrived;
use crate::settings::{ALWAYS, AUTOSTART, CLIP_MP4, RECORD_CHAT, RECORDINGS, STAY_AWAKE, WARN, WHEN_FULL};
use crate::setup::expanded;

/// Time between two looks at what the recordings do.
const LOOK_INTERVAL: Duration = Duration::from_secs(1);

/// Time between two looks at how much room is left.
const ROOM_INTERVAL: Duration = Duration::from_secs(10);

/// Milliseconds of a stream that Twitch still has when a recording starts.
const HEAD_START: i64 = 30_000;

/// What follows the name of a channel in the name of a clip.
pub const CLIP: &str = " clip";

/// Everything that is recorded.
pub struct Desk {
    library: Option<Arc<Library>>,
    running: BTreeMap<String, Running>,
    /// Channels that the viewer stopped by hand. They are not recorded again before their next stream.
    stopped: Vec<String>,
    /// How much room there was at the last look.
    pub room: Option<Room>,
    looked: Instant,
    looked_at_room: Instant,
    /// Whether the viewer was told that the room ends soon.
    has_warned: bool,
    awake: Option<Awake>,
}

struct Running {
    recorder: Recorder,
    /// What it did at the last look.
    state: State,
    /// What the channel said last about its stream.
    about: Option<(SharedString, SharedString)>,
}

impl Desk {
    /// A desk without recordings.
    pub fn new() -> Self {
        let now = Instant::now();
        Self {
            library: None,
            running: BTreeMap::new(),
            stopped: Vec::new(),
            room: None,
            looked: now,
            looked_at_room: now,
            has_warned: false,
            awake: None,
        }
    }

    /// Whether a channel is recorded.
    pub fn records(&self, name: &str) -> bool {
        self.running.contains_key(name)
    }

    /// How many channels are recorded.
    pub fn count(&self) -> usize {
        self.running.len()
    }

    /// Bytes per second that all recordings take together, or that one would take.
    pub fn rate(&self) -> f64 {
        let rates = self.running.values().map(|running| running.recorder.progress().rate);
        if self.running.is_empty() { RATE } else { rates.sum() }
    }

    /// Ends all recordings, and waits until they are written.
    pub fn finish(&mut self) {
        let recorders: Vec<Recorder> =
            std::mem::take(&mut self.running).into_values().map(|one| one.recorder).collect();
        recorders.iter().for_each(Recorder::end);
        recorders.into_iter().for_each(Recorder::wait);
    }

    /// Hands a message to the recording of its channel.
    pub fn note_chat(&self, channel: &str, line: &Line) {
        if let Some(running) = self.running.get(channel) {
            running.recorder.note_chat(line.clone());
        }
    }

    /// Hands what a channel says about its stream to its recording, if that has changed.
    pub fn note_about(&mut self, channel: &str, info: &Info) {
        if info.since.is_none() {
            self.stopped.retain(|name| name != channel);
        } else if let Some(running) = self.running.get_mut(channel) {
            let about = Some((info.title.clone(), info.category.clone()));
            if running.about != about {
                running.about = about;
                running.recorder.note_about(info.clone());
            }
        }
    }
}

impl App {
    /// The library in the folder that the settings name. The folder is made if it lies in the home folder.
    pub(super) fn library(&mut self) -> Result<Arc<Library>> {
        if let Some(library) = &self.desk.library {
            return Ok(library.clone());
        }
        let folder = expanded(&self.setup.settings.text(&RECORDINGS));
        // Elsewhere, a folder that is missing can mean a disk that is not there.
        if !folder.exists() && std::env::home_dir().is_some_and(|home| folder.starts_with(home)) {
            std::fs::create_dir_all(&folder).with_context(|| folder.display().to_string())?;
        }
        let library = Library::open(&folder, rules(&self.setup.settings));
        let library = library.with_context(|| format!("no folder {}", folder.display()))?;
        if let Err(error) = mp4::delete_unfinished(&library) {
            log::warn!("an unfinished MP4 stays: {error}");
        }
        self.desk.library = Some(library.clone());
        Ok(library)
    }

    /// Lets the options for recordings count that the files hold now.
    pub(super) fn follow_recording_settings(&mut self, cx: &mut Context<Self>) {
        if let Err(error) = start_with_computer(self.setup.settings.is_on(&AUTOSTART)) {
            self.say(format!("Starting with the computer: {error}"), cx);
        }
        if let Some(library) = &self.desk.library {
            library.follow(rules(&self.setup.settings));
        }
        // Recordings that run stay where they are.
        if self.desk.running.is_empty() {
            self.desk.library = None;
        }
        self.desk.has_warned = false;
        self.desk.looked_at_room -= ROOM_INTERVAL;
        self.look_at_channels();
    }

    /// Starts or stops the recording of a channel. Returns whether it records now.
    pub fn record(&mut self, name: &str, cx: &gpui::App) -> Result<bool> {
        if self.desk.running.remove(name).is_some() {
            self.desk.stopped.push(name.to_owned());
            self.leave_unused(name);
            return Ok(false);
        }
        self.start_to_record(name, cx)?;
        Ok(true)
    }

    fn start_to_record(&mut self, name: &str, cx: &gpui::App) -> Result<()> {
        if !super::command_line::is_channel(name) {
            bail!("Only live channels can be recorded");
        }
        let info = self.info_of(name).cloned();
        if info.as_ref().is_some_and(|info| info.since.is_none()) {
            bail!("{name} is not live");
        }
        let library = self.library()?;
        let recorder = Recorder::start(name, &library);
        match self.tabs.iter().find(|tab| tab.name == name) {
            Some(tab) if self.setup.settings.is_on(&RECORD_CHAT) => {
                let now = chrono::Utc::now().timestamp_millis();
                let lines = tab.room.read(cx).between(now - HEAD_START, now);
                lines.for_each(|line| recorder.note_chat(line.clone()));
            }
            Some(_) => {}
            None => self.chat.join(name),
        }
        self.desk.running.insert(name.to_owned(), Running { recorder, state: State::Waiting, about: None });
        if let Some(info) = info {
            self.desk.note_about(name, &info);
        }
        Ok(())
    }

    /// Leaves the chat of a channel that is neither open nor recorded.
    pub(super) fn leave_unused(&mut self, name: &str) {
        if !self.desk.records(name) && !self.tabs.iter().any(|tab| tab.name == name) {
            self.chat.leave(name);
        }
    }

    /// Notes a message in the recording of its channel.
    pub(super) fn record_chat(&self, channel: &str, line: &Line) {
        if self.setup.settings.is_on(&RECORD_CHAT) {
            self.desk.note_chat(channel, line);
        }
    }

    /// Starts to record a channel that the viewer wants whenever it is live.
    pub(super) fn record_if_wanted(&mut self, name: &str, info: &Info, cx: &mut Context<Self>) {
        self.desk.note_about(name, info);
        let is_wanted = self.setup.settings.words(&ALWAYS).iter().any(|wanted| wanted == name);
        if !is_wanted || info.since.is_none() || self.desk.records(name) || self.is_stopped(name) {
            return;
        }
        match self.start_to_record(name, cx) {
            Ok(()) => {
                let title = format!("{} is recorded", info.name);
                self.tell(Alert { title, text: info.title.to_string(), channel: Some(name.to_owned().into()) }, cx);
            }
            Err(error) => {
                self.desk.stopped.push(name.to_owned());
                let title = format!("{name} is not recorded");
                self.tell(Alert { title, text: format!("{error:#}"), channel: None }, cx);
            }
        }
    }

    fn is_stopped(&self, name: &str) -> bool {
        self.desk.stopped.iter().any(|stopped| stopped == name)
    }

    /// Looks at what the recordings do, and tells the viewer what they have to know.
    pub(super) fn look_after_recordings(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        if now - self.desk.looked < LOOK_INTERVAL {
            return;
        }
        self.desk.looked = now;
        let mut happened = Vec::new();
        for (name, running) in &mut self.desk.running {
            let progress = running.recorder.progress();
            let before = std::mem::replace(&mut running.state, progress.state);
            if before != progress.state {
                happened.push((name.clone(), before, progress.state));
            }
        }
        for (name, before, state) in happened {
            let (title, text) = match state {
                State::Waiting | State::Running if before == State::Waiting => continue,
                State::Waiting => continue,
                State::Running => (format!("The recording of {name} goes on"), "There is a gap in it.".to_owned()),
                State::NoRoom => (format!("The recording of {name} stopped"), self.why_no_room()),
                State::Refused => {
                    (format!("The recording of {name} stopped"), "The disk refuses to take more.".to_owned())
                }
                State::DiskMissing => {
                    (format!("The recording of {name} stopped"), "The disk with your recordings is gone.".to_owned())
                }
                State::Ended => {
                    self.desk.running.remove(&name);
                    self.leave_unused(&name);
                    (format!("The stream of {name} is over"), "Its recording is saved.".to_owned())
                }
            };
            self.tell(Alert { title, text, channel: Some(name.into()) }, cx);
        }
        let stays_awake = !self.desk.running.is_empty() && self.setup.settings.is_on(&STAY_AWAKE);
        match (stays_awake, &self.desk.awake) {
            (false, Some(_)) => self.desk.awake = None,
            (true, None) => self.desk.awake = Awake::stay(),
            _ => {}
        }
        let shows_library = matches!(self.page, Some(Page::Recordings(_)));
        if now - self.desk.looked_at_room >= ROOM_INTERVAL && (shows_library || !self.desk.running.is_empty()) {
            self.desk.looked_at_room = now;
            self.look_at_room(cx);
            if shows_library {
                self.look_at_library(cx);
            }
        }
    }

    fn look_at_room(&mut self, cx: &mut Context<Self>) {
        let Ok(library) = self.library() else { return };
        cx.spawn(async move |app, cx| {
            let room = cx.background_executor().spawn(async move { library.room_left() }).await;
            let _ = app.update(cx, |app, cx| {
                app.desk.room = room.inspect_err(|error| log::info!("how much room: {error}")).ok();
                app.warn_about_room(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Seconds that the recordings can go on.
    pub(super) fn seconds_left(&self) -> Option<f64> {
        self.desk.room.map(|room| room.left as f64 / self.desk.rate())
    }

    fn warn_about_room(&mut self, cx: &mut Context<Self>) {
        let deletes = self.setup.settings.text(&WHEN_FULL) != "stop";
        let Some(left) = self.seconds_left().filter(|_| !deletes && !self.desk.running.is_empty()) else { return };
        if left > self.setup.settings.amount(&WARN) * 60.0 {
            self.desk.has_warned = false;
        } else if !std::mem::replace(&mut self.desk.has_warned, true) {
            let text = "Delete a recording, or raise the limit. Otherwise recording stops then.".to_owned();
            let title = format!("Room for {:.0} more minutes of recording", left / 60.0);
            self.tell(Alert { title, text, channel: None }, cx);
        }
    }

    fn why_no_room(&self) -> String {
        let rules = rules(&self.setup.settings);
        let gigabytes = |bytes: u64| bytes / 1_000_000_000;
        match self.desk.room {
            Some(room) if room.used + rules.floor / 4 >= rules.limit => {
                format!("Recordings reached their limit of {} GB.", gigabytes(rules.limit))
            }
            Some(room) => format!(
                "The disk has {} GB left, and {} GB stay free. It goes on by itself when there is room.",
                gigabytes(room.free),
                gigabytes(rules.floor)
            ),
            None => "There is no room left.".to_owned(),
        }
    }

    /// Saves what was shown between two moments as a clip, with its chat.
    pub(super) fn save_clip(&mut self, from: Moment, to: Moment, cx: &mut Context<Self>) {
        let library = match self.library() {
            Ok(library) => library,
            Err(error) => return self.say(format!("{error:#}"), cx),
        };
        let Some(tab) = self.tabs.get(self.watched()) else { return };
        let segments = tab.screen.as_ref().map(|screen| screen.stretch(from, to)).unwrap_or_default();
        if segments.is_empty() {
            return self.say("There is nothing to save", cx);
        }
        let chat: String = tab.room.read(cx).between(from.0 / 1000, to.0 / 1000).map(chat_line).collect();
        let about = tab.info.as_ref().map(about_line).unwrap_or_default();
        let name = format!("{}{CLIP}", tab.channel_name());
        let length: f64 = segments.iter().map(Arrived::duration).sum();
        let wants_mp4 = self.setup.settings.is_on(&CLIP_MP4);
        self.say(format!("Saving a clip of {length:.0} seconds"), cx);
        let write = async move {
            let folder = write_clip(&library, &name, segments, &about, &chat)?;
            if wants_mp4 { mp4::save(&library, &folder, &name, SystemTime::now()) } else { Ok(0.0) }
        };
        cx.spawn(async move |app, cx| {
            let written = cx.background_executor().spawn(write).await;
            let note = match written {
                Ok(missing) if missing > 1.0 => format!("The clip is saved. {}", without(missing)),
                Ok(_) => format!("A clip of {length:.0} seconds is saved"),
                Err(error) => format!("The clip is not complete: {error:#}"),
            };
            let _ = app.update(cx, |app, cx| {
                app.say(note, cx);
                app.look_at_library(cx);
            });
        })
        .detach();
    }

    /// Saves a recording as one MP4 file, beside everything else.
    pub(super) fn save_mp4(&mut self, saved: Saved, cx: &mut Context<Self>) {
        let library = match self.library() {
            Ok(library) => library,
            Err(error) => return self.say(format!("{error:#}"), cx),
        };
        if mp4::saved_in(&saved.folder).is_some() {
            return self.say("There is an MP4 already. o shows it", cx);
        }
        self.say(format!("Saving {} as an MP4", saved.name), cx);
        cx.spawn(async move |app, cx| {
            let save = async move { mp4::save(&library, &saved.folder, &saved.name, saved.started) };
            let note = match cx.background_executor().spawn(save).await {
                Ok(missing) if missing > 1.0 => without(missing),
                Ok(_) => "The MP4 is saved. o shows it".to_owned(),
                Err(error) => format!("{error:#}"),
            };
            let _ = app.update(cx, |app, cx| {
                app.say(note, cx);
                app.look_at_library(cx);
            });
        })
        .detach();
    }
}

/// Says what an MP4 lacks.
fn without(missing: f64) -> String {
    format!("Its MP4 lacks {}, where the pictures had another size", duration(missing))
}

fn write_clip(library: &Arc<Library>, name: &str, segments: Vec<Arrived>, about: &str, chat: &str) -> Result<PathBuf> {
    let mut clip = library.record(name, RATE);
    for segment in segments {
        let outcome = clip.write(&segment.bytes()?, segment.start().0, segment.duration())?;
        if outcome != Outcome::Saved {
            bail!("{outcome:?}");
        }
    }
    clip.write_note(ABOUT, about.as_bytes())?;
    clip.write_note(CHAT, chat.as_bytes())?;
    // Somebody wanted exactly this, so it does not make room for others.
    library.keep(clip.folder())?;
    Ok(clip.folder().to_owned())
}
