//! The window: which channels are open, which one is watched, and what is going on in them.

mod commands;
mod panes;
mod player;

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use futures::StreamExt;
use futures::channel::mpsc::UnboundedReceiver;
use gpui::{AppContext, Context, Entity, FocusHandle, Pixels, SharedString, Window};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::theme::Theme;
use recorder::{Library, Rules};

use crate::channel::{Channel, DELAY, EndOnDrop, PastFolder, Screen, Stream, is_outdated};
use crate::chat::{Chat, Event, Line};
use crate::info::Info;
use crate::layout::Layout;
use crate::measure::Measurements;
use crate::moment::Moment;
use crate::picture::Picture;
use crate::record::record;
use crate::room::{Images, Room};
use crate::script::warm_up;
use crate::setup::{Setup, cache_folder};
use crate::sound::Sound;
use player::{Areas, Floating, Held};

/// Seconds on a channel after which its best quality is worth the download.
const STAY: f64 = 0.3;

/// Time between two looks at chat. Busy channels bring several messages in it, and they are drawn together.
const CHAT_INTERVAL: Duration = Duration::from_millis(50);

/// Messages per second that a channel may add to the chat of all channels.
const SHARE: u32 = 2;

/// How often emotes without a message are dropped.
const TIDY_INTERVAL: Duration = Duration::from_secs(60);
/// How long a note stays, and how long names show after changing channels.
const BRIEF: Duration = Duration::from_millis(2500);

/// Something that happens to the messages of a channel.
type Change = Box<dyn FnOnce(&mut Room)>;

/// What the app starts with.
pub struct Start {
    /// Channels to open.
    pub channels: Vec<String>,
    /// The name of a layout. Without one, a page asks.
    pub layout: Option<SharedString>,
    /// The name of a look. Without one, the page that asks uses the first one.
    pub look: Option<SharedString>,
    /// Words that mark a message as a mention.
    pub highlights: Vec<String>,
    /// The folder for recordings.
    pub recordings: Option<PathBuf>,
    /// Whether it starts without sound.
    pub is_muted: bool,
}

/// What keys do at the moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// They are commands.
    Normal,
    /// They write a message.
    Writing,
    /// They write what to search for.
    Searching,
    /// They write the name of a channel.
    Picking,
}

/// An open channel, and its screen while it is visible.
struct Tab {
    channel: Channel,
    name: SharedString,
    info: Option<Info>,
    screen: Option<Screen>,
    /// The last picture that was shown.
    picture: Option<Picture>,
    room: Entity<Room>,
    /// The stream that is recorded. A recording goes on when a channel comes back.
    recording: Option<(Arc<Stream>, EndOnDrop)>,
    /// What was typed and not sent.
    draft: SharedString,
    /// Mentions since the viewer was here.
    mentions: usize,
    /// The second in which messages went to the chat of all channels, and how many.
    shared: (Instant, u32),
    /// Moments that the viewer marked, by their letters.
    marks: BTreeMap<char, Moment>,
}

/// Everything in the window.
pub struct App {
    setup: Setup,
    layout: Option<SharedString>,
    look: SharedString,
    tabs: Vec<Tab>,
    current: usize,
    previous: Option<SharedString>,
    /// The channel whose picture stays while chat changes.
    pinned: Option<SharedString>,
    /// Places and names of closed channels.
    closed: Vec<(usize, SharedString)>,
    /// When the viewer came to the current channel.
    since: Instant,
    /// The last picture that was shown. It stays until the next channel has one.
    last: Option<Picture>,
    /// Messages of all channels.
    everyone: Entity<Room>,
    /// Messages that mention the viewer.
    mentions: Entity<Room>,
    highlights: Vec<String>,
    mode: Mode,
    typed: Vec<String>,
    /// When the last key was typed.
    typed_at: Instant,
    input: Entity<InputState>,
    /// The place in the list of channels to go to.
    picked: usize,
    note: Option<(SharedString, Instant)>,
    /// Until when brief panes show.
    brief_until: Option<Instant>,
    shows_chat: bool,
    shows_stats: bool,
    shows_help: bool,
    shows_list: bool,
    is_tall: bool,
    is_fullscreen: bool,
    /// Seconds between the newest segment and the picture.
    delay: f64,
    past: Arc<PastFolder>,
    /// The channel that shows small over the picture.
    second: Option<SharedString>,
    floating: Floating,
    areas: Areas,
    held: Option<Held>,
    /// Until when the controls show.
    mouse_until: Option<Instant>,
    is_mouse_on_picture: bool,
    mouse_on_timeline: Option<Pixels>,
    refresh: Refresh,
    focus: FocusHandle,
    chat: Chat,
    library: Option<Arc<Library>>,
    sound: Option<Sound>,
    volume: f32,
    is_muted: bool,
    /// What a measurement has collected, if one runs.
    pub measurements: Measurements,
}

