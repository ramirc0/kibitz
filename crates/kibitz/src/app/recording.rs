//! Which channels are recorded, and what the viewer has to know about that.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context as _, Result, anyhow, bail};
use chrono::{DateTime, Utc};
use futures::channel::oneshot;
use gpui::{Context, SharedString};
use recorder::{Library, Outcome, Room, Saved};

use super::{App, Page, Tab, rules};
use crate::alerts::Alert;
use crate::autostart::start_with_computer;
use crate::awake::{Awake, has_mains};
use crate::chat::Line;
use crate::info::{Info, duration};
use crate::log_file::Problem;
use crate::moment::Moment;
use crate::mp4;
use crate::record::{Progress, RATE, Recorder, State};
use crate::saved::{ABOUT, CHAT, about_line, chat_line};
use crate::segment::Arrived;
use crate::settings::{ALWAYS, AUTOSTART, CLIP_MP4, RECORD_CHAT, RECORDINGS, STAY_AWAKE, WARN, WHEN_FULL};
use crate::setup::expanded;
use crate::tray::Shown;

/// Time between two looks at what the recordings do.
const LOOK_INTERVAL: Duration = Duration::from_secs(1);

/// Time between two looks at how much room is left.
const ROOM_INTERVAL: Duration = Duration::from_secs(10);

/// Time without a refresh of the display after which nobody can see the window.
const HIDDEN_AFTER: Duration = Duration::from_secs(3);

/// Milliseconds of a stream that Twitch still has when a recording starts.
const HEAD_START: i64 = 30_000;

/// What follows the name of a channel in the name of a clip.
pub const CLIP: &str = " clip";

/// Everything that is recorded.
pub struct Desk {
    /// All libraries that were in use, by their folders. After another folder is chosen, the last one can still have work.
    libraries: BTreeMap<PathBuf, Arc<Library>>,
    running: BTreeMap<String, Running>,
    /// Recordings that have ended, while their last bytes are written.
    ending: Vec<Recorder>,
    /// How many clips and MP4 files are being saved.
    saving: usize,
    /// One for each clip. It says nothing, and ends once the clip is written.
    clips: Vec<Receiver<()>>,
    /// Whether anything was recorded or saved since the start of the app.
    has_worked: bool,
    /// Channels that the viewer stopped by hand. They are not recorded again before their next stream.
    stopped: Vec<String>,
    /// Why channels are not recorded although the viewer wants that. It is tried again and again.
    problems: BTreeMap<String, Problem>,
    looked: Instant,
    /// How much room there was at the last look.
    pub room: Option<Room>,
    looked_at_room: Option<Instant>,
    /// Whether the viewer was told that the room ends soon.
    has_warned: bool,
    awake: Option<Awake>,
    /// Leaves the screen on.
    showing: Option<Awake>,
}

/// The numbers of a running recording.
pub struct Figures {
    /// What it does now.
    pub state: State,
    /// Bytes per second.
    pub rate: f64,
    /// Bytes so far.
    pub bytes: f64,
    /// Seconds so far.
    pub seconds: f64,
    /// Bytes that it probably has at the end.
    pub likely: Option<f64>,
}

struct Running {
    recorder: Recorder,
    /// What it did at the last look.
    state: State,
    /// What the channel said last about its stream.
    about: Option<(SharedString, SharedString)>,
    /// When the stream began.
    since: Option<DateTime<Utc>>,
    /// Seconds that a stream of this channel usually takes.
    usual_length: Option<f64>,
    /// Whether the viewer knows by now that it may not fit.
    is_judged: bool,
}

impl Running {
    /// Bytes that it probably still takes. Nobody knows for a stream that is longer than usual.
    fn likely_rest(&self) -> Option<f64> {
        let passed = (Utc::now() - self.since?).as_seconds_f64();
        let rest = Some(self.usual_length? - passed).filter(|rest| *rest > 0.0)?;
        Some(rest * self.recorder.progress().rate)
    }
}

impl Desk {
    /// A desk without recordings.
    pub fn new() -> Self {
        Self {
            libraries: BTreeMap::new(),
            running: BTreeMap::new(),
            ending: Vec::new(),
            saving: 0,
            clips: Vec::new(),
            has_worked: false,
            stopped: Vec::new(),
            problems: BTreeMap::new(),
            looked: Instant::now(),
            room: None,
            looked_at_room: None,
            has_warned: false,
            awake: None,
            showing: None,
        }
    }

    /// Whether a channel is recorded.
    pub fn records(&self, name: &str) -> bool {
        self.running.contains_key(name)
    }

