//! What lies over the picture: controls, the rewind bar, a second picture and a chat that can be moved.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use futures::StreamExt;
use gpui::{
    AnyElement, Bounds, Context, CursorStyle, Div, Entity, FontWeight, Hsla, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Window, black, canvas, div, point, px, relative,
};

use souvlaki::MediaControlEvent;

use super::elements::{bar, card_over, dot, face, heading, key, middle, name, raised};
use super::labels::Clickable;
use super::panes::{have, screen};
use super::{App, Tab};
use crate::icons::Icon;
use crate::info::{duration, size};
use crate::keys::Command;
use crate::layout::Pane;
use crate::layout::arrangement::{ASPECT, Placed};
use crate::media::{MediaKeys, Showing};
use crate::moment::Moment;
use crate::room::Room;
use crate::segment::Trouble;
use crate::settings::{CHAT_WIDTH, Kind, LIMIT, LIST_WIDTH, LOUDNESS, MEDIA_KEYS, Setting, Value};
use crate::theme::Theme;

/// How long the controls stay after the mouse has moved.
const CONTROLS: Duration = Duration::from_millis(2500);

/// How long a picture may be missing before the viewer is told why.
const PATIENCE: Duration = Duration::from_secs(4);

/// How long an alert and the panel of a new recording stay.
pub const CARD: Duration = Duration::from_secs(8);

/// The height of the controls in pixels, with the timeline.
pub(super) const CONTROLS_HEIGHT: f32 = 74.0;

/// The width of a picture below which the controls keep only what matters most.
const NARROW: f32 = 480.0;

/// The height of a picture below which what lies over it takes less room.
const LOW: f32 = 260.0;

/// The height of a picture below which it has no room for a few lines.
const TINY: f32 = 135.0;

/// The width of the second picture, as a share of the large one.
const SECOND: f32 = 0.28;

/// Pixels that the mouse has to move before a click counts as dragging.
const STILL: f32 = 4.0;

/// The width of the strip in which the mouse gets hold of the edge of a pane.
const EDGE: f32 = 8.0;

/// The width that the picture keeps while a pane beside it grows.
const LEAST_PICTURE: f32 = 240.0;

/// Where something was drawn last. The mouse needs to know.
pub type Area = Rc<Cell<Bounds<Pixels>>>;

/// Where the parts were drawn that the mouse can grab.
#[derive(Default)]
pub struct Areas {
    /// What can be clicked, for the labels.
    pub clickable: Clickable,
    /// The chats that show, which know themselves what can be clicked in them.
    pub chats: RefCell<Vec<Entity<Room>>>,
    pub picture: Area,
    /// The list of what the last word can become.
    pub completions: Area,
    timeline: Area,
    volume: Area,
}

/// What the mouse holds.
#[derive(Clone, Copy)]
pub enum Grip {
    Timeline,
    Volume,
    /// The slider of an option, which was drawn at `line`.
    Slider {
        setting: &'static Setting,
        line: Bounds<Pixels>,
    },
    /// The second picture.
    Second,
    /// The chat over the picture.
    Chat,
    /// The corner of that chat.
    ChatCorner,
    /// The edge of a pane beside the picture. `grows` is 1 or -1, the way it widens, up to `most`.
    Edge {
        setting: &'static Setting,
        grows: f32,
        most: f32,
    },
}

/// Something that the mouse holds, since where, and where that thing was then.
#[derive(Clone, Copy)]
pub struct Held {
    grip: Grip,
    from: Point<Pixels>,
    was: Bounds<f32>,
    has_moved: bool,
}

/// What floats over the picture.
pub struct Floating {
    /// The place of the second picture, in shares of the room around it.
    second: Point<f32>,
    /// The place of chat in shares of the window, once somebody has moved it.
    pub chat: Option<Bounds<f32>>,
}

impl Default for Floating {
    fn default() -> Self {
        Self { second: point(0.972, 0.055), chat: None }
    }
}

/// Why there is no new picture, or a worse one.
#[derive(Clone, Debug, PartialEq)]
pub enum Notice {
    /// It in a few words, beside the picture that still comes.
    Note(SharedString),
    /// Nothing can be seen before the ad break ends. It has been like this for so long, such as `0:48`.
    AdBreak(SharedString),
    /// Nothing more can be seen before the next stream, as these words say.
    Ended(SharedString),
}

impl Notice {
    /// It in a few words.
    pub fn text(&self) -> SharedString {
        match self {
            Self::Note(text) | Self::Ended(text) => text.clone(),
            Self::AdBreak(time) => format!("Ad break, {time}").into(),
        }
    }
}

/// Remembers where its parent was drawn.
pub fn remember(area: &Area) -> impl IntoElement + use<> {
    let area = area.clone();
    canvas(move |bounds, _, _| area.set(bounds), |_, (), _, _| ()).absolute().inset_0()
}

/// How far `position` is along `line`, from 0 to 1.
fn share_along(position: Pixels, line: Bounds<Pixels>) -> f32 {
    ((position - line.left()) / line.size.width.max(px(1.0))).clamp(0.0, 1.0)
}

/// A line that is filled with a color up to a share of its length, which the mouse can drag.
pub fn slider(share: f32, color: Hsla, track: Hsla, area: &Area, theme: &Theme) -> Div {
    let line = |color| div().absolute().left_0().top(theme.scaled(8.0)).h(theme.scaled(4.0)).bg(color);
    div()
        .relative()
        .h(theme.scaled(20.0))
        .cursor_pointer()
        .child(line(track).w_full())
        .child(line(color).w(relative(share)))
        .child(
            div()
                .absolute()
                .left(relative(share))
                .ml(-theme.scaled(6.0))
                .top(theme.scaled(4.0))
                .size(theme.scaled(12.0))
                .rounded_full()
                .bg(color),
        )
        .child(remember(area))
}

impl App {
    /// Whether the controls show.
    pub(super) fn shows_controls(&self) -> bool {
        let has_tabs = !self.tabs.is_empty();
        has_tabs
            && (self.mouse_until.is_some()
                || self.held.is_some()
                || self.picked_from.is_some()
                || self.tabs.get(self.watched()).is_some_and(is_paused))
    }

