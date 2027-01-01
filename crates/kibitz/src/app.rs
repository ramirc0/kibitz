//! The window: which channels are open, which one is watched, and what is going on in them.

mod alerting;
mod card;
mod channels;
mod chat_pane;
mod command_line;
mod commands;
#[cfg(test)]
mod docs;
mod elements;
mod first_page;
pub mod labels;
mod library_page;
mod options;
mod panes;
mod picker;
pub mod player;
mod recording;
mod restarting;
mod shell;
mod sign_in;
mod status_line;
#[cfg(test)]
mod trial;
mod updating;
mod writing;

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use futures::StreamExt;
use futures::channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use gpui::{AppContext, Context, Entity, FocusHandle, Image, Pixels, SharedString, Size, Window, WindowAppearance};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::scroll::ScrollbarMode;
use gpui_component::theme::Theme as WidgetTheme;
use recorder::{RewindLimits, Rules, WhenFull};
use twitch::chat::ReplyTarget;
use twitch::emotes::Emote;

use crate::alerts::{Alert, Desktop};
use crate::channel::{Channel, PastFolder, SHORT_DELAY, Screen, is_outdated};
use crate::chat::{Chat, Event, Line, Piece};
use crate::emoji;
use crate::filter::Verdict;
use crate::info::Info;
use crate::instance::Call;
use crate::layout::{Layout, Shape};
use crate::live::{block_ads, stay_close};
use crate::measure::{Measurements, effort};
use crate::media::MediaKeys;
use crate::memory::{Memory, Remembered};
use crate::moment::Moment;
use crate::moving::redraw_due;
use crate::picture::Picture;
use crate::program::Program;
use crate::room::{Click, Images, Kind, Room, drop_decoded, kept_messages};
use crate::scheme::Scheme;
use crate::script::warm_up;
use crate::settings::{
    self, ALWAYS, AUTOSTART, BLOCK_ADS, DELAY, FLOOR, KEEP_RUNNING, LAYOUT, LIMIT, LOW_LATENCY, NIGHT_THEME, NONE,
    PALETTE, QUALITY, REMEMBER_TABS, REWIND, SHARED_LIMIT, SHARPEN_AFTER, Setting, THEME, VOLUME, WARM, WHEN_FULL,
};
use crate::setup::Setup;
use crate::sound::Sound;
use crate::source::Quality;
use crate::theme::Theme;
use crate::tray::{Tray, Wish};
use crate::watching::{Glimpse, Watching};
use card::Card;
use channels::Switcher;
use labels::Labels;
use library_page::{LibraryPage, Replay};
use options::Options;
use player::{Areas, Floating, Held, Notice};
use recording::Desk;
use sign_in::{Account, SignIn};
use updating::Updates;

/// Time between two looks at chat. Busy channels bring several messages in it, and they are drawn together.
const CHAT_INTERVAL: Duration = Duration::from_millis(50);

/// How often emotes without a message are dropped.
const TIDY_INTERVAL: Duration = Duration::from_secs(60);

/// Time between two looks at whether something is to be written down.
const REMEMBER_INTERVAL: Duration = Duration::from_secs(2);

/// How long a note stays, and how long names show after changing channels.
const BRIEF: Duration = Duration::from_millis(2500);

/// Something that happens to the messages of a channel.
type Change = Box<dyn FnOnce(&mut Room)>;

/// What the app starts with.
pub struct Start {
    /// Channels to open.
    pub channels: Vec<String>,
    /// The name of a layout. Without one, the settings decide.
    pub layout: Option<SharedString>,
    /// The name of a theme. Without one, the settings decide.
    pub theme: Option<SharedString>,
    /// Whether it starts without sound.
    pub is_muted: bool,
    /// The volume, from 0 to 1. Without one, the settings decide.
    pub volume: Option<f32>,
    /// Whether it goes on with the channels of last time, whatever the settings say.
    pub resumes: bool,
    /// What it remembers from last time.
    pub memory: Memory,
    /// The folder for files that can be deleted at any time.
    pub cache: PathBuf,
    /// Takes what the viewer clicks on the desktop.
    pub calls: UnboundedSender<Call>,
    /// The file that runs.
    pub program: Program,
}

impl Start {
    /// Finds names that nothing has. A restart goes on without them, because nobody would read the error.
    ///
    /// # Errors
    ///
    /// Fails if there is no such layout or theme.
    pub fn check(&self, setup: &Setup) -> Result<()> {
        if self.resumes {
            return Ok(());
        }
        let has_name = |name: &Option<SharedString>, known: Vec<&SharedString>| match name {
            Some(name) => known.contains(&name).then_some(()).with_context(|| format!("no {name}")),
            None => Ok(()),
        };
        has_name(&self.layout, setup.layouts.iter().map(|(name, _)| name).collect()).context("layouts")?;
        has_name(&self.theme, setup.themes.iter().map(|(name, _)| name).collect()).context("themes")
    }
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
    /// They write a command.
    Commanding,
    /// They write what a page asked for.
    Asking,
}

/// What a page asked for.
#[derive(Clone)]
enum Ask {
    /// The value of an option.
    Setting(&'static Setting),
    /// A rule for messages.
    Filter,
    /// A note about the account with this number.
    Note(String),
    /// What to look for among the options.
    Option,
    /// What to search in all recordings.
    Recordings,
    /// The token of the website, which stays hidden.
    WebsiteToken,
}

/// What lies over everything.
enum Page {
    /// All keys.
    Help,
    /// All options.
    Options(Options),
    /// A chatter.
    Card(Box<Card>),
    /// The messages that mention the viewer.
    Mentions,
    /// Signing in.
    SignIn(SignIn),
    /// All recordings.
    Recordings(Box<LibraryPage>),
}

/// A chat on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChatPane {
    /// That of the current channel, or of all channels where they share one.
    Current,
    /// That of the channel before.
    Last,
    /// The messages that mention the viewer.
    Mentions,
}