/// How often the display refreshes.
struct Refresh {
    last: Instant,
    seconds: f64,
}

impl Refresh {
    fn tick(&mut self, now: Instant) {
        let passed = (now - self.last).as_secs_f64();
        if passed > 0.025 {
            log::debug!("a frame took {:.0} ms", passed * 1e3);
        }
        self.last = now;
        if (0.5..1.5).contains(&(passed / self.seconds)) {
            self.seconds += (passed - self.seconds) * 0.01;
        }
    }
}

impl App {
    /// Opens the channels and watches the first one.
    pub fn open(setup: Setup, start: Start, window: &mut Window, cx: &mut Context<Self>) -> Result<Self> {
        let look = start.look.or_else(|| setup.looks.first().map(|(name, _)| name.clone())).context("no looks")?;
        if let Some(name) = &start.layout {
            setup.layouts.iter().find(|(known, _)| known == name).with_context(|| format!("no layout {name}"))?;
        }
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let input = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&input, window, Self::hear_input).detach();
        let (chat, events) = Chat::open()?;
        Self::follow_chat(events, cx);
        Self::follow_files(setup.changes()?, window, cx);
        Self::tidy_emotes(window, cx);
        let past = Arc::new(PastFolder::open(&cache_folder(), Rules::default().floor)?);
        let library = start.recordings.map(|folder| Library::open(&folder, Rules::default())).transpose()?;
        let volume = 0.5;
        let sound = Sound::open(if start.is_muted { 0.0 } else { volume });
        let now = Instant::now();
        let mut app = Self {
            setup,
            layout: start.layout,
            look: look.clone(),
            tabs: Vec::new(),
            current: 0,
            previous: None,
            pinned: None,
            closed: Vec::new(),
            since: now,
            last: None,
            everyone: cx.new(|_| Room::new()),
            mentions: cx.new(|_| Room::new()),
            highlights: start.highlights.iter().map(|word| word.to_lowercase()).collect(),
            mode: Mode::Normal,
            typed: Vec::new(),
            typed_at: now,
            input,
            picked: 0,
            note: None,
            brief_until: Some(now + BRIEF),
            shows_chat: true,
            shows_stats: false,
            shows_help: false,
            shows_list: true,
            is_tall: false,
            is_fullscreen: false,
            delay: DELAY,
            past,
            second: None,
            floating: Floating::default(),
            areas: Areas::default(),
            held: None,
            mouse_until: None,
            is_mouse_on_picture: false,
            mouse_on_timeline: None,
            refresh: Refresh { last: now, seconds: 1.0 / 60.0 },
            focus,
            chat,
            library,
            sound: sound.inspect_err(|error| log::warn!("no sound: {error:#}")).ok(),
            volume,
            is_muted: start.is_muted,
            measurements: Measurements::default(),
        };
        app.wear(&look, window, cx).context("no such look")?;
        for name in &start.channels {
            app.open_channel(name, cx);
        }
        Ok(app)
    }

    /// Opens one more channel at the end.
    pub fn open_channel(&mut self, name: &str, cx: &mut Context<Self>) {
        self.open_channel_at(self.tabs.len(), name, cx);
    }

    fn open_channel_at(&mut self, place: usize, name: &str, cx: &mut Context<Self>) {
        self.chat.join(name);
        let tab = Tab {
            channel: Channel::open(name, &self.past),
            name: name.to_owned().into(),
            info: None,
            screen: None,
            picture: None,
            room: cx.new(|_| Room::new()),
            recording: None,
            draft: SharedString::default(),
            mentions: 0,
            shared: (Instant::now(), 0),
            marks: BTreeMap::new(),
        };
        self.tabs.insert(place.min(self.tabs.len()), tab);
    }

    /// Starts or stops the recording of a channel. Returns whether it records now.
    pub fn record(&mut self, name: &str) -> bool {
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.name == name) else { return false };
        tab.recording = match (&tab.recording, tab.channel.stream(), &self.library) {
            (None, Some(stream), Some(library)) => Some((stream.clone(), record(stream, name, library))),
            _ => None,
        };
        tab.recording.is_some()
    }

    /// Changes to a look. Returns nothing if there is none with this name.
    fn wear(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) -> Option<()> {
        let look = self.setup.looks.iter().find(|(known, _)| known == name).map(|(_, look)| look.clone())?;
        warm_up([&look.font, &look.name_font], look.size, window);
        let theme = Theme::global_mut(cx);
        theme.colors.foreground = look.text;
        theme.colors.muted_foreground = look.faint;
        theme.colors.caret = look.current;
        theme.colors.selection = look.current.opacity(0.3);
        theme.font_family = look.font.family.clone();
        self.look = name.to_owned().into();
        cx.set_global(look);
        for room in self.tabs.iter().map(|tab| &tab.room).chain([&self.everyone, &self.mentions]) {
            room.update(cx, |room, cx| room.measure_again(cx));
        }
        cx.notify();
        Some(())
    }

    fn layout(&self) -> Option<&Layout> {
        let name = self.layout.as_ref()?;
        if self.is_fullscreen {
            return Some(&self.setup.fullscreen);
        }
        self.setup.layouts.iter().find(|(known, _)| known == name).map(|(_, layout)| layout)
    }

    /// The place of the channel whose picture shows.
    fn watched(&self) -> usize {
        let pinned = self.pinned.as_ref().and_then(|name| self.tabs.iter().position(|tab| tab.name == *name));
        pinned.unwrap_or(self.current)
    }

    fn say(&mut self, note: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.note = Some((note.into(), Instant::now() + BRIEF));
        cx.notify();
    }

    /// Hands messages to their rooms.
    fn follow_chat(mut events: UnboundedReceiver<Event>, cx: &mut Context<Self>) {
        cx.spawn(async move |app, cx| {
            loop {
                cx.background_executor().timer(CHAT_INTERVAL).await;
                let mut arrived = Vec::new();
                while let Ok(event) = events.try_recv() {
                    arrived.push(event);
                }
                let hear = |app: &mut Self, cx: &mut Context<Self>| {
                    app.hear(arrived, cx);
                    app.move_chat(cx);
                };
                if app.update(cx, hear).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// Drops the emotes that no message has any more, again and again.
    fn tidy_emotes(window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |app, cx| {
            loop {
                cx.background_executor().timer(TIDY_INTERVAL).await;
                if app.update_in(cx, |app, window, cx| app.drop_unused_emotes(window, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    fn drop_unused_emotes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut images = std::mem::take(cx.global_mut::<Images>());
        let rooms = self.tabs.iter().map(|tab| &tab.room).chain([&self.everyone, &self.mentions]);
        let unused = images.take_unused(rooms.map(|room| room.read(cx)));
        cx.set_global(images);
        for (url, image) in unused {
            self.chat.forget(&url);
            if let Some(decoded) = image.clone().get_render_image(window, cx) {
                window.drop_image(decoded).ok();
            }
            image.remove_asset(cx);
        }
    }

    /// Reads the files again when one is saved.
    fn follow_files(mut changes: UnboundedReceiver<()>, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |app, cx| {
            while changes.next().await.is_some() {
                // An editor may write a file in several steps.
                cx.background_executor().timer(Duration::from_millis(30)).await;
                while changes.try_recv().is_ok() {}
                let result = app.update_in(cx, |app, window, cx| {
                    app.setup.reload();
                    log::debug!("read the files again, mistakes: {:?}", app.setup.mistakes);
                    let look = app.look.clone();
                    app.wear(&look, window, cx);
                    cx.notify();
                });
                if result.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// Hands what happened in chat to its rooms.
    pub fn hear(&mut self, events: Vec<Event>, cx: &mut Context<Self>) {
        let mut changes: HashMap<String, Vec<Change>> = HashMap::new();
        for event in events {
            let (channel, change): (_, Change) = match event {
                Event::Message(channel, line) => {
                    self.pass_on(&channel, &line, cx);
                    (channel, Box::new(|room| room.add(line)))
                }
                Event::Removed(channel, id) => (channel, Box::new(move |room| room.remove(|line| line.id == id))),
                Event::Cleared(channel, chatter) => (
                    channel,
                    Box::new(move |room| {
                        room.remove(|line| chatter.as_ref().is_none_or(|chatter| line.chatter == *chatter))
                    }),
                ),
                Event::Info(channel, info) => {
                    if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.name == channel) {
                        tab.info = Some(info);
                        cx.notify();
                    }
                    continue;
                }
                Event::Emote(url, image) => {
                    cx.global_mut::<Images>().0.insert(url, image);
                    let rooms = [&self.everyone, &self.mentions];
                    for room in rooms.into_iter().chain(self.tabs.get(self.current).map(|tab| &tab.room)) {
                        room.update(cx, |_, cx| cx.notify());
                    }
                    continue;
                }
            };
            changes.entry(channel).or_default().push(change);
        }
        for (channel, changes) in changes {
            if let Some(tab) = self.tabs.iter().find(|tab| tab.name == channel) {
                tab.room.update(cx, |room, cx| {
                    changes.into_iter().for_each(|change| change(room));
                    cx.notify();
                });
            }
        }
    }

    /// Shows the messages that belong to the pictures.
    fn move_chat(&mut self, cx: &mut Context<Self>) {
        let milliseconds = |moment: Moment| moment.0 / 1000;
        for tab in &self.tabs {
            let shown = tab.screen.as_ref().map(Screen::moment);
            let until = shown.or_else(|| tab.channel.stream()?.live(self.delay)).map(milliseconds);
            show_until(&tab.room, until, cx);
        }
        let watched = self.tabs.get(self.watched());
        let is_live = watched.and_then(|tab| tab.channel.stream()).is_some();
        let until = is_live.then(|| chrono::Utc::now().timestamp_millis() - (self.delay * 1e3) as i64);
        show_until(&self.everyone, until, cx);
    }

    /// Adds a message to the rooms that several channels share.
    fn pass_on(&mut self, channel: &str, line: &Line, cx: &mut Context<Self>) {
        let Some(place) = self.tabs.iter().position(|tab| tab.name == channel) else { return };
        let text = line.text.to_lowercase();
        let is_mention = self.highlights.iter().any(|word| text.contains(word));
        let (is_current, now) = (place == self.current, Instant::now());
        let tab = &mut self.tabs[place];
        if now - tab.shared.0 >= Duration::from_secs(1) {
            tab.shared = (now, 0);
        }
        tab.shared.1 += 1;
        let has_room = tab.shared.1 <= SHARE;
        tab.mentions += usize::from(is_mention && !is_current);
        let origin = Some(tab.name.clone());
        for (room, _) in [(&self.everyone, has_room), (&self.mentions, is_mention)].into_iter().filter(|(_, is)| *is) {
            let line = Line { origin: origin.clone(), ..line.clone() };
            room.update(cx, |room, cx| {
                room.add(line);
                cx.notify();
            });
        }
    }

    /// Redraws at each refresh of the display for which a new picture is due.
    pub fn follow_the_display(app: Entity<Self>, window: &Window) {
        window.on_next_frame(move |window, cx| {
            let now = Instant::now();
            app.update(cx, |app, cx| {
                app.refresh.tick(now);
                let size = window.viewport_size();
                app.is_tall = size.height > size.width;
                app.is_fullscreen = window.is_fullscreen();
                app.open_screens(now);
                let is_over = app.note.take_if(|(_, end)| *end < now).is_some()
                    | app.brief_until.take_if(|end| *end < now).is_some()
                    | app.rest_mouse(now, cx)
                    | app.is_menu_due(now);
                let is_due = |tab: &Tab| tab.screen.as_ref().is_some_and(|screen| screen.is_due(now));
                if is_over || app.tabs.iter().any(is_due) {
                    cx.notify();
                }
            });
            Self::follow_the_display(app, window);
        });
    }

    /// Opens the screens of visible channels, closes the others, and sharpens the one that is watched.
    fn open_screens(&mut self, now: Instant) {
        let shows_all = self.layout().is_some_and(|layout| layout.shows_all_pictures(self.is_tall));
        let watched = self.watched();
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            if let (Some((used, _)), Some(library)) = (&tab.recording, &self.library)
                && let Some(live) = tab.channel.stream()
                && is_outdated(Some(used), Some(&live))
            {
                tab.recording = Some((live.clone(), record(live, &tab.name, library)));
            }
            let is_second = Some(&tab.name) == self.second.as_ref();
            if index != watched && !shows_all && !is_second {
                tab.screen = None;
                tab.picture = None;
            } else {
                let live = tab.channel.stream();
                if is_outdated(tab.screen.as_ref().map(Screen::stream), live.as_ref())
                    && let Some(screen) = live.and_then(|stream| Screen::open(stream, self.delay))
                {
                    tab.screen = Some(screen);
                }
            }
        }
        let screen = self.tabs.get_mut(watched).and_then(|tab| tab.screen.as_mut());
        if let Some(sound) = &self.sound {
            sound.follow(screen.as_ref().map(|screen| screen.sound()));
        }
        if (now - self.since).as_secs_f64() > STAY
            && let Some(screen) = screen
        {
            screen.sharpen();
        }
    }

    /// Takes the pictures that are due from the screens.
    fn collect_pictures(&mut self) {
        let (now, refresh, watched) = (self.refresh.last, self.refresh.seconds, self.watched());
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            let picture = tab.screen.as_mut().and_then(|screen| screen.picture(now, refresh));
            if index == watched {
                let sharp = tab.screen.as_ref().is_some_and(Screen::is_sharp);
                self.measurements.show(picture.as_ref(), sharp, now);
                if picture.is_some() {
                    self.last.clone_from(&picture);
                }
            }
            if picture.is_some() {
                tab.picture = picture;
            }
        }
    }

    /// Writes down what the screens have shown so far.
    pub fn collect(&mut self, window: &Window, cx: &gpui::App) {
        self.measurements.refresh = self.refresh.seconds;
        self.measurements.copied = window.gpu_frames_failed();
        self.measurements.punctuality = self
            .tabs
            .iter()
            .filter_map(|tab| {
                let screen = tab.screen.as_ref()?;
                Some((tab.channel.name.clone(), screen.is_sharp(), screen.punctuality()))
            })
            .collect();
        self.measurements.messages =
            self.tabs.iter().map(|tab| (tab.channel.name.clone(), tab.room.read(cx).count())).collect();
    }

    fn hear_input(
        &mut self,
        input: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = input.read(cx).value();
        if matches!(event, InputEvent::Change) {
            log::debug!("text {text:?} in {:?}", self.mode);
        }
        match (event, self.mode) {
            // The viewer clicked on the line for messages.
            (InputEvent::Focus, Mode::Normal) => self.enter(Mode::Writing, window, cx),
            (InputEvent::PressEnter { .. }, Mode::Writing) => {
                self.say("Not sent. This prototype cannot sign in, so the draft stays.", cx);
            }
            (InputEvent::PressEnter { .. }, Mode::Searching) => self.enter(Mode::Normal, window, cx),
            (InputEvent::PressEnter { .. }, Mode::Picking) => self.go_to_picked(window, cx),
            (InputEvent::Change, Mode::Searching) => {
                self.in_room(cx, |room| room.search(&text));
            }
            (InputEvent::Change, Mode::Picking) => {
                self.picked = 0;
                cx.notify();
            }
            _ => {}
        }
    }
}

/// Shows the messages of a room up to a time in milliseconds, or all of them.
fn show_until(room: &Entity<Room>, until: Option<i64>, cx: &mut Context<App>) {
    room.update(cx, |room, cx| {
        if room.show_until(until) {
            cx.notify();
        }
    });
}