    /// Whether something still has to be written.
    pub fn is_busy(&self) -> bool {
        !self.running.is_empty() || !self.ending.is_empty() || self.saving > 0
    }

    /// Notes that a clip or an MP4 file is being saved.
    fn begin_to_save(&mut self) {
        self.saving += 1;
        self.has_worked = true;
    }

    /// Bytes per second that all recordings take together, or that one would take.
    pub fn rate(&self) -> f64 {
        let rates = self.running.values().map(|running| running.recorder.progress().rate);
        if self.running.is_empty() { RATE } else { rates.sum() }
    }

    /// Ends all recordings, and waits until they and all clips are written.
    pub fn finish(&mut self) {
        let names: Vec<String> = self.running.keys().cloned().collect();
        for name in names {
            self.end(&name);
        }
        self.ending.drain(..).for_each(Recorder::wait);
        for clip in self.clips.drain(..) {
            let _ = clip.recv();
        }
    }

    /// Ends the recording of a channel. Returns whether there was one.
    fn end(&mut self, name: &str) -> bool {
        let Some(running) = self.running.remove(name) else { return false };
        running.recorder.end();
        self.ending.push(running.recorder);
        true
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
            self.problems.remove(channel);
        } else if let Some(running) = self.running.get_mut(channel) {
            running.since = info.since;
            let about = Some((info.title.clone(), info.category.clone()));
            if running.about != about {
                running.about = about;
                running.recorder.note_about(info.clone());
            }
        }
    }
}

impl Desk {
    /// Notes how many seconds a stream of a channel usually takes.
    pub fn note_usual_length(&mut self, channel: &str, seconds: f64) {
        if let Some(running) = self.running.get_mut(channel) {
            running.usual_length = Some(seconds);
        }
    }

    /// The numbers of a running recording.
    pub fn figures(&self, name: &str) -> Option<Figures> {
        let running = self.running.get(name)?;
        let Progress { state, rate, bytes, seconds } = running.recorder.progress();
        Some(Figures { state, rate, bytes, seconds, likely: running.likely_rest().map(|rest| bytes + rest) })
    }

    /// The channels that are recorded, and what their recordings have done so far.
    pub fn running(&self) -> impl Iterator<Item = (&str, Progress)> {
        self.running.iter().map(|(name, running)| (name.as_str(), running.recorder.progress()))
    }

    /// Recordings that have just turned out not to fit: their names, what all of them still take, and what is left.
    fn newly_too_large(&mut self) -> Option<(String, f64, f64)> {
        let left = self.room?.left as f64;
        let rest: f64 = self.running.values().filter_map(Running::likely_rest).sum();
        let is_new =
            |running: &Running| running.state == State::Running && !running.is_judged && running.usual_length.is_some();
        let new = self.running.iter_mut().filter(|(_, running)| is_new(running));
        let names: Vec<String> = new
            .map(|(name, running)| {
                running.is_judged = true;
                name.clone()
            })
            .collect();
        (!names.is_empty() && rest > left).then(|| (names.join(", "), rest, left))
    }
}

impl App {
    /// The library in the folder that the settings name. The folder is made if it lies in the home folder.
    pub(super) fn library(&mut self) -> Result<Arc<Library>> {
        let folder = expanded(&self.setup.settings.text(&RECORDINGS));
        // Elsewhere, a folder that is missing can mean a disk that is not there.
        if !folder.exists() && std::env::home_dir().is_some_and(|home| folder.starts_with(home)) {
            std::fs::create_dir_all(&folder).with_context(|| folder.display().to_string())?;
        }
        if let Some(library) = self.desk.libraries.get(&folder) {
            return Ok(library.clone());
        }
        let library = Library::open(&folder, rules(&self.setup.settings));
        let library = library.with_context(|| format!("no folder {}", folder.display()))?;
        thread::spawn({
            let (library, start) = (library.clone(), SystemTime::now());
            move || {
                if let Err(error) = library.recover().and_then(|()| mp4::delete_unfinished(&library, start)) {
                    log::warn!("something that a crash left stays: {error}");
                }
            }
        });
        self.desk.libraries.insert(folder, library.clone());
        Ok(library)
    }

    /// Lets the options for recordings count that the files hold now.
    pub(super) fn follow_recording_settings(&mut self, cx: &mut Context<Self>) {
        if let Err(error) = start_with_computer(self.program.path(), self.setup.settings.is_on(&AUTOSTART)) {
            self.say(format!("Starting with the computer: {error}"), cx);
        }
        let rules = rules(&self.setup.settings);
        self.desk.libraries.values().for_each(|library| library.follow(rules));
        self.desk.has_warned = false;
        self.desk.looked_at_room = None;
        self.look_at_channels();
    }