    /// Shows the controls for a while.
    pub(super) fn show_controls(&mut self) {
        self.mouse_until = Some(Instant::now() + CONTROLS);
    }

    /// Hides the controls once the mouse has rested. Returns whether that was now.
    pub(super) fn rest_mouse(&mut self, now: Instant, cx: &gpui::App) -> bool {
        let is_over = self.mouse_until.take_if(|end| *end < now).is_some();
        if is_over && self.is_mouse_on_picture {
            cx.hide_cursor_until_mouse_moves();
        }
        is_over
    }

    /// Lets the options for sound count.
    pub(super) fn follow_sound_settings(&self) {
        let share = match &*self.setup.settings.text(&LOUDNESS) {
            "light" => 0.5,
            "strong" => 1.0,
            _ => 0.0,
        };
        self.sound.iter().for_each(|sound| sound.even_out(share));
    }

    /// Does what the media keys say, as long as this window is open and the viewer wants that.
    pub(super) fn follow_media_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let is_wanted = self.setup.settings.is_on(&MEDIA_KEYS);
        if !is_wanted {
            self.media_keys = None;
        }
        if !is_wanted || self.media_keys.is_some() {
            return;
        }
        let Some((keys, mut events)) = MediaKeys::listen() else { return };
        self.media_keys = Some(keys);
        cx.spawn_in(window, async move |app, cx| {
            while let Some(event) = events.next().await {
                if app.update_in(cx, |app, window, cx| app.press_media_key(&event, window, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    fn press_media_key(&mut self, event: &MediaControlEvent, window: &mut Window, cx: &mut Context<Self>) {
        let paused = self.tabs.get(self.watched()).map(is_paused);
        match event {
            MediaControlEvent::Toggle => self.do_now(Command::Pause, window, cx),
            MediaControlEvent::Play if paused == Some(true) => self.do_now(Command::Pause, window, cx),
            MediaControlEvent::Pause | MediaControlEvent::Stop if paused == Some(false) => {
                self.do_now(Command::Pause, window, cx);
            }
            MediaControlEvent::Next => self.do_now(Command::NextChannel, window, cx),
            MediaControlEvent::Previous => self.do_now(Command::PreviousChannel, window, cx),
            MediaControlEvent::Raise => window.activate_window(),
            MediaControlEvent::Quit => self.quit(window, cx),
            _ => {}
        }
    }

    /// Tells the desktop what shows.
    pub(super) fn tell_media_keys(&mut self) {
        let Some(tab) = self.tabs.get(self.watched()) else { return };
        let title = match (&tab.replay, &tab.info) {
            (Some(replay), _) => replay.about.title.to_string(),
            (None, Some(info)) => info.title.to_string(),
            (None, None) => String::new(),
        };
        let showing = Showing { channel: tab.title().to_string(), title, is_paused: is_paused(tab) };
        if let Some(keys) = &mut self.media_keys {
            keys.tell(showing);
        }
    }

    /// What lies over the watched picture, below its controls.
    pub(super) fn over_picture(&self, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut parts = vec![remember(&self.areas.picture).into_any_element()];
        // On a page, the picture is too small for them.
        if self.shows_page() {
            return parts;
        }
        parts.extend(self.second_picture(theme, cx).map(IntoElement::into_any_element));
        parts.extend(self.trouble.as_ref().and_then(|notice| cover(notice, theme)).map(IntoElement::into_any_element));
        parts
    }

    /// The card in the corner of a pane with this height. It lies over the controls, because there may be no room beside
    /// them.
    pub(super) fn corner(&self, height: f32, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let is_low = px(height) < theme.scaled(LOW);
        let card = self.corner_card(is_low, theme, cx)?;
        let is_at_left = self.layout().has_chat_over_picture(self.shape());
        let row = div().absolute().left(theme.scaled(16.0)).right(theme.scaled(16.0)).flex();
        let row = match is_at_left {
            true => row.top(theme.scaled(44.0)),
            false => row.top(theme.scaled(if is_low { 8.0 } else { 16.0 })).justify_end(),
        };
        let corner = div().occlude().w(theme.scaled(400.0)).max_w_full().debug_selector(|| "corner".to_owned());
        Some(row.child(corner.child(card)))
    }

    /// What the app says in the other corner of that pane, one below another.
    pub(super) fn reports(&self, height: f32, theme: &Theme) -> Div {
        let note = match &self.trouble {
            Some(Notice::Note(text)) => Some(note(text.clone(), theme)),
            _ => None,
        };
        let nudge = self.nudge(theme).filter(|_| !self.is_busy() && !self.shows_switcher());
        let has_picture = !matches!(self.trouble, Some(Notice::AdBreak(_)));
        let stats = (self.shows_stats && has_picture).then(|| self.stats(px(height) < theme.scaled(LOW), theme));
        let column = div().size_full().flex().flex_col().items_start();
        column.children(note).children(nudge).children(stats)
    }

    /// The numbers behind the picture.
    fn stats(&self, is_low: bool, theme: &Theme) -> Div {
        let mut lines = Vec::new();
        let tab = self.tabs.get(self.watched());
        if let Some(facts) = tab.and_then(|tab| tab.picture.as_ref()).map(|picture| &picture.facts) {
            lines.push(("Format", facts.format.clone()));
            lines.push(("Frame rate", facts.frame_rate.clone()));
            lines.push(("Bitrate", facts.bitrate.clone()));
        }
        if let Some(screen) = tab.and_then(|tab| tab.screen.as_ref()) {
            let punctuality = screen.punctuality();
            lines.push(("Dropped frames", format!("{} of {}", punctuality.late, punctuality.due)));
            lines.push(("Latency", format!("{:.1} s", screen.behind())));
        }
        lines.push(("Display", format!("{:.1} Hz", 1.0 / self.refresh.seconds)));
        if let Some(change) = self.measurements.changes.last().and_then(|change| change.picture) {
            lines.push(("Last switch", format!("{change:.0} ms")));
        }
        let rows = lines.into_iter().map(|(name, value)| {
            let name = div().min_w_0().truncate().text_color(theme.over_dim).child(name);
            let name = if is_low { name } else { name.w(theme.scaled(124.0)) };
            let row = div().flex().gap(theme.scaled(16.0)).child(name).child(div().flex_none().child(value));
            // Side by side, short names and long values have room in a small picture too.
            if is_low { row.justify_between() } else { row }
        });
        let stats = card_over(theme)
            .debug_selector(|| "stats".to_owned())
            .max_w(relative(0.85))
            .ml(theme.scaled(16.0))
            .px(theme.scaled(16.0))
            .rounded(theme.radius);
        let stats = match is_low {
            true => stats.mt(theme.scaled(6.0)).py(theme.scaled(6.0)).line_height(theme.size * 1.3),
            false => stats.mt(theme.scaled(16.0)).py(theme.scaled(12.0)),
        };
        stats.children(rows)
    }

    /// The latest alert, what a new recording takes, or that there is another version.
    fn corner_card(&self, is_low: bool, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if let Some((alert, _)) = &self.shown_alert {
            let info = alert.channel.as_ref().and_then(|channel| self.known.get(channel.as_ref()));
            let face = info.map(|info| face(Some(info), &info.name, theme.scaled(46.0), theme, cx));
            let text = div()
                .flex_1()
                .min_w_0()
                .child(name(alert.title.clone(), theme).truncate())
                .child(div().truncate().text_color(theme.over_dim).child(alert.text.clone()));
            let row = card_over(theme)
                .flex()
                .items_center()
                .gap(theme.scaled(14.0))
                .px(theme.scaled(16.0))
                .py(theme.scaled(14.0));
            let row = row.border_l(px(3.0)).border_color(theme.alert).children(face).child(text);
            return Some(self.button("alert", row, Command::LatestAlert, cx).into_any_element());
        }
        let Some((channel, _)) = &self.recorded_lately else { return self.update_card(theme, cx) };
        let figures = self.desk.figures(channel)?;
        let gigabytes = |bytes: f64| format!("{:.1} GB", bytes / 1e9);
        let mut rows = vec![
            ("So far", format!("{}, {}", duration(figures.seconds), size(figures.bytes as u64))),
            ("Per hour", gigabytes(figures.rate * 3600.0)),
        ];
        rows.extend(figures.likely.map(|likely| ("Likely total", gigabytes(likely))));
        let room = self.desk.room;
        rows.extend(room.map(|room| ("Space left", gigabytes(room.left as f64))));
        let rows = rows.into_iter().map(|(fact, value)| {
            let fact = div().flex_none().text_color(theme.over_dim).child(fact);
            let fact = if is_low { fact } else { fact.w(theme.scaled(80.0)) };
            div().flex().flex_none().gap(theme.scaled(if is_low { 8.0 } else { 16.0 })).child(fact).child(value)
        });
        let limit = self.setup.settings.amount(&LIMIT) * 1e9;
        let title = heading(format!("Recording {}", self.display_name(channel)), 16.0, theme).truncate();
        let title = div().flex().items_center().gap(theme.scaled(9.0)).child(dot(theme)).child(title);
        let facts = div().flex().gap_y(px(3.0)).children(rows);
        let panel = card_over(theme).px(theme.scaled(18.0)).flex().flex_col();
        let panel = match is_low {
            true => panel.py(theme.scaled(9.0)).gap(theme.scaled(6.0)).line_height(theme.size * 1.3),
            false => panel.py(theme.scaled(15.0)).gap(theme.scaled(10.0)),
        };
        let facts = if is_low { facts.flex_wrap().gap_x(theme.scaled(20.0)) } else { facts.flex_col() };
        let panel = panel.child(title).child(facts);
        let panel = panel.children(room.map(|room| bar((room.used as f64 / limit) as f32, theme)));
        Some(panel.into_any_element())
    }

    /// Where to go from a stream that is over, in the middle of a pane with this height. It lies over the controls too.
    pub(super) fn ended_card(&self, height: f32, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let Some(Notice::Ended(text)) = &self.trouble else { return None };
        let (is_low, is_tiny) = (px(height) < theme.scaled(LOW), px(height) < theme.scaled(TINY));
        let mut ways = vec![(Icon::Add, Command::PickChannel), (Icon::Close, Command::CloseChannel)];
        if self.tabs.len() > 1 {
            ways.insert(0, (Icon::NextOne, Command::NextChannel));
        }
        let ways = ways.into_iter().map(|(sign, does)| {
            if is_tiny {
                let way = self.icon_button(sign, theme.scaled(18.0), does, theme, cx).size(theme.scaled(28.0));
                return way.hover(|way| way.bg(theme.picked));
            }
            let way = div()
                .flex()
                .items_center()
                .gap(theme.scaled(12.0))
                .px(theme.scaled(8.0))
                .py(px(3.0))
                .rounded(theme.radius);
            let way = way.child(key(self.key_of(&does), theme)).child(does.does());
            self.button(SharedString::from(does.name()), way, does, cx).hover(|way| way.bg(theme.picked))
        });
        let ways = div().ml(-theme.scaled(8.0)).children(ways.collect::<Vec<_>>());
        let card = raised(theme).id("ended-card").w(theme.scaled(400.0)).max_w(relative(0.94)).max_h(relative(0.94));
        let card = card.overflow_y_scroll();
        let card = if is_low {
            let (letters, margin) = if is_tiny { (13.0, 8.0) } else { (18.0, 16.0) };
            card.px(theme.scaled(margin))
                .py(theme.scaled(10.0))
                .child(heading(text.clone(), letters, theme).truncate())
                .child(ways.mt(theme.scaled(4.0)).flex().flex_wrap())
        } else {
            let waits = div().mt(theme.scaled(8.0)).text_color(theme.dim).child("Waiting for the next stream");
            let card = card.px(theme.scaled(28.0)).py(theme.scaled(24.0)).child(heading(text.clone(), 24.0, theme));
            card.child(waits).child(ways.mt(theme.scaled(12.0)))
        };
        Some(middle().debug_selector(|| "ended".to_owned()).child(card))
    }

    /// Why there is no new picture, or a worse one.
    pub(super) fn find_trouble(&self) -> Option<Notice> {
        let tab = self.tabs.get(self.watched())?;
        let is_offline = tab.info.as_ref().is_some_and(|info| info.since.is_none()) && tab.replay.is_none();
        let note = |text: String| Some(Notice::Note(text.into()));
        let ad_break = |seconds: f64| Some(Notice::AdBreak(duration(seconds)));
        let Some(screen) = &tab.screen else {
            let waited = self.since.elapsed();
            return match tab.channel.stream() {
                _ if is_offline => Some(Notice::Ended(format!("{} is offline", tab.title()).into())),
                Some(stream) if stream.has_only_ads() => ad_break(waited.as_secs_f64()),
                _ if waited > PATIENCE => note(format!("Waiting for {}", tab.title())),
                _ => None,
            };
        };
        if let Some(missing) = screen.without_picture_in_ad_break() {
            return ad_break(missing);
        }
        match screen.trouble()? {
            Trouble::Lost(since) if !is_offline => {
                let lost = since.elapsed();
                if lost < PATIENCE {
                    return None;
                }
                note(format!("No connection for {}", duration(lost.as_secs_f64())))
            }
            // What is saved still plays.
            Trouble::Over | Trouble::Lost(_) => {
                let text = format!("{} ended the stream", tab.title()).into();
                Some(if screen.is_at_end() { Notice::Ended(text) } else { Notice::Note(text) })
            }
            Trouble::SmallCopy => note("Ad break, lower quality".to_owned()),
            Trouble::NoCopy => note("Ad break".to_owned()),
        }
    }

    /// The buttons along the lower side of the picture, below the part of the stream that can be played.
    pub(super) fn controls(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let tab = &self.tabs[self.watched()];
        let screen = tab.screen.as_ref();
        let is_narrow = self.areas.picture.get().size.width < theme.scaled(NARROW);
        let mut control = |sign: Icon, does: Command| {
            let control = self.icon_button(sign, theme.scaled(20.0), does, theme, cx).size(theme.scaled(34.0));
            control.hover(|control| control.bg(theme.over_text.opacity(0.14)))
        };
        let pause = control(if is_paused(tab) { Icon::Play } else { Icon::Pause }, Command::Pause);
        let back = control(Icon::Rewind, Command::Back);
        let ahead = control(Icon::Forward, Command::Ahead);
        let mute = control(if self.is_muted { Icon::Muted } else { Icon::Sound }, Command::Mute);
        let mut right = Vec::new();
        if tab.replay.is_none() && self.desk.records(&tab.name) {
            right.push(control(Icon::Stop, Command::Record).text_color(theme.recording));
        } else if tab.replay.is_none() {
            right.push(control(Icon::Record, Command::Record));
        }
        right.push(control(Icon::Clip, Command::Clip));
        if !is_narrow {
            right.push(control(Icon::Stats, Command::Stats));
            right.extend((self.tabs.len() > 1).then(|| control(Icon::PictureInPicture, Command::SecondPicture)));
        }
        let has_list = have(self.layout().panes(self.shape(), false), |pane| *pane == Pane::Channels);
        right.extend(has_list.then(|| control(Icon::ChannelList, Command::ChannelList)));
        right.push(control(Icon::Chat, Command::Chat));
        let size = if self.is_fullscreen { Icon::LeaveFullscreen } else { Icon::Fullscreen };
        right.push(control(size, Command::Fullscreen));
        let is_live = tab.replay.is_none() && screen.is_some_and(|screen| screen.is_live());
        let place = match (screen, self.picked_from) {
            (Some(screen), Some(from)) => format!("Clip of {:.0} s", (screen.moment() - from).abs()).into(),
            (Some(screen), _) if screen.is_saved() => screen.place().unwrap_or_default().into(),
            (Some(_), _) if is_live => "Live".into(),
            (Some(screen), _) => format!("{} behind", duration(screen.behind())).into(),
            (None, _) => SharedString::default(),
        };
        let place = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(theme.scaled(7.0))
            .children(is_live.then(|| dot(theme)))
            .child(place);
        let place = self.button("live", place, Command::Live, cx).hover(|place| place.text_color(theme.over_dim));
        let facts = tab.picture.as_ref().filter(|_| !is_narrow).map(|picture| &picture.facts);
        let quality = facts.map(|facts| div().text_color(theme.over_dim).child(facts.quality.clone()));
        let loud = if self.is_muted { 0.0 } else { self.volume };
        let volume = (!is_narrow).then(|| {
            slider(loud, theme.over_text, theme.over_dim.opacity(0.4), &self.areas.volume, theme)
                .w(theme.scaled(90.0))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|app, event, window, cx| app.grab(Grip::Volume, event, window, cx)),
                )
        });
        let row = div()
            .h(theme.scaled(48.0))
            .px(theme.scaled(11.0))
            .flex()
            .items_center()
            .gap(theme.scaled(4.0))
            .children((!is_narrow).then_some(back))
            .child(pause)
            .children((!is_narrow).then_some(ahead))
            .child(mute)
            .children(volume)
            .child(place.ml(theme.scaled(20.0)))
            .child(div().flex_1())
            .children(quality.map(|quality| quality.mr(theme.scaled(8.0))))
            .children(right);
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .bg(theme.over)
            .text_color(theme.over_text)
            .text_size(theme.size)
            .line_height(theme.line_height)
            .children(self.seek_bar(theme, cx).map(|bar| bar.mx(theme.scaled(18.0)).mt(theme.scaled(6.0))))
            .child(row)
    }

    /// The part of the stream that can be played, with the marks and the stretch that is picked.
    fn seek_bar(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let tab = self.tabs.get(self.watched())?;
        let screen = tab.screen.as_ref()?;
        let (oldest, live) = screen.range()?;
        let length = (live - oldest).max(1.0);
        let share = |moment: Moment| ((moment - oldest) / length).clamp(0.0, 1.0) as f32;
        let now = if screen.is_live() { 1.0 } else { share(screen.moment()) };
        let picked = self.picked_from.map(|from| {
            let (start, end) = (share(from).min(now), share(from).max(now));
            let picked = div()
                .absolute()
                .top(theme.scaled(6.0))
                .h(theme.scaled(8.0))
                .left(relative(start))
                .w(relative(end - start));
            picked.min_w(px(3.0)).bg(theme.alert)
        });
        let marks = tab.marks.iter().filter(|(_, moment)| **moment >= oldest).map(|(letter, moment)| {
            let sign =
                div().flex_none().px(theme.scaled(4.0)).font(theme.code_font.clone()).font_weight(FontWeight::BOLD);
            let sign = sign
                .text_size(theme.scaled(11.0))
                .line_height(theme.scaled(14.0))
                .bg(theme.alert)
                .text_color(theme.panel);
            let anchor = div().absolute().left(relative(share(*moment))).top(-theme.scaled(9.0)).w(px(0.0));
            anchor.flex().justify_center().child(sign.child(letter.to_string()))
        });
        let bar = slider(now, theme.current, theme.over_dim.opacity(0.4), &self.areas.timeline, theme)
            .children(picked)
            .children(marks.collect::<Vec<_>>())
            .children(self.hovered_moment(length, theme))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|app, event, window, cx| app.grab(Grip::Timeline, event, window, cx)),
            );
        Some(bar)
    }

    /// The time under the mouse on a seek bar of so many seconds.
    fn hovered_moment(&self, length: f64, theme: &Theme) -> Option<Div> {
        let share = share_along(self.mouse_on_timeline?, self.areas.timeline.get());
        let is_saved = self.tabs.get(self.watched())?.replay.is_some();
        let text = match is_saved {
            true => duration(f64::from(share) * length),
            false => format!("-{}", duration(f64::from(1.0 - share) * length)).into(),
        };
        let label = div()
            .absolute()
            .left(relative(share))
            .top(-theme.scaled(28.0))
            .ml(-theme.scaled(20.0))
            .rounded(theme.radius);
        Some(label.px(theme.scaled(6.0)).bg(theme.raised).text_color(theme.text).child(text))
    }

    /// The name of the channel on a picture that stays while chat changes.
    pub(super) fn pinned_label(&self, theme: &Theme) -> Option<Div> {
        let role = self.pinned.as_ref().map(|_| Icon::Pin);
        let role = role.or_else(|| self.has_second_pane().then_some(Icon::Sound).filter(|_| self.second.is_some()));
        role.filter(|_| !self.shows_controls()).map(|role| self.label_over(self.watched(), Some(role), theme))
    }

    /// Whether the layout has a place for a second picture.
    fn has_second_pane(&self) -> bool {
        let panes = self.layout().panes(self.shape(), true);
        panes.iter().any(|place| place.contains(&|pane| *pane == Pane::Second))
    }

    /// The second picture, where the layout has a place for it. A click brings it to the front.
    pub(super) fn second_pane(&self, area: Div, theme: &Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        let area = area.id("second-pane").bg(black());
        let Some(index) = self.tabs.iter().position(|tab| Some(&tab.name) == self.second.as_ref()) else { return area };
        area.cursor_pointer()
            .occlude()
            .child(screen(self.tabs[index].picture.clone()).size_full())
            .child(self.label_over(index, None, theme))
            .on_click(cx.listener(|app, _, window, cx| app.swap_pictures(window, cx)))
    }

    /// The channel that shows small over the picture, where the layout has no place for it.
    fn second_picture(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let index = self.tabs.iter().position(|tab| Some(&tab.name) == self.second.as_ref())?;
        if self.has_second_pane() || self.layout().shows_wall() {
            return None;
        }
        let place = self.floating.second;
        let picture = div()
            .id("second-picture")
            .debug_selector(|| "second picture".to_owned())
            .absolute()
            .left(relative(place.x * (1.0 - SECOND)))
            .top(relative(place.y))
            // Margins are shares of the width, on every side.
            .mt(relative(-place.y * SECOND / ASPECT))
            .w(relative(SECOND))
            .aspect_ratio(ASPECT)
            .bg(black())
            .cursor(CursorStyle::OpenHand)
            .child(screen(self.tabs[index].picture.clone()).size_full())
            .child(self.label_over(index, None, theme))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|app, event, window, cx| app.grab(Grip::Second, event, window, cx)),
            );
        Some(picture)
    }

    /// Lies over the head of a chat over the picture. It moves the chat, and its corner makes it larger.
    pub(super) fn handle(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let corner = div()
            .absolute()
            .right_0()
            .top_0()
            .size(theme.scaled(12.0))
            .border_t_2()
            .border_r_2()
            .border_color(theme.over_dim)
            .cursor(CursorStyle::ResizeUpRightDownLeft)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|app, event, window, cx| app.grab(Grip::ChatCorner, event, window, cx)),
            );
        div()
            .absolute()
            .left_0()
            .right_0()
            .top_0()
            .h(theme.bar_height)
            .cursor(CursorStyle::OpenHand)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|app, event, window, cx| app.grab(Grip::Chat, event, window, cx)),
            )
            .child(corner)
    }

    pub(super) fn grab(&mut self, grip: Grip, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let was = match grip {
            Grip::Second => Bounds { origin: self.floating.second, size: Default::default() },
            Grip::Chat | Grip::ChatCorner => self.floating.chat.unwrap_or_else(|| self.usual_chat_place()),
            Grip::Timeline | Grip::Volume | Grip::Slider { .. } | Grip::Edge { .. } => Bounds::default(),
        };
        self.held = Some(Held { grip, from: event.position, was, has_moved: false });
        if matches!(grip, Grip::Timeline | Grip::Volume | Grip::Slider { .. }) {
            self.drag_to(event.position, window, cx);
        }
        cx.notify();
    }

    /// Lies over the edge between the picture and a pane beside it. It changes the width of that pane.
    pub(super) fn edge(&self, placed: &Placed, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let setting = match placed.place.pane {
            Pane::Channels if !self.collapses_list(theme) => &LIST_WIDTH,
            Pane::Chat(_) => &CHAT_WIDTH,
            _ => return None,
        };
        let area = placed.area;
        let is_first = area.origin.x == 0.0;
        let (x, grows) = if is_first { (area.right(), 1.0) } else { (area.left(), -1.0) };
        let most = area.size.width + f32::from(self.areas.picture.get().size.width) - LEAST_PICTURE;
        let was = area;
        let edge = div()
            .absolute()
            .left(px(x - EDGE / 2.0))
            .top(px(area.origin.y))
            .w(px(EDGE))
            .h(px(area.size.height))
            .occlude()
            .cursor(CursorStyle::ResizeLeftRight)
            .hover(|edge| edge.bg(theme.current.opacity(0.25)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |app, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    if event.click_count == 2 {
                        return app.choose(setting, None, window, cx);
                    }
                    let grip = Grip::Edge { setting, grows, most };
                    app.held = Some(Held { grip, from: event.position, was, has_moved: false });
                }),
            );
        Some(edge)
    }

    /// Where a layout puts a chat over the picture, in shares of the window.
    fn usual_chat_place(&self) -> Bounds<f32> {
        let window = self.size;
        let width = (380.0 / f32::from(window.width.max(px(381.0)))).min(1.0);
        Bounds { origin: point(0.98 - width, 0.06), size: gpui::size(width, 0.6) }
    }

    /// Follows the mouse with what it holds.
    fn drag_to(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(held) = self.held else { return };
        let picture = self.areas.picture.get().size;
        let moved = position - held.from;
        let around = match held.grip {
            Grip::Chat | Grip::ChatCorner => self.size,
            Grip::Second => picture - gpui::size(picture.width * SECOND, picture.width * SECOND / ASPECT),
            _ => picture,
        };
        let by = point(moved.x / around.width.max(px(1.0)), moved.y / around.height.max(px(1.0)));
        match held.grip {
            Grip::Timeline => {
                let share = f64::from(share_along(position.x, self.areas.timeline.get()));
                self.mouse_on_timeline = Some(position.x);
                self.on_screen(|screen| {
                    if let Some((oldest, live)) = screen.range() {
                        screen.go_to(oldest + share * (live - oldest));
                    }
                });
            }
            Grip::Volume => {
                self.is_muted = false;
                self.turn_to(share_along(position.x, self.areas.volume.get()), cx);
            }
            Grip::Slider { setting, line } => {
                let Kind::Amount(_, _, [least, most, step]) = setting.kind else { return };
                let wanted = least + f64::from(share_along(position.x, line)) * (most - least);
                let wanted = ((wanted / step).round() * step).clamp(least, most);
                if wanted != self.shown_amount(setting, cx) {
                    self.choose(setting, Some(Value::Amount(wanted)), window, cx);
                }
            }
            Grip::Second => {
                let place = held.was.origin;
                self.floating.second = point((place.x + by.x).clamp(0.0, 1.0), (place.y + by.y).clamp(0.0, 1.0));
            }
            Grip::Chat => {
                let mut place = held.was;
                place.size.height = place.size.height.min(0.9);
                place.origin.x = (held.was.origin.x + by.x).clamp(0.0, 1.0 - place.size.width);
                place.origin.y = (held.was.origin.y + by.y).clamp(0.0, 1.0 - place.size.height);
                self.floating.chat = Some(place);
            }
            // The corner is at the top right, so the lower left one stays where it is.
            Grip::ChatCorner => {
                let mut place = held.was;
                let bottom = place.origin.y + place.size.height;
                place.origin.y = (place.origin.y + by.y).clamp(0.0, bottom - 0.15);
                place.size.height = bottom - place.origin.y;
                place.size.width = (place.size.width + by.x).clamp(0.12, 1.0 - place.origin.x);
                self.floating.chat = Some(place);
            }
            Grip::Edge { setting, grows, most } => {
                let Kind::Amount(_, _, [least, widest, _]) = setting.kind else { return };
                let width = held.was.size.width + f32::from(moved.x) * grows;
                let width = f64::from(width.round()).clamp(least, widest.min(f64::from(most)).max(least));
                self.setup.settings.choose(setting, Some(Value::Amount(width)));
            }
        }
        cx.notify();
    }

    pub(super) fn move_mouse(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.is_mouse_on_picture = !self.shows_page() && self.areas.picture.get().contains(&event.position);
        if self.is_mouse_on_picture {
            if self.mouse_until.is_none() {
                cx.notify();
            }
            self.show_controls();
        }
        let on_timeline = self.shows_controls() && self.areas.timeline.get().contains(&event.position);
        let place = on_timeline.then_some(event.position.x);
        if self.mouse_on_timeline != place {
            self.mouse_on_timeline = place;
            cx.notify();
        }
        let Some(held) = &mut self.held else { return };
        let moved = event.position - held.from;
        held.has_moved |= f32::from(moved.x.abs().max(moved.y.abs())) > STILL;
        if event.pressed_button != Some(MouseButton::Left) {
            self.let_go(window, cx);
        } else if held.has_moved {
            self.drag_to(event.position, window, cx);
        }
    }

    pub(super) fn release_mouse(&mut self, _: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.let_go(window, cx);
    }

    /// Drops what the mouse holds, and writes down a width that it changed.
    fn let_go(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(held) = self.held.take() else { return };
        if let Grip::Edge { setting, .. } = held.grip
            && held.has_moved
        {
            self.choose(setting, Some(Value::Amount(self.setup.settings.amount(setting))), window, cx);
        }
        if matches!(held.grip, Grip::Second) && !held.has_moved {
            self.swap_pictures(window, cx);
        }
        cx.notify();
    }

    /// Shows the last channel over the picture, or no second picture any more.
    pub(super) fn toggle_second(&mut self, cx: &mut Context<Self>) {
        let watched = self.watched();
        let others = || self.tabs.iter().enumerate().filter(|(place, _)| *place != watched).map(|(_, tab)| &tab.name);
        self.second = match self.second {
            Some(_) => None,
            None => others().find(|name| Some(*name) == self.previous.as_ref()).or_else(|| others().next()).cloned(),
        };
        if self.second.is_none() && self.tabs.len() < 2 {
            self.refuse("Only one channel", cx);
        }
    }

    fn swap_pictures(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(place) = self.tabs.iter().position(|tab| Some(&tab.name) == self.second.as_ref()) else { return };
        self.watch(place, window, cx);
    }
}