/// An open channel, and its screen while it is visible.
struct Tab {
    channel: Channel,
    /// What tells it from all other tabs. That is the name of its channel, unless a recording plays here.
    name: SharedString,
    info: Option<Info>,
    screen: Option<Screen>,
    /// The last picture that was shown.
    picture: Option<Picture>,
    /// When the viewer was here last.
    visited: Instant,
    /// Who may write here, in words. Nothing if everybody may.
    limits: Option<SharedString>,
    room: Entity<Room>,
    /// What belongs to a recording that plays here. A live channel has none.
    replay: Option<Replay>,
    /// The message that the draft answers.
    answers: Option<ReplyTarget>,
    /// What was typed and not sent.
    draft: SharedString,
    /// Mentions since the viewer was here.
    mentions: usize,
    /// The second in which messages went to the chat of all channels, and how many.
    shared: (Instant, u32),
    /// Moments that the viewer marked, by their letters.
    marks: BTreeMap<char, Moment>,
}

impl Tab {
    /// The name of its channel on Twitch, also while a recording plays here.
    fn channel_name(&self) -> &SharedString {
        self.replay.as_ref().map_or(&self.name, |replay| &replay.login)
    }
}

/// Everything in the window.
pub struct App {
    setup: Setup,
    /// The layout that the command line named. It wins over the settings.
    layout: Option<SharedString>,
    /// The theme that the command line named.
    theme: Option<SharedString>,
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
    mode: Mode,
    typed: Vec<String>,
    /// When the last key was typed.
    typed_at: Instant,
    input: Option<Entity<InputState>>,
    /// The place in the list of channels to go to.
    picked: usize,
    note: Option<(SharedString, Instant)>,
    /// Why the last command did not work, for a shell that waits for the answer.
    refusal: Option<SharedString>,
    /// Until when brief panes show.
    brief_until: Option<Instant>,
    /// Until when the names of the channels show, where a layout has them only for a moment.
    names_until: Option<Instant>,
    shows_chat: bool,
    shows_stats: bool,
    page: Option<Page>,
    ask: Option<Ask>,
    /// What the line held when it began to ask.
    text_before: SharedString,
    /// What was sent, to write it again.
    history: writing::History,
    /// The labels on what can be clicked, while they show.
    labels: Option<Labels>,
    /// Where the stretch of video begins that the viewer picks.
    picked_from: Option<Moment>,
    /// The chat that keys act on, where several show.
    focused: ChatPane,
    account: Option<Account>,
    /// The channels that the viewer follows and that are live.
    followed: Vec<(String, Info)>,
    own_emotes: Vec<Emote>,
    memory: Memory,
    shows_list: bool,
    size: Size<Pixels>,
    is_fullscreen: bool,
    past: Arc<PastFolder>,
    /// The channel that shows small over the picture.
    second: Option<SharedString>,
    floating: Floating,
    areas: Areas,
    switcher: Switcher,
    held: Option<Held>,
    /// Until when the controls show.
    mouse_until: Option<Instant>,
    is_mouse_on_picture: bool,
    mouse_on_timeline: Option<Pixels>,
    refresh: Refresh,
    focus: FocusHandle,
    chat: Chat,
    /// The emotes of each channel, and those that work everywhere.
    emotes: HashMap<Option<SharedString>, Vec<Emote>>,
    desk: Desk,
    desktop: Desktop,
    tray: Tray,
    /// The last alerts, the newest one at the end.
    alerts: Vec<Alert>,
    /// The alert that shows, and until when.
    shown_alert: Option<(Alert, Instant)>,
    /// The channel whose recording has just begun, and until when its numbers show.
    recorded_lately: Option<(String, Instant)>,
    /// The channel whose picture the picker shows.
    previewed: Option<SharedString>,
    /// Why there is no new picture.
    trouble: Option<Notice>,
    /// They count while there is a window.
    media_keys: Option<MediaKeys>,
    /// What the window is called.
    title: SharedString,
    /// What channels said last about their streams, open or not.
    known: HashMap<String, Info>,
    /// Whether the window has the focus.
    is_active: bool,
    /// Whether anything shows. Recording goes on without a window.
    has_window: bool,
    /// Whether there was ever a window that the viewer did not quit.
    had_window: bool,
    /// Whether a notification said that the app still runs.
    has_told: bool,
    sound: Option<Sound>,
    volume: f32,
    is_muted: bool,
    /// What a measurement has collected, if one runs.
    pub measurements: Measurements,
    /// What the viewer sees, for the log.
    watching: Watching,
    program: Program,
    updates: Updates,
}

/// Seconds between two refreshes up to which a window counts as drawn while it slides out of sight.
const SLIDING: f64 = 0.1;

/// Seconds between two refreshes after which the window was out of sight, even if the system does not say so.
const OUT_OF_SIGHT: f64 = 1.0;

/// How often the display refreshes.
struct Refresh {
    last: Instant,
    seconds: f64,
    /// Whether the window was out of sight at the last refresh or since then.
    was_hidden: bool,
}

impl Refresh {
    /// Notes a refresh at `now`. Returns whether the window comes back from out of sight.
    fn tick(&mut self, now: Instant, is_visible: bool) -> bool {
        let passed = (now - self.last).as_secs_f64();
        if passed > 0.025 {
            log::debug!("a frame took {:.0} ms", passed * 1e3);
        }
        self.last = now;
        if (0.5..1.5).contains(&(passed / self.seconds)) {
            self.seconds += (passed - self.seconds) * 0.01;
        }
        let was_hidden = std::mem::replace(&mut self.was_hidden, !is_visible);
        passed > if was_hidden { SLIDING } else { OUT_OF_SIGHT }
    }
}

/// Sorts channels by how soon the viewer may want them: those beside the one that shows, and then the last ones seen.
fn warmth(place: usize, watched: usize, visited: Instant) -> (bool, Reverse<Instant>) {
    (place.abs_diff(watched) > 1, Reverse(visited))
}