    /// What the icon in the tray has to tell.
    pub(super) fn shown_in_tray(&self) -> Shown {
        let recorded = self.desk.running.keys().map(|name| (name.clone(), self.display_name(name).to_string()));
        let waits = !self.setup.settings.words(&ALWAYS).is_empty();
        Shown { recorded: recorded.collect(), waits }
    }

    /// Lets the icon in the tray show what goes on now.
    pub(super) fn tell_tray(&mut self) {
        let shown = self.shown_in_tray();
        self.tray.tell(shown);
    }

    /// Ends the recording of a channel, if there is one.
    pub(super) fn stop_recording(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.desk.records(name) {
            let ended =
                self.record(name, cx).map_or_else(|error| format!("{error:#}"), |_| "Recording saved".to_owned());
            self.say(ended, cx);
        }
    }

    /// Starts or stops the recording of a channel. Returns whether it records now.
    pub fn record(&mut self, name: &str, cx: &gpui::App) -> Result<bool> {
        if self.desk.end(name) {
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
        let running =
            Running { recorder, state: State::Waiting, about: None, since: None, usual_length: None, is_judged: false };
        self.desk.running.insert(name.to_owned(), running);
        self.desk.has_worked = true;
        self.look_at_channels();
        self.chat.ask_for_usual_length(name);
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
        let started = self.start_to_record(name, cx);
        if let Some(problem) = self.desk.problems.entry(name.to_owned()).or_default().if_new(&started) {
            self.tell(Alert { title: format!("{} is not recorded", info.name), text: problem, channel: None }, cx);
        }
        if started.is_ok() {
            let title = format!("{} is recorded", info.name);
            self.tell(Alert { title, text: info.title.to_string(), channel: Some(name.to_owned().into()) }, cx);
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
                State::Running if matches!(before, State::Waiting | State::Offline) => continue,
                State::Waiting | State::Offline => continue,
                State::Running => (format!("The recording of {name} goes on"), "With a gap".to_owned()),
                State::NoRoom => (format!("The recording of {name} stopped"), self.why_no_room()),
                State::Refused => (format!("The recording of {name} stopped"), "The disk refuses to write".to_owned()),
                State::DiskMissing => (format!("The recording of {name} stopped"), "The disk is gone".to_owned()),
                State::Ended => {
                    self.desk.end(&name);
                    self.leave_unused(&name);
                    (format!("The stream of {name} is over"), "Recording saved".to_owned())
                }
            };
            self.tell(Alert { title, text, channel: Some(name.into()) }, cx);
        }
        let ending = self.desk.ending.len();
        self.desk.ending.retain(|recorder| !recorder.is_written());
        if self.desk.ending.len() < ending {
            self.delete_for_good(cx);
            self.look_at_library(cx);
        }
        let is_done = self.desk.has_worked && !self.desk.is_busy();
        if is_done && !self.has_window && !self.keeps_running() {
            return cx.quit();
        }
        self.tell_tray();
        // On battery power, a closed lid in a bag has to win.
        let stays_awake = !self.desk.running.is_empty() && self.setup.settings.is_on(&STAY_AWAKE) && has_mains();
        match (stays_awake, &self.desk.awake) {
            (false, Some(_)) => self.desk.awake = None,
            (true, None) => self.desk.awake = Awake::stay(),
            _ => {}
        }
        let is_seen = self.refresh.last.elapsed() < HIDDEN_AFTER;
        let plays = is_seen && self.tabs.get(self.watched()).is_some_and(is_playing);
        match (plays, &self.desk.showing) {
            (false, Some(_)) => self.desk.showing = None,
            (true, None) => self.desk.showing = Awake::show(),
            _ => {}
        }
        let shows_library = matches!(self.page, Some(Page::Recordings(_)));
        if self.desk.looked_at_room.is_none_or(|looked| now - looked >= ROOM_INTERVAL) {
            self.desk.looked_at_room = Some(now);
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
        if let Some((names, rest, left)) = self.desk.newly_too_large().filter(|_| !deletes) {
            let title = format!("The recording of {names} will not fit");
            let text = format!("It needs {:.0} GB, and {:.0} GB are left.", rest / 1e9, left / 1e9);
            self.tell(Alert { title, text, channel: None }, cx);
        }
        let Some(left) = self.seconds_left().filter(|_| !deletes && !self.desk.running.is_empty()) else { return };
        if left > self.setup.settings.amount(&WARN) * 60.0 {
            self.desk.has_warned = false;
        } else if !std::mem::replace(&mut self.desk.has_warned, true) {
            let title = format!("Recording stops in {:.0} min", left / 60.0);
            let text = self.desk.room.map_or_else(String::new, |room| format!("{:.1} GB left", room.left as f64 / 1e9));
            self.tell(Alert { title, text, channel: None }, cx);
        }
    }

    fn why_no_room(&self) -> String {
        let rules = rules(&self.setup.settings);
        let gigabytes = |bytes: u64| bytes / 1_000_000_000;
        match self.desk.room {
            Some(room) if room.used + rules.floor / 4 >= rules.limit => {
                format!("Limit of {} GB reached", gigabytes(rules.limit))
            }
            Some(room) => format!("The disk has {} GB left", gigabytes(room.free),),
            None => "No room left".to_owned(),
        }
    }

    /// Saves what was shown between two moments as a clip, with its chat.
    pub(super) fn save_clip(&mut self, from: Moment, to: Moment, cx: &mut Context<Self>) {
        let library = match self.library() {
            Ok(library) => library,
            Err(error) => return self.refuse(format!("{error:#}"), cx),
        };
        let Some(tab) = self.tabs.get(self.watched()) else { return };
        let segments = tab.screen.as_ref().map(|screen| screen.stretch(from, to)).unwrap_or_default();
        if segments.is_empty() {
            return self.refuse("There is nothing to save", cx);
        }
        let chat: String = tab.room.read(cx).between(from.0 / 1000, to.0 / 1000).map(chat_line).collect();
        let about = tab.info.as_ref().map(about_line).unwrap_or_default();
        let name = format!("{}{CLIP}", tab.channel_name());
        let length: f64 = segments.iter().map(Arrived::duration).sum();
        let wants_mp4 = self.setup.settings.is_on(&CLIP_MP4);
        self.desk.begin_to_save();
        self.say(format!("Saving {length:.0} s"), cx);
        let ((writing, written), (done, saved)) = (mpsc::channel(), oneshot::channel());
        self.desk.clips.retain(|clip| clip.try_recv() == Err(TryRecvError::Empty));
        self.desk.clips.push(written);
        thread::spawn(move || {
            let folder = write_clip(&library, &name, segments, &about, &chat);
            // The app can end now. The MP4 file is only a copy.
            drop(writing);
            let export = |folder: PathBuf| mp4::save(&library, &folder, &name, SystemTime::now());
            let _ = done.send(folder.and_then(|folder| if wants_mp4 { export(folder) } else { Ok(0.0) }));
        });
        cx.spawn(async move |app, cx| {
            let note = match saved.await.unwrap_or_else(|_| Err(anyhow!("it was given up"))) {
                Ok(missing) if missing > 1.0 => format!("The clip is saved. {}", without(missing)),
                Ok(_) => format!("Clip of {length:.0} s saved"),
                Err(error) => format!("The clip is not complete: {error:#}"),
            };
            let _ = app.update(cx, |app, cx| {
                app.desk.saving -= 1;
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
            Err(error) => return self.refuse(format!("{error:#}"), cx),
        };
        if mp4::saved_in(&saved.folder).is_some() {
            return self.refuse("Exported already", cx);
        }
        self.desk.begin_to_save();
        self.say(format!("Exporting {}", self.display_name(&saved.name)), cx);
        cx.spawn(async move |app, cx| {
            let save = async move { mp4::save(&library, &saved.folder, &saved.name, saved.started) };
            let note = match cx.background_executor().spawn(save).await {
                Ok(missing) if missing > 1.0 => without(missing),
                Ok(_) => "Exported".to_owned(),
                Err(error) => format!("{error:#}"),
            };
            let _ = app.update(cx, |app, cx| {
                app.desk.saving -= 1;
                app.say(note, cx);
                app.look_at_library(cx);
            });
        })
        .detach();
    }
}

/// Whether the picture of a tab moves.
fn is_playing(tab: &Tab) -> bool {
    tab.screen.as_ref().is_some_and(|screen| !screen.is_paused())
}

/// Says what an MP4 lacks.
fn without(missing: f64) -> String {
    format!("Exported, {} missing", duration(missing))
}

fn write_clip(library: &Arc<Library>, name: &str, segments: Vec<Arrived>, about: &str, chat: &str) -> Result<PathBuf> {
    let mut clip = library.record(name, RATE);
    for segment in segments {
        let outcome = clip.write(&segment.bytes()?, segment.start().0, segment.duration())?;
        if outcome != Outcome::Saved {
            bail!(State::from(outcome).label());
        }
    }
    clip.write_note(ABOUT, about.as_bytes())?;
    clip.write_note(CHAT, chat.as_bytes())?;
    // Somebody wanted exactly this, so it does not make room for others.
    library.keep(clip.folder())?;
    Ok(clip.folder().to_owned())
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use recorder::Rules;

    use crate::app::trial::Trial;
    use crate::segment::Segment;
    use crate::settings::{KEY_MENU, Setting, Value};

    #[gpui::test]
    fn a_wanted_recording_begins_once_its_disk_is_there(cx: &mut TestAppContext) {
        let mut trial = Trial::start(r#"recording.auto "ferry""#, &[], cx);
        let recordings = trial.folder.join("recordings");
        let mut hear = || {
            trial.app(|app, _, cx| {
                app.hear_info("ferry", Info { since: Some(Utc::now()), ..Info::default() }, cx);
                (app.desk.records("ferry"), app.alerts.len())
            })
        };
        std::fs::remove_dir(&recordings).expect("not there yet");
        assert_eq!([hear(), hear()], [(false, 1); 2], "one note is enough");
        std::fs::create_dir(&recordings).expect("a folder");
        assert_eq!(hear(), (true, 2));
    }

    #[gpui::test]
    fn a_clip_without_room_says_so(cx: &mut TestAppContext) {
        let trial = Trial::start("", &[], cx);
        let full = Library::open(&trial.folder.join("recordings"), Rules { limit: 0, ..Rules::default() });
        let segment = Arrived::Here(Arc::new(Segment::empty(Moment(0), 2.0)));
        let written = write_clip(&full.expect("a library"), "ferry clip", vec![segment], "", "");
        assert_eq!(written.expect_err("no room").to_string(), "Disk full");
    }

    #[gpui::test]
    fn the_end_of_the_app_waits_for_a_clip(cx: &mut TestAppContext) {
        let mut trial = Trial::start("recording.min-free 5", &["ferry"], cx);
        let has_video = |app: &App| {
            app.tabs[0].screen.as_ref().is_some_and(|screen| !screen.stretch(Moment(0), Moment::now()).is_empty())
        };
        while !trial.app(|app, _, _| has_video(app)) {
            thread::sleep(Duration::from_millis(10));
            trial.pass(Duration::from_millis(16));
        }
        let saved = trial.app(|app, _, cx| {
            app.save_clip(Moment(0), Moment::now(), cx);
            app.desk.finish();
            app.library().expect("a library").saved().expect("a folder")
        });
        // That comes last.
        assert!(matches!(&saved[..], [clip] if clip.is_kept), "{} clips", saved.len());
    }

    #[gpui::test]
    fn the_status_does_not_wait_for_the_disk(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &[], cx);
        let status = trial.app(|app, _, _| {
            app.desk.room = Some(Room { used: 1, free: 2, left: 3 });
            app.answer_status().expect("an answer")
        });
        assert_eq!(status["room"], serde_json::json!({ "used": 1, "free": 2, "left": 3 }));
    }

    fn library_after(setting: &Setting, value: Value, trial: &mut Trial) -> Arc<Library> {
        trial.app(|app, window, cx| {
            app.choose(setting, Some(value), window, cx);
            app.library().expect("a library")
        })
    }

    /// It knows what plays, and which MP4 files are not whole yet.
    #[gpui::test]
    fn a_library_outlasts_a_change_of_the_settings(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &[], cx);
        let library = trial.app(|app, _, _| app.library().expect("a library"));
        let after = library_after(&KEY_MENU, Value::Switch(false), &mut trial);
        assert!(Arc::ptr_eq(&library, &after));
    }

    #[gpui::test]
    fn another_folder_counts_at_once(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry"], cx);
        let folders = ["recordings", "elsewhere"].map(|name| {
            let folder = trial.folder.join(name);
            std::fs::create_dir_all(&folder).expect("a folder");
            Value::Text(folder.display().to_string().into())
        });
        let library = trial.app(|app, _, cx| {
            app.record("ferry", cx).expect("a recording");
            app.library().expect("a library")
        });
        let elsewhere = library_after(&RECORDINGS, folders[1].clone(), &mut trial);
        assert!(!Arc::ptr_eq(&library, &elsewhere));
        // The recording there still runs.
        let again = library_after(&RECORDINGS, folders[0].clone(), &mut trial);
        assert!(Arc::ptr_eq(&library, &again));
    }
}