fn is_paused(tab: &Tab) -> bool {
    tab.screen.as_ref().is_some_and(|screen| screen.is_paused())
}

/// Why the picture is not as it should be.
fn note(text: SharedString, theme: &Theme) -> Div {
    let note = card_over(theme).debug_selector(|| "trouble".to_owned()).max_w_full().font_weight(FontWeight::BOLD);
    note.px(theme.scaled(16.0)).py(theme.scaled(9.0)).child(text)
}

/// What lies over the whole picture while there is none, or while the last one stays.
fn cover(notice: &Notice, theme: &Theme) -> Option<Div> {
    match notice {
        Notice::Note(_) => None,
        Notice::AdBreak(time) => {
            let cover = middle().flex_col().gap(theme.scaled(8.0)).bg(theme.void).text_color(theme.text);
            let cover = cover.debug_selector(|| "ad-break".to_owned());
            let time = div().text_color(theme.dim).child(time.clone());
            Some(cover.child(heading("Ad break", 24.0, theme)).child(time))
        }
        Notice::Ended(_) => Some(div().absolute().inset_0().bg(black().opacity(0.65))),
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext};

    use super::*;
    use crate::app::trial::Trial;

    const RAIL: &str = include_str!("../../files/layouts/rail.kdl");
    const CINEMA: &str = include_str!("../../tests/files/layouts/cinema.kdl");
    const WALL: &str = include_str!("../../tests/files/layouts/wall.kdl");

    #[gpui::test]
    fn the_second_picture_stays_on_the_first_one(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry", "heron"], cx);
        trial.cx.simulate_resize(gpui::size(px(780.0), px(900.0)));
        trial.app(|app, window, cx| app.do_now(Command::SecondPicture, window, cx));
        trial.pass(Duration::from_millis(20));
        let second = trial.cx.debug_bounds("second picture").expect("a second picture");
        trial.drag(second.center(), point(px(770.0), px(890.0)));
        for (width, height) in [(780.0, 900.0), (780.0, 400.0), (900.0, 1200.0)] {
            trial.cx.simulate_resize(gpui::size(px(width), px(height)));
            trial.pass(Duration::from_millis(20));
            let first = trial.app(|app, _, _| app.areas.picture.get());
            let second = trial.cx.debug_bounds("second picture").expect("a second picture");
            assert_eq!(first.intersect(&second), second, "in {first:?}");
        }
    }

    #[gpui::test]
    fn an_ad_break_without_a_picture_has_a_cover(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry"], cx);
        let mut covered = |trouble: Option<Notice>| {
            trial.app(|app, _, cx| {
                app.trouble = trouble;
                cx.notify();
            });
            let picture = trial.app(|app, _, _| app.areas.picture.get());
            trial.cx.debug_bounds("ad-break").is_some_and(|cover| cover == picture)
        };
        assert!(!covered(Some(Notice::Note("Ad break".into()))), "the small stream still plays");
        assert!(covered(Some(Notice::AdBreak("0:48".into()))));
        assert!(!covered(None));
    }

    #[gpui::test]
    fn the_ways_from_a_stream_that_is_over_lie_above_the_controls(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry", "heron"], cx);
        trial.cx.simulate_resize(gpui::size(px(800.0), px(400.0)));
        trial.pass(Duration::from_millis(20));
        trial.app(|app, _, cx| {
            app.trouble = Some(Notice::Ended("Ferry ended the stream".into()));
            app.show_controls();
            cx.notify();
        });
        let way = trial.cx.debug_bounds("close-tab").expect("a way");
        let both = way.intersect(&trial.cx.debug_bounds("mute").expect("a control"));
        assert!(!both.is_empty(), "there is room for both");
        trial.cx.simulate_click(both.center(), Modifiers::default());
        assert_eq!(trial.app(|app, _, _| app.tabs.len()), 1);
    }

    #[gpui::test]
    fn cards_lie_above_a_chat_over_the_picture(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry"], cx);
        trial.app(|app, window, cx| app.do_now(Command::Fullscreen, window, cx));
        trial.cx.simulate_resize(gpui::size(px(640.0), px(770.0)));
        trial.pass(Duration::from_millis(20));
        trial.app(|app, window, cx| {
            app.trouble = Some(Notice::Ended("Ferry ended the stream".into()));
            app.do_now(Command::Record, window, cx);
        });
        // The chat is 380 pixels wide there, and 2 % away from the edge.
        let chat = px(640.0 * 0.98 - 380.0);
        let (card, way) = (trial.cx.debug_bounds("corner"), trial.cx.debug_bounds("go-to-channel"));
        let (card, way) = (card.expect("a card"), way.expect("a way"));
        assert!(card.right() > chat && way.right() > chat + px(8.0), "{card:?} and {way:?} have room beside the chat");
        trial.cx.simulate_click(point(way.right() - px(4.0), way.center().y), Modifiers::default());
        assert!(trial.app(|app, _, _| app.mode == crate::app::Mode::Picking));
    }

    #[gpui::test]
    fn the_ways_from_a_stream_that_is_over_fit_into_a_low_picture(cx: &mut TestAppContext) {
        const LONG: &str = "averyveryverylongloginxyz";
        let mut cut = Vec::new();
        for (layout, text) in [("rail", RAIL), ("cinema", CINEMA), ("wall", WALL)] {
            let mut trial = Trial::start("keys.preset \"vim\"", &[LONG, "ferry", "heron"], cx);
            trial.lay_out(text);
            for (width, height) in
                [(1280.0, 800.0), (960.0, 540.0), (640.0, 385.0), (400.0, 640.0), (1280.0, 320.0), (480.0, 300.0)]
            {
                trial.cx.simulate_resize(gpui::size(px(width), px(height)));
                trial.pass(Duration::from_millis(20));
                for name in ["Ferry", LONG] {
                    trial.app(|app, _, cx| {
                        app.trouble = Some(Notice::Ended(format!("{name} ended the stream").into()));
                        cx.notify();
                    });
                    let mut bounds = |part| trial.cx.debug_bounds(part).unwrap_or_else(|| panic!("no {part}"));
                    let (card, room, last) = (bounds("box"), bounds("ended"), bounds("close-tab"));
                    // Without a part for small windows, a layout can leave next to nothing for a picture.
                    if room.size.height < px(60.0) {
                        continue;
                    }
                    if card.top() <= room.top() || card.bottom() >= room.bottom() || last.bottom() >= card.bottom() {
                        cut.push(format!("{layout}, {width} x {height}, {name}: {last:?} in {card:?} in {room:?}"));
                    }
                }
            }
        }
        assert!(cut.is_empty(), "{cut:#?}");
    }

    #[gpui::test]
    fn what_stands_in_the_corner_of_the_picture_covers_nothing_there(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry", "heron"], cx);
        trial.app(|app, window, cx| app.do_now(Command::Fullscreen, window, cx));
        for (width, height) in [(1280.0, 800.0), (640.0, 770.0), (640.0, 385.0)] {
            trial.cx.simulate_resize(gpui::size(px(width), px(height)));
            trial.pass(Duration::from_millis(20));
            for shows_stats in [false, true] {
                trial.app(|app, _, cx| {
                    app.trouble = Some(Notice::Note("Ad break, lower quality".into()));
                    app.tabs[1].mentions = 1;
                    app.shows_stats = shows_stats;
                    (app.brief_until, app.names_until) = (None, None);
                    cx.notify();
                });
                let parts = ["trouble", "nudge", "stats"].into_iter().take(if shows_stats { 3 } else { 2 });
                let parts = parts.map(|part| trial.cx.debug_bounds(part).unwrap_or_else(|| panic!("no {part}")));
                let parts: Vec<_> = parts.collect();
                assert!(parts.is_sorted_by(|above, below| above.bottom() <= below.top()), "{width}: {parts:?}");
                assert!(parts[parts.len() - 1].bottom() < px(height), "{width}: {parts:?}");
            }
        }
    }

    #[gpui::test]
    fn the_mouse_reaches_the_picture_through_the_stats(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry"], cx);
        trial.app(|app, window, cx| app.do_now(Command::Stats, window, cx));
        let stats = trial.cx.debug_bounds("stats").expect("the stats").center();
        let volume = trial.app(|app, _, _| app.volume);
        trial.cx.simulate_event(gpui::ScrollEvent {
            position: stats,
            delta: gpui::ScrollDelta::Lines(point(0.0, -1.0)),
            ..Default::default()
        });
        assert!(trial.app(|app, _, _| app.volume) < volume);
        trial.cx.simulate_event(gpui::MouseDownEvent { position: stats, click_count: 2, ..Default::default() });
        trial.pass(Duration::from_millis(20));
        assert!(trial.app(|app, _, _| app.is_fullscreen));
    }

    #[gpui::test]
    fn the_stats_fit_into_a_small_picture(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry"], cx);
        trial.app(|app, window, cx| app.do_now(Command::Stats, window, cx));
        for width in [1000.0, 600.0, 340.0, 260.0] {
            trial.cx.simulate_resize(gpui::size(px(width), px(500.0)));
            trial.pass(Duration::from_millis(20));
            let picture = trial.app(|app, _, _| app.areas.picture.get());
            let stats = trial.cx.debug_bounds("stats").expect("the stats");
            assert!(stats.right() <= picture.right(), "{stats:?} in {picture:?}");
        }
    }

    #[gpui::test]
    fn the_card_about_a_recording_fits_into_a_small_picture(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry"], cx);
        trial.app(|app, window, cx| {
            app.do_now(Command::Record, window, cx);
            app.desk.room = Some(recorder::Room { used: 1, free: 2, left: 3 });
        });
        for (width, height) in [(1000.0, 700.0), (640.0, 385.0)] {
            trial.cx.simulate_resize(gpui::size(px(width), px(height)));
            // The card knows from the last frame how low the picture is.
            (0..2).for_each(|_| trial.pass(Duration::from_millis(20)));
            let picture = trial.app(|app, _, _| app.areas.picture.get());
            let card = trial.cx.debug_bounds("corner").expect("a card");
            assert!(px(0.0) < card.left() && card.right() < px(width), "{card:?} in {picture:?}");
            assert!(picture.top() < card.top() && card.bottom() < picture.bottom(), "{card:?} in {picture:?}");
        }
    }

    #[gpui::test]
    fn cards_have_more_room_than_one_picture_of_a_wall(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry", "heron", "harbor"], cx);
        trial.lay_out(WALL);
        trial.app(|app, window, cx| {
            app.do_now(Command::Record, window, cx);
            app.do_now(Command::Stats, window, cx);
            app.desk.room = Some(recorder::Room { used: 1, free: 2, left: 3 });
        });
        trial.cx.simulate_resize(gpui::size(px(640.0), px(385.0)));
        trial.pass(Duration::from_millis(20));
        let picture = trial.app(|app, _, _| app.areas.picture.get());
        assert!(picture.size.height < px(120.0), "{picture:?}");
        for card in ["corner", "stats"] {
            let card = trial.cx.debug_bounds(card).expect("a card");
            assert!(px(0.0) < card.left() && card.right() < px(300.0) && card.bottom() < px(385.0), "{card:?}");
        }
    }

    #[gpui::test]
    fn a_recording_goes_on_when_the_desktop_ends_the_player(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &[], cx);
        let app = trial.app(|app, window, cx| {
            app.record("ferry", cx).expect("a recording");
            app.press_media_key(&MediaControlEvent::Quit, window, cx);
            cx.entity()
        });
        assert!(app.read_with(&trial.cx, |app, _| !app.has_window && app.desk.records("ferry")));
    }
}