impl App {
    /// Opens the channels of the command line, or those of last time. Nothing shows before [`App::attach`].
    pub fn open(setup: Setup, start: Start, cx: &mut Context<Self>) -> Result<Self> {
        cx.set_global(setup.settings.clone());
        cx.set_global(setup.themes[0].1.clone());
        let (chat, events) = Chat::open(setup.settings.past_from())?;
        Self::follow_chat(events, cx);
        let (floor, seconds) = rewind_limits(&setup.settings);
        let past = PastFolder::open(&start.cache, RewindLimits::new(floor, seconds));
        let past = Arc::new(past);
        let volume = start.volume.unwrap_or_else(|| setup.settings.amount(&VOLUME) as f32 / 100.0);
        let now = Instant::now();
        let mut app = Self {
            setup,
            layout: start.layout,
            theme: start.theme,
            tabs: Vec::new(),
            current: 0,
            previous: None,
            pinned: None,
            closed: Vec::new(),
            since: now,
            last: None,
            everyone: Self::new_room(Kind::Shared, cx),
            mentions: Self::new_room(Kind::Mentions, cx),
            mode: Mode::Normal,
            typed: Vec::new(),
            typed_at: now,
            input: None,
            picked: 0,
            note: None,
            refusal: None,
            brief_until: Some(now + BRIEF),
            names_until: Some(now + BRIEF),
            shows_chat: true,
            shows_stats: false,
            page: None,
            ask: None,
            text_before: SharedString::default(),
            history: writing::History::default(),
            labels: None,
            picked_from: None,
            focused: ChatPane::Current,
            account: None,
            followed: Vec::new(),
            own_emotes: Vec::new(),
            memory: start.memory,
            shows_list: true,
            size: Size::default(),
            is_fullscreen: false,
            past,
            second: None,
            floating: Floating::default(),
            areas: Areas::default(),
            switcher: Switcher::default(),
            held: None,
            mouse_until: None,
            is_mouse_on_picture: false,
            mouse_on_timeline: None,
            refresh: Refresh { last: now, seconds: 1.0 / 60.0, was_hidden: false },
            focus: cx.focus_handle(),
            chat,
            emotes: HashMap::new(),
            desk: Desk::new(),
            desktop: Desktop::new(start.calls.clone()),
            tray: Tray::open(Self::hear_wishes(start.calls, cx)),
            alerts: Vec::new(),
            shown_alert: None,
            recorded_lately: None,
            previewed: None,
            trouble: None,
            media_keys: None,
            title: SharedString::default(),
            known: HashMap::new(),
            is_active: false,
            has_window: false,
            had_window: false,
            has_told: false,
            sound: (!cfg!(test)).then(|| Sound::start(if start.is_muted { 0.0 } else { volume })),
            volume,
            is_muted: start.is_muted,
            measurements: Measurements::default(),
            watching: Watching::new(now),
            program: start.program,
            updates: Updates::new(),
        };
        app.open_first_channels(&start.channels, start.resumes, cx);
        app.use_keyring(cx);
        app.look_at_channels();
        Self::remember_tabs(cx);
        Self::tidy_emotes(cx);
        cx.on_app_quit(|app, _| {
            app.desk.finish();
            app.past.delete();
            std::future::ready(())
        })
        .detach();
        Ok(app)
    }

    /// Shows everything in a window, which can be the first one or one after another.
    pub fn attach(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.has_window, self.had_window) = (true, true);
        self.title = SharedString::default();
        self.size = window.viewport_size();
        self.since = Instant::now();
        self.mode = Mode::Normal;
        window.focus(&self.focus, cx);
        let input = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&input, window, Self::hear_input).detach();
        // Without this, keys would go nowhere once the line for text is no longer drawn.
        cx.on_focus_lost(window, |app, window, cx| {
            app.ask = None;
            app.enter(Mode::Normal, window, cx);
        })
        .detach();
        self.input = Some(input);
        match self.setup.changes() {
            Ok(changes) => Self::follow_files(changes, window, cx),
            Err(error) => log::warn!("saved files count at the next start: {error:#}"),
        }
        self.follow_sound_settings();
        self.follow_media_keys(window, cx);
        cx.observe_window_appearance(window, |app, window, cx| app.wear(window, cx)).detach();
        cx.observe_window_visibility(window, |app, visibility, _, _| {
            app.refresh.was_hidden |= !visibility.is_visible();
        })
        .detach();
        let app = cx.entity();
        window.on_window_should_close(cx, move |_, cx| {
            app.update(cx, |app, cx| app.detach(cx));
            true
        });
        self.setup.reload();
        self.follow_settings(window, cx);
        self.ask_for_channel(window, cx);
    }

    /// Does what the viewer asks for at the icon in the tray.
    fn hear_wishes(calls: UnboundedSender<Call>, cx: &mut Context<Self>) -> UnboundedSender<Wish> {
        let (sender, mut wishes) = mpsc::unbounded();
        cx.spawn(async move |app, cx| {
            while let Some(wish) = wishes.next().await {
                let is_done = match wish {
                    Wish::Open => calls.unbounded_send(Call::open(Vec::new())).is_ok(),
                    Wish::Stop(channel) => app.update(cx, |app, cx| app.stop_recording(&channel, cx)).is_ok(),
                    Wish::Quit => app.update(cx, |_, cx| cx.quit()).is_ok(),
                };
                if !is_done {
                    return;
                }
            }
        })
        .detach();
        sender
    }

    /// Whether the app goes on without a window and without a recording.
    ///
    /// Without the setting, it ends. It also ends if it only started for a recording that a shell asked for.
    fn keeps_running(&self) -> bool {
        let settings = &self.setup.settings;
        let is_usual = self.had_window || settings.is_on(&AUTOSTART);
        !settings.words(&ALWAYS).is_empty() || settings.is_on(&KEEP_RUNNING) && is_usual
    }

    /// Whether something records, or waits for a stream to record.
    pub fn has_work(&self) -> bool {
        self.desk.is_busy() || !self.setup.settings.words(&ALWAYS).is_empty()
    }

    /// Ends the app. While something records, it only closes the window and ends with the last recording.
    fn quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_work() {
            return cx.quit();
        }
        self.had_window = false;
        self.detach(cx);
        window.remove_window();
    }

    /// Goes on without a window, or else ends the app.
    fn detach(&mut self, cx: &mut Context<Self>) {
        self.keep_draft(cx);
        self.close_page(cx);
        (self.has_window, self.is_active) = (false, false);
        if !self.desk.is_busy() && !self.keeps_running() {
            return cx.quit();
        }
        for tab in &mut self.tabs {
            (tab.screen, tab.picture) = (None, None);
        }
        (self.last, self.media_keys) = (None, None);
        if let Some(sound) = &self.sound {
            sound.follow(None);
        }
        self.choose_warm();
        let images = cx.global::<Images>().0.values().cloned().collect();
        cx.defer(|cx| drop_decoded(images, cx));
        self.tell_tray();
        let text = self.shown_in_tray().in_words();
        if !text.is_empty() || !self.has_told {
            self.desktop.show(Alert { title: "Still running".to_owned(), text, channel: None });
        }
        self.has_told = true;
    }

    /// The line for text. It exists while there is a window.
    fn input(&self) -> &Entity<InputState> {
        self.input.as_ref().expect("a window")
    }

    /// Opens the channels that the command line names, or else those of last time. After a restart, both open.
    fn open_first_channels(&mut self, channels: &[String], resumes: bool, cx: &mut Context<Self>) {
        let comes_back = resumes || channels.is_empty() && self.setup.settings.is_on(&REMEMBER_TABS);
        let last = if comes_back { self.memory.now.clone() } else { Remembered::default() };
        for name in last.tabs.iter().chain(channels) {
            if !self.tabs.iter().any(|tab| tab.name == *name) {
                self.open_channel(name, cx);
            }
        }
        let watched = channels.last().filter(|_| resumes).or(last.current.as_ref());
        self.current = self.tabs.iter().position(|tab| Some(&*tab.name) == watched.map(|name| &**name)).unwrap_or(0);
        self.choose_warm();
    }

    /// Writes down which channels are open, again and again.
    fn remember_tabs(cx: &mut Context<Self>) {
        cx.spawn(async move |app, cx| {
            let mut has_failed = false;
            loop {
                cx.background_executor().timer(REMEMBER_INTERVAL).await;
                let saved = app.update(cx, |app, _| {
                    app.note_tabs();
                    app.memory.save()
                });
                match saved {
                    Ok(Err(error)) if !has_failed => {
                        has_failed = true;
                        log::warn!("the open channels are not written down: {error}");
                    }
                    Ok(_) => {}
                    Err(_) => return,
                }
            }
        })
        .detach();
    }

    /// Notes which channels are open.
    fn note_tabs(&mut self) {
        let is_live = |tab: &&Tab| tab.replay.is_none();
        self.memory.now.tabs = self.tabs.iter().filter(is_live).map(|tab| tab.name.to_string()).collect();
        if let Some(tab) = self.tabs.get(self.current).filter(is_live) {
            self.memory.now.current = Some(tab.name.to_string());
        }
    }

    /// An empty room. A click on a name in it opens the card of that chatter.
    fn new_room(kind: Kind, cx: &mut Context<Self>) -> Entity<Room> {
        let room = cx.new(|_| Room::new(kind));
        cx.subscribe(&room, |app, room, event: &Click, cx| match event {
            Click::Chatter => {
                let line = room.read(cx).picked().cloned();
                app.show_card(line, cx);
            }
            Click::Copy => app.copy_from(&room, cx),
        })
        .detach();
        room
    }

    /// Opens one more channel at the end.
    pub fn open_channel(&mut self, name: &str, cx: &mut Context<Self>) {
        self.open_channel_at(self.tabs.len(), name, cx);
    }

    fn open_channel_at(&mut self, place: usize, name: &str, cx: &mut Context<Self>) {
        // A recording has joined it already.
        if !self.desk.records(name) {
            self.chat.join(name);
        }
        self.add_tab(place, Channel::open(name, &self.past), None, cx);
    }

    fn add_tab(&mut self, place: usize, channel: Channel, replay: Option<Replay>, cx: &mut Context<Self>) {
        let tab = Tab {
            name: channel.name.clone().into(),
            info: self.known.get(&channel.name).cloned(),
            channel,
            replay,
            screen: None,
            picture: None,
            visited: Instant::now(),
            limits: None,
            room: Self::new_room(Kind::Single, cx),
            answers: None,
            draft: SharedString::default(),
            mentions: 0,
            shared: (Instant::now(), 0),
            marks: BTreeMap::new(),
        };
        self.tabs.insert(place.min(self.tabs.len()), tab);
        self.choose_warm();
    }

    /// Keeps the channels warm that show, and as many of the last ones as the viewer wants.
    fn choose_warm(&mut self) {
        let watched = self.watched();
        let most = self.setup.settings.amount(&WARM) as usize;
        let mut others: Vec<usize> = (0..self.tabs.len())
            .filter(|place| {
                let tab = &self.tabs[*place];
                *place != watched && Some(&tab.name) != self.second.as_ref()
            })
            .collect();
        others.sort_by_key(|place| warmth(*place, watched, self.tabs[*place].visited));
        let cold: Vec<usize> = others.into_iter().skip(most).collect();
        for (place, tab) in self.tabs.iter().enumerate() {
            tab.channel.stay_warm(self.has_window && !cold.contains(&place));
        }
    }

    /// The theme that the settings name, for this time of day.
    fn chosen_theme(&self, window: &Window) -> Theme {
        let settings = &self.setup.settings;
        let is_dark = matches!(window.appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark);
        let name = self.theme.clone().unwrap_or_else(|| match settings.text(&NIGHT_THEME) {
            night if is_dark && night != "the same" => night,
            _ => settings.text(&THEME),
        });
        let themes = &self.setup.themes;
        let theme = themes.iter().find(|(known, _)| known.eq_ignore_ascii_case(&name)).unwrap_or(&themes[0]).1.clone();
        let palette = settings.text(&PALETTE);
        if palette == NONE {
            return theme.changed_by(settings);
        }
        match Scheme::open(&palette) {
            Ok(scheme) => theme.painted(&scheme).changed_by(settings),
            Err(problem) => {
                log::warn!("{palette}: {problem}");
                theme.changed_by(settings)
            }
        }
    }

    /// Draws everything as the settings say.
    fn wear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let theme = self.chosen_theme(window);
        warm_up([&theme.font, &theme.name_font], theme.size, window);
        let widgets = WidgetTheme::global_mut(cx);
        widgets.colors.foreground = theme.text;
        widgets.colors.muted_foreground = theme.faint;
        widgets.colors.caret = theme.current;
        widgets.colors.selection = theme.current.opacity(0.3);
        widgets.colors.popover = theme.raised;
        widgets.colors.popover_foreground = theme.text;
        widgets.colors.border = theme.edge;
        widgets.colors.scrollbar = theme.panel.opacity(0.0);
        widgets.colors.scrollbar_thumb = theme.faint.opacity(0.6);
        widgets.colors.scrollbar_thumb_hover = theme.dim;
        widgets.scrollbar_mode = ScrollbarMode::Always;
        widgets.font_family = theme.font.family.clone();
        cx.set_global(theme);
        for room in self.rooms() {
            room.update(cx, |room, cx| room.measure_again(cx));
        }
        cx.notify();
    }

    fn rooms(&self) -> impl Iterator<Item = &Entity<Room>> {
        self.tabs.iter().map(|tab| &tab.room).chain([&self.everyone, &self.mentions])
    }

    /// Changes an option, writes it down and lets it count at once.
    fn choose(
        &mut self,
        setting: &Setting,
        value: Option<settings::Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let value = match value {
            Some(settings::Value::Text(words)) if setting.path == PALETTE.path && words != NONE => {
                if let Err(problem) = Scheme::open(&words) {
                    return self.refuse(problem, cx);
                }
                Some(settings::Value::Text(Scheme::name_from(&words).map_or(words, SharedString::from)))
            }
            value => value,
        };
        if let Err(line) = self.setup.choose(setting, value) {
            self.say(format!("Not saved: {line}"), cx);
        }
        self.follow_settings(window, cx);
    }

    /// Lets the settings count that the files hold now.
    fn follow_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.set_global(self.setup.settings.clone());
        self.chat.want_past(self.setup.settings.past_from());
        self.follow_sound_settings();
        self.follow_media_keys(window, cx);
        self.choose_warm();
        block_ads(self.setup.settings.is_on(&BLOCK_ADS));
        self.follow_delay();
        let (floor, seconds) = rewind_limits(&self.setup.settings);
        self.past.limits.change(floor, seconds);
        self.follow_recording_settings(cx);
        self.judge_again(cx);
        self.wear(window, cx);
    }

    /// Asks the rules again about every message.
    fn judge_again(&self, cx: &mut Context<Self>) {
        let filters = &self.setup.filters;
        for room in self.rooms() {
            let tab = self.tabs.iter().find(|tab| tab.room == *room);
            room.update(cx, |room, _| {
                room.judge(|line| {
                    let channel = line.origin.as_ref().or(tab.map(Tab::channel_name));
                    filters.verdict(line, channel.map_or("", |name| name), self.own_name())
                });
            });
        }
    }

    /// The name of the viewer on Twitch, in small letters.
    fn own_name(&self) -> Option<&str> {
        self.account.as_ref().map(|account| account.login.as_str())
    }

    /// Brings every picture as close to its stream as the settings say.
    fn follow_delay(&mut self) {
        let delay = self.delay();
        stay_close(delay <= SHORT_DELAY);
        self.watching.expect_a_jump(Instant::now());
        self.tabs.iter_mut().filter_map(|tab| tab.screen.as_mut()).for_each(|screen| screen.stay_behind(delay));
    }

    /// What low latency means for ads, in few words.
    fn low_latency_note(&self) -> &'static str {
        match (self.setup.settings.is_on(&BLOCK_ADS), self.memory.now.has_website_token) {
            (false, _) => "Shows ads",
            (true, false) => "Shows the ads that reach the stream. Most do not. A website token gets around the rest.",
            (true, true) => {
                "When ads reach the stream, Kibitz opens about 15 to 30 short sessions with your Twitch login."
            }
        }
    }

    /// Whether ads can show close to the stream although the viewer blocks them.
    fn low_latency_shows_ads(&self) -> bool {
        self.setup.settings.is_on(&BLOCK_ADS) && !self.memory.now.has_website_token
    }

    /// Seconds between the newest segment and the picture.
    fn delay(&self) -> f64 {
        let settings = &self.setup.settings;
        if settings.is_on(&LOW_LATENCY) { SHORT_DELAY } else { settings.amount(&DELAY) }
    }

    fn is_tall(&self) -> bool {
        self.size.height > self.size.width
    }

    fn shape(&self) -> Shape {
        Shape::of(self.size.width.into(), self.size.height.into())
    }

    /// The layout that counts now.
    fn layout(&self) -> &Layout {
        if self.is_fullscreen { &self.setup.fullscreen } else { self.windowed_layout() }
    }

    /// The layout of a window that does not fill the screen.
    fn windowed_layout(&self) -> &Layout {
        let name = self.layout.clone().unwrap_or_else(|| self.setup.settings.text(&LAYOUT));
        let layouts = &self.setup.layouts;
        &layouts.iter().find(|(known, _)| known.eq_ignore_ascii_case(&name)).unwrap_or(&layouts[0]).1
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

    /// Says why something that the viewer wanted does not work.
    fn refuse(&mut self, problem: impl Into<SharedString>, cx: &mut Context<Self>) {
        let problem = problem.into();
        self.refusal = Some(problem.clone());
        self.say(problem, cx);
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
                    app.move_saved_chat(cx);
                    app.look_after_recordings(cx);
                    app.log_the_last_minute();
                    app.tell_media_keys();
                    let trouble = app.find_trouble();
                    if trouble != app.trouble {
                        app.trouble = trouble;
                        cx.notify();
                    }
                };
                if app.update(cx, hear).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// Drops the emotes that no message has any more, again and again.
    fn tidy_emotes(cx: &mut Context<Self>) {
        cx.spawn(async move |app, cx| {
            loop {
                cx.background_executor().timer(TIDY_INTERVAL).await;
                let Ok(unused) = app.update(cx, |app, cx| app.take_unused_emotes(cx)) else { return };
                cx.update(|cx| drop_decoded(unused, cx));
            }
        })
        .detach();
    }

    fn take_unused_emotes(&mut self, cx: &mut Context<Self>) -> Vec<Arc<Image>> {
        let mut images = std::mem::take(cx.global_mut::<Images>());
        let recorded: Vec<&SharedString> = match &self.page {
            Some(Page::Recordings(page)) => page.titles().collect(),
            _ => Vec::new(),
        };
        let played = self.tabs.iter().filter_map(|tab| Some(&tab.replay.as_ref()?.about.title));
        let titles = self.known.values().map(|info| &info.title).chain(recorded).chain(played);
        let in_titles = titles.flat_map(|title| emoji::apart(title)).filter_map(|piece| match piece {
            Piece::Emoji { url, .. } => Some(url),
            _ => None,
        });
        let faces = self.known.values().chain(self.followed.iter().map(|(_, info)| info));
        let faces = faces.flat_map(|info| info.face.iter().chain(&info.cover).cloned());
        let used = self.rooms().flat_map(|room| room.read(cx).images()).chain(in_titles).chain(faces);
        let stills = match &self.page {
            Some(Page::Recordings(page)) => page.stills(),
            _ => Vec::new(),
        };
        let used = used.chain(stills).collect();
        let unused = images.take_unused(&used);
        cx.set_global(images);
        unused.iter().for_each(|(url, _)| self.chat.forget(url));
        unused.into_iter().map(|(_, image)| image).collect()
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
                    app.follow_settings(window, cx);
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
        let kept = kept_messages(cx);
        for event in events {
            let (channel, change): (_, Change) = match event {
                Event::Message(channel, mut line) => {
                    line.verdict = self.setup.filters.verdict(&line, &channel, self.own_name());
                    self.record_chat(&channel, &line);
                    if line.verdict == Verdict::Mention {
                        self.tell_about_mention(&channel, &line, cx);
                    }
                    if line.verdict != Verdict::Hide {
                        self.pass_on(&channel, &line, cx);
                    }
                    (channel, Box::new(move |room| room.add(line, kept)))
                }
                Event::Past(channel, mut past) => {
                    for line in &mut past {
                        line.verdict = self.setup.filters.verdict(line, &channel, self.own_name());
                    }
                    (channel, Box::new(move |room| room.add_past(past)))
                }
                Event::Limits(channel, limits) => {
                    if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.name == channel) {
                        tab.limits = limits;
                    }
                    continue;
                }
                Event::Emotes(channel, emotes) => {
                    self.emotes.insert(channel.map(Into::into), emotes);
                    continue;
                }
                Event::Person(login, person) => {
                    self.hear_about(&login, person, cx);
                    continue;
                }
                Event::Code(code) => {
                    self.hear_code(code, cx);
                    continue;
                }
                Event::SignedIn(token) => {
                    self.hear_signed_in(token, cx);
                    continue;
                }
                Event::NotSignedIn(problem) => {
                    self.hear_not_signed_in(problem, cx);
                    continue;
                }
                Event::OwnEmotes(emotes) => {
                    self.own_emotes = emotes;
                    continue;
                }
                Event::Followed(live) => {
                    live.iter().filter_map(|(_, info)| info.face.as_ref()).for_each(|face| self.chat.fetch(face));
                    self.followed = live;
                    continue;
                }
                Event::Note(note) => {
                    self.say(note, cx);
                    continue;
                }
                Event::Removed(channel, id) => self.remove(channel, move |line| line.id == id, cx),
                Event::Cleared(channel, chatter) => {
                    let is_meant = move |line: &Line| chatter.as_ref().is_none_or(|chatter| line.chatter == *chatter);
                    self.remove(channel, is_meant, cx)
                }
                Event::Info(channel, info) => {
                    self.hear_info(&channel, info, cx);
                    continue;
                }
                Event::UsualLength(channel, seconds) => {
                    self.desk.note_usual_length(&channel, seconds);
                    continue;
                }
                Event::Image(url, image) => {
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

    /// Marks messages of a channel as removed where several channels share a room. Returns the change for its own one.
    fn remove(
        &self,
        channel: String,
        is_meant: impl Fn(&Line) -> bool + 'static,
        cx: &mut Context<Self>,
    ) -> (String, Change) {
        for room in [&self.everyone, &self.mentions] {
            room.update(cx, |room, cx| {
                room.remove(|line| line.origin.as_ref().is_some_and(|origin| *origin == channel) && is_meant(line));
                cx.notify();
            });
        }
        (channel, Box::new(move |room| room.remove(is_meant)))
    }

    /// Shows the messages that belong to the pictures.
    fn move_chat(&mut self, cx: &mut Context<Self>) {
        let milliseconds = |moment: Moment| moment.0 / 1000;
        for tab in &self.tabs {
            let shown = tab.screen.as_ref().map(Screen::moment);
            let until = shown.or_else(|| tab.channel.stream()?.live(self.delay())).map(milliseconds);
            show_until(&tab.room, until, cx);
        }
        let watched = self.tabs.get(self.watched());
        let is_live = watched.and_then(|tab| tab.channel.stream()).is_some();
        let until = is_live.then(|| chrono::Utc::now().timestamp_millis() - (self.delay() * 1e3) as i64);
        show_until(&self.everyone, until, cx);
    }

    /// Adds a message to the rooms that several channels share.
    fn pass_on(&mut self, channel: &str, line: &Line, cx: &mut Context<Self>) {
        let Some(place) = self.tabs.iter().position(|tab| tab.name == channel) else { return };
        let is_mention = line.verdict == Verdict::Mention;
        let (kept, share) = (kept_messages(cx), self.setup.settings.amount(&SHARED_LIMIT) as u32);
        let (is_current, now) = (place == self.current, Instant::now());
        let tab = &mut self.tabs[place];
        if now - tab.shared.0 >= Duration::from_secs(1) {
            tab.shared = (now, 0);
        }
        tab.shared.1 += 1;
        let has_room = tab.shared.1 <= share;
        tab.mentions += usize::from(is_mention && !is_current);
        let origin = Some(tab.name.clone());
        for (room, _) in [(&self.everyone, has_room), (&self.mentions, is_mention)].into_iter().filter(|(_, is)| *is) {
            let line = Line { origin: origin.clone(), ..line.clone() };
            room.update(cx, |room, cx| {
                room.add(line, kept);
                cx.notify();
            });
        }
    }

    /// Redraws at each refresh of the display for which a new picture is due.
    pub fn follow_the_display(app: Entity<Self>, window: &Window) {
        window.on_next_frame(move |window, cx| {
            let now = Instant::now();
            redraw_due(now, cx);
            app.update(cx, |app, cx| {
                let is_back = app.refresh.tick(now, window.is_visible());
                if is_back {
                    app.tabs.iter_mut().filter_map(|tab| tab.screen.as_mut()).for_each(|screen| screen.settle(now));
                }
                app.is_active = window.is_window_active();
                let shape = (window.viewport_size(), window.is_fullscreen());
                let is_new_shape = shape != (app.size, app.is_fullscreen);
                (app.size, app.is_fullscreen) = shape;
                if is_new_shape {
                    app.hide_labels(cx);
                }
                app.previewed = if app.mode == Mode::Picking { app.picked_channel(cx) } else { None };
                app.open_screens(now);
                app.log_what_shows(now, is_back);
                app.name_window(window);
                let is_outdated = is_new_shape
                    | app.note.take_if(|(_, end)| *end < now).is_some()
                    | app.shown_alert.take_if(|(_, end)| *end < now).is_some()
                    | app.recorded_lately.take_if(|(_, end)| *end < now).is_some()
                    | app.brief_until.take_if(|end| *end < now).is_some()
                    | app.names_until.take_if(|end| *end < now).is_some()
                    | app.rest_mouse(now, cx)
                    | app.is_menu_due(now)
                    | app.forget_typed(now);
                let is_due = |tab: &Tab| tab.screen.as_ref().is_some_and(|screen| screen.is_due(now));
                if is_outdated || app.tabs.iter().any(is_due) {
                    cx.notify();
                }
            });
            Self::follow_the_display(app, window);
        });
    }

    /// Logs what happens to the picture and the sound that the viewer follows.
    fn log_what_shows(&mut self, now: Instant, is_back: bool) {
        let tab = self.tabs.get(self.watched());
        let glimpse = tab.and_then(|tab| Some((tab, tab.screen.as_ref()?))).map(|(tab, screen)| {
            let picture = tab.picture.as_ref().map(|picture| picture.moment);
            let silent = self.sound.as_ref().map_or(0.0, Sound::missing);
            Glimpse { is_back, ..Glimpse::of(&tab.channel.name, screen, picture, silent) }
        });
        for event in self.watching.note(glimpse, now) {
            log::info!("{event}");
        }
    }

    /// Logs once a minute what it added up to.
    fn log_the_last_minute(&mut self) {
        if let Some(sums) = self.watching.minute(Instant::now()) {
            let (delay, has_ads) = (self.delay(), !self.setup.settings.is_on(&BLOCK_ADS));
            let has_speakers = self.sound.as_ref().is_some_and(Sound::has_speakers);
            let (processor, memory) = effort();
            log::info!(
                "{sums} delay={delay:.0} ads={has_ads} speakers={has_speakers} cpu_s={processor:.1} peak_mb={memory:.0}"
            );
        }
    }

    /// Names the window after the channel whose picture shows.
    fn name_window(&mut self, window: &mut Window) {
        let title = self.tabs.get(self.watched()).map_or("Kibitz".into(), Tab::title);
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }
    }

    /// Opens the screens of visible channels, closes the others, and sharpens the one that is watched.
    fn open_screens(&mut self, now: Instant) {
        let shows_all = self.layout().shows_all_pictures(self.shape());
        let delay = self.delay();
        let watched = self.watched();
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            let is_second = [&self.second, &self.previewed].contains(&&Some(tab.name.clone()));
            if index != watched && !shows_all && !is_second {
                tab.screen = None;
                tab.picture = None;
            } else {
                let live = tab.channel.stream();
                if is_outdated(tab.screen.as_ref().map(Screen::stream), live.as_ref())
                    && let Some(screen) = live.and_then(|stream| Screen::open(stream, delay))
                {
                    tab.screen = Some(screen);
                }
            }
        }
        self.tabs.iter_mut().filter_map(|tab| tab.screen.as_mut()).for_each(|screen| screen.keep_going(now));
        let screen = self.tabs.get_mut(watched).and_then(|tab| tab.screen.as_mut());
        if let Some(sound) = &self.sound {
            sound.follow(screen.as_ref().map(|screen| screen.sound()));
        }
        let most_lines = self.setup.settings.text(&QUALITY).strip_suffix('p').and_then(|lines| lines.parse().ok());
        if (now - self.since).as_secs_f64() * 1e3 > self.setup.settings.amount(&SHARPEN_AFTER)
            && let Some(screen) = screen
        {
            screen.sharpen(most_lines.map_or(Quality::BEST, Quality::UpTo));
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
                // The picture of the last channel stays until the next one is there, unless none will come.
                if picture.is_some() || tab.screen.is_none() {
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
        match (event, self.mode) {
            // The viewer clicked on the line for messages.
            (InputEvent::Focus, Mode::Normal) => self.enter(Mode::Writing, window, cx),
            (InputEvent::PressEnter { .. }, Mode::Writing) => self.complete_or_send(window, cx),
            (InputEvent::PressEnter { .. }, Mode::Commanding) => self.use_command_line(None, window, cx),
            (InputEvent::PressEnter { .. }, Mode::Asking) => self.answer(&text, window, cx),
            (InputEvent::Change, Mode::Writing | Mode::Commanding) => {
                self.picked = 0;
                self.fetch_completions(cx);
                cx.notify();
            }
            (InputEvent::PressEnter { .. }, Mode::Searching) => self.enter(Mode::Normal, window, cx),
            (InputEvent::PressEnter { .. }, Mode::Picking) => self.go_to_picked(window, cx),
            (InputEvent::Change, Mode::Searching) => {
                self.in_room(cx, |room| room.search(&text));
            }
            (InputEvent::Change, Mode::Asking) => {
                if let (Some(Ask::Option), Some(Page::Options(options))) = (&self.ask, &mut self.page) {
                    options.look_for(&text, self.setup.filters.0.len());
                    cx.notify();
                }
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

/// How much room recordings may take, as the settings say.
pub fn rules(settings: &settings::Settings) -> Rules {
    let gigabytes = |setting| (settings.amount(setting) * 1e9) as u64;
    let when_full = match settings.text(&WHEN_FULL).as_ref() {
        "delete oldest" => WhenFull::DeleteOldest,
        _ => WhenFull::Stop,
    };
    Rules { limit: gigabytes(&LIMIT), floor: gigabytes(&FLOOR), when_full, ..Rules::default() }
}

/// Bytes that stay free on the disk, and seconds of its past that each open channel keeps.
fn rewind_limits(settings: &settings::Settings) -> (u64, f64) {
    (rules(settings).floor, settings.amount(&REWIND) * 60.0)
}

#[cfg(test)]
mod tests {
    use std::thread;

    use gpui::{TestAppContext, WindowVisibility};
    use recorder::Rewind;

    use super::trial::Trial;
    use super::*;
    use crate::settings::Value;

    #[test]
    fn a_window_that_slides_out_of_sight_is_back_when_it_is_drawn_again() {
        let mut refresh = Refresh { last: Instant::now(), seconds: 1.0 / 60.0, was_hidden: false };
        let mut is_back = |milliseconds: u64, is_visible: bool| {
            refresh.tick(refresh.last + Duration::from_millis(milliseconds), is_visible)
        };
        assert!(!is_back(16, true) && !is_back(700, true), "a hitch");
        assert!(!is_back(16, false) && !is_back(16, false), "it slides");
        assert!(is_back(500, true));
        assert!(!is_back(16, true) && !is_back(500, true));
        assert!(is_back(1_200, true), "some systems do not say that it was out of sight");
    }

    #[gpui::test]
    fn a_look_at_another_workspace_is_no_hitch(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry"], cx);
        let start = Instant::now();
        while trial.app(|app, _, _| app.tabs[0].screen.is_none()) {
            assert!(start.elapsed() < Duration::from_secs(5), "a stream");
            trial.pass(Duration::from_millis(20));
        }
        trial.pass(Duration::from_millis(20));
        trial.cx.simulate_visibility_change(WindowVisibility::Hidden);
        thread::sleep(Duration::from_millis(900));
        trial.cx.simulate_visibility_change(WindowVisibility::Visible);
        trial.pass(Duration::from_millis(20));
        let now = Instant::now() + Duration::from_secs(60);
        let minute = trial.app(|app, _, _| app.watching.minute(now)).expect("a minute");
        let (_, longest) = minute.rsplit_once("frame_ms=").expect("the longest frame");
        assert!(longest.parse::<f64>().expect("a number") < 900.0, "{minute}");
    }

    #[gpui::test]
    fn a_shorter_rewind_buffer_counts_at_once(cx: &mut TestAppContext) {
        let mut trial = Trial::start("recording.min-free 5", &[], cx);
        let limits = trial.app(|app, _, _| app.past.limits.clone());
        let mut rewind = Rewind::open(&trial.folder.join("rewind"), limits).expect("a folder");
        let mut lengths = || {
            for start in 0..3 {
                assert!(rewind.put(start, b"a minute", 60.0).expect("a disk"));
            }
            rewind.pieces().count()
        };
        assert_eq!(lengths(), 3);
        trial.app(|app, window, cx| app.choose(&REWIND, Some(Value::Amount(0.0)), window, cx));
        assert_eq!(lengths(), 1);
    }

    /// A message to the viewer in a channel.
    fn said(channel: &str, id: &str, chatter: &str) -> Event {
        let sent = chrono::Utc::now().timestamp_millis();
        let line =
            Line { id: id.to_owned(), chatter: chatter.to_owned(), text: "hi viewer".to_owned(), ..Line::default() };
        Event::Message(channel.to_owned(), Line { sent, ..line })
    }

    #[gpui::test]
    fn a_message_that_a_moderator_removed_goes_from_every_chat(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry", "offline"], cx);
        let left = trial.app(|app, _, cx| {
            app.account = Some(Account { login: "viewer".to_owned() });
            let said = [
                said("ferry", "1", "one"),
                said("ferry", "2", "two"),
                said("offline", "3", "two"),
                said("offline", "4", "one"),
            ];
            app.hear(said.into(), cx);
            app.hear(vec![Event::Removed("ferry".to_owned(), "1".to_owned())], cx);
            app.hear(vec![Event::Cleared("offline".to_owned(), Some("two".to_owned()))], cx);
            app.rooms()
                .map(|room| {
                    let lines = room.read(cx).between(0, i64::MAX).filter(|line| !line.is_deleted);
                    lines.map(|line| line.id.clone()).collect::<Vec<_>>()
                })
                .collect::<Vec<_>>()
        });
        assert_eq!(left, [vec!["2"], vec!["4"], vec!["2", "4"], vec!["2", "4"]]);
    }

    #[test]
    fn the_channels_beside_the_current_one_stay_warm_first() {
        let now = Instant::now();
        // The channel at each place was seen that many seconds ago.
        let ages = [1, 2, 50, 0, 90, 3];
        let mut places = vec![0, 1, 2, 4, 5];
        places.sort_by_key(|place| warmth(*place, 3, now - Duration::from_secs(ages[*place])));
        assert_eq!(places, [2, 4, 0, 1, 5]);
    }
}
