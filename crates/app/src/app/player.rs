//! What lies over the picture: controls, the rewind bar, a second picture and a chat that can be moved.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use futures::StreamExt;
use gpui::{
    AnyElement, Bounds, Context, CursorStyle, Div, FontWeight, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Window, black, canvas, div, point, px, relative,
};

use souvlaki::MediaControlEvent;

use super::elements::{bar, bars, dot, face, heading, key, name, raised};
use super::labels::{Clickable, Target, clickable};
use super::panes::{button, screen};
use super::{App, Tab};
use crate::info::duration;
use crate::keys::Command;
use crate::layout::Pane;
use crate::layout::arrangement::ASPECT;
use crate::look::Look;
use crate::media::{MediaKeys, Showing};
use crate::moment::Moment;
use crate::segment::Trouble;
use crate::settings::{LIMIT, LOUDNESS, MEDIA_KEYS};

/// How long the controls stay after the mouse has moved.
const CONTROLS: Duration = Duration::from_millis(2500);

/// How long a picture may be missing before the viewer is told why.
const PATIENCE: Duration = Duration::from_secs(4);

/// How long an alert and the panel of a new recording stay.
pub const CARD: Duration = Duration::from_secs(8);

/// The height of the controls.
const CONTROLS_HEIGHT: Pixels = px(48.0);

/// The bars of the graph on the timeline.
const STRETCHES: usize = 180;

/// The width of a picture below which the controls keep only what matters most.
const NARROW: f32 = 760.0;

/// The width of the second picture, as a share of the large one.
const SECOND: f32 = 0.28;

/// Pixels that the mouse has to move before a click counts as dragging.
const STILL: f32 = 4.0;

/// Where something was drawn last. The mouse needs to know.
pub type Area = Rc<Cell<Bounds<Pixels>>>;

/// Where the parts were drawn that the mouse can grab.
#[derive(Default)]
pub struct Areas {
    /// What can be clicked, for the labels.
    pub clickable: Clickable,
    pub picture: Area,
    timeline: Area,
    volume: Area,
}

/// What the mouse holds.
#[derive(Clone, Copy, PartialEq)]
enum Grip {
    Timeline,
    Volume,
    /// The second picture.
    Second,
    /// The chat over the picture.
    Chat,
    /// The corner of that chat.
    ChatCorner,
}

/// Something that the mouse holds, since where, and where that thing was then.
#[derive(Clone, Copy)]
pub struct Held {
    grip: Grip,
    from: Point<Pixels>,
    was: Bounds<f32>,
    has_moved: bool,
}

/// What floats over the picture, in shares of its size.
pub struct Floating {
    second: Point<f32>,
    /// The place of chat in shares of the window, once somebody has moved it.
    pub chat: Option<Bounds<f32>>,
}

impl Default for Floating {
    fn default() -> Self {
        Self { second: point(1.0 - SECOND - 0.02, 0.04), chat: None }
    }
}

/// Why there is no new picture, or a worse one.
#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    /// It in a few words.
    pub text: SharedString,
    /// Whether the stream is over.
    pub is_over: bool,
}

/// Remembers where its parent was drawn.
pub fn remember(area: &Area) -> impl IntoElement + use<> {
    let area = area.clone();
    canvas(move |bounds, _, _| area.set(bounds), |_, (), _, _| ()).absolute().inset_0()
}

/// How far `position` is along `area`, from 0 to 1.
pub fn share_along(position: Pixels, area: &Area) -> f32 {
    let bounds = area.get();
    ((position - bounds.left()) / bounds.size.width.max(px(1.0))).clamp(0.0, 1.0)
}

/// A line with a filled part, which the mouse can drag.
fn slider(share: f32, area: &Area, look: &Look) -> Div {
    let line = |color| div().absolute().left_0().top(px(8.0)).h(px(4.0)).bg(color);
    div()
        .relative()
        .h(px(20.0))
        .cursor_pointer()
        .child(line(look.over_dim.opacity(0.4)).w_full())
        .child(line(look.over_text).w(relative(share)))
        .child(div().absolute().left(relative(share)).ml(px(-5.0)).top(px(5.0)).size(px(10.0)).bg(look.over_text))
        .child(remember(area))
}

impl App {
    /// Whether the controls show.
    pub(super) fn shows_controls(&self) -> bool {
        let has_tabs = !self.tabs.is_empty();
        has_tabs
            && (self.mouse_until.is_some()
                || self.held.is_some()
                || self.tabs.get(self.watched()).is_some_and(is_paused))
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
        let Some(tab) = self.tabs.get(self.watched()) else { return };
        let is_paused = is_paused(tab);
        match event {
            MediaControlEvent::Toggle => self.do_now(Command::Pause, window, cx),
            MediaControlEvent::Play if is_paused => self.do_now(Command::Pause, window, cx),
            MediaControlEvent::Pause | MediaControlEvent::Stop if !is_paused => self.do_now(Command::Pause, window, cx),
            MediaControlEvent::Next => self.do_now(Command::NextChannel, window, cx),
            MediaControlEvent::Previous => self.do_now(Command::PreviousChannel, window, cx),
            MediaControlEvent::Raise => window.activate_window(),
            MediaControlEvent::Quit => cx.quit(),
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
        let showing = Showing { channel: tab.name.to_string(), title, is_paused: is_paused(tab) };
        if let Some(keys) = &mut self.media_keys {
            keys.tell(showing);
        }
    }

    /// What lies over the watched picture.
    pub(super) fn over_picture(&self, look: &Look, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut parts = vec![remember(&self.areas.picture).into_any_element()];
        if let Some(second) = self.second_picture(look, cx) {
            parts.push(second.into_any_element());
        }
        if self.shows_stats {
            parts.push(self.stats(look).into_any_element());
        }
        if let Some(notice) = &self.trouble {
            parts.push(self.trouble_note(notice, look, cx));
        }
        if let Some(card) = self.corner_card(look, cx) {
            let is_at_left = self.layout().has_chat_over_picture(self.is_tall());
            let corner = div().absolute().w(px(400.0)).max_w_full().child(card);
            let corner =
                if is_at_left { corner.top(px(44.0)).left(px(16.0)) } else { corner.top(px(16.0)).right(px(16.0)) };
            parts.push(corner.into_any_element());
        }
        parts
    }

    /// The latest alert, or what a new recording takes.
    /// The numbers behind the picture.
    fn stats(&self, look: &Look) -> Div {
        let mut lines = Vec::new();
        if let Some(screen) = self.tabs.get(self.watched()).and_then(|tab| tab.screen.as_ref()) {
            let punctuality = screen.punctuality();
            lines.extend(screen.facts());
            lines.push(("Late pictures".to_owned(), format!("{} of {}", punctuality.late, punctuality.due)));
            lines.push(("Behind live".to_owned(), format!("{:.1} s", screen.behind())));
        }
        lines.push(("Refresh".to_owned(), format!("{:.1} Hz", 1.0 / self.refresh.seconds)));
        if let Some(change) = self.measurements.changes.last().and_then(|change| change.picture) {
            lines.push(("Last change".to_owned(), format!("{change:.0} ms")));
        }
        let rows = lines.into_iter().map(|(name, value)| {
            div().flex().gap(px(16.0)).child(div().w(px(100.0)).text_color(look.over_dim).child(name)).child(value)
        });
        let stats = div().absolute().left(px(16.0)).top(px(16.0)).px(px(16.0)).py(px(12.0)).rounded(look.radius);
        stats.bg(look.over).text_color(look.over_text).children(rows)
    }

    fn corner_card(&self, look: &Look, cx: &mut Context<Self>) -> Option<AnyElement> {
        let card = || div().bg(look.over).text_color(look.over_text).text_size(look.size).line_height(look.line_height);
        if let Some((alert, _)) = &self.shown_alert {
            let info = alert.channel.as_ref().and_then(|channel| self.known.get(channel.as_ref()));
            let face = info.map(|info| face(Some(info), &info.name, px(46.0), look, cx));
            let text = div()
                .flex_1()
                .min_w_0()
                .child(name(alert.title.clone(), look).truncate())
                .child(div().truncate().text_color(look.over_dim).child(alert.text.clone()));
            let row = card().flex().items_center().gap(px(14.0)).px(px(16.0)).py(px(14.0));
            let row = row.border_l(px(3.0)).border_color(look.alert).children(face).child(text);
            return Some(button("alert", row, Command::LatestAlert, cx).into_any_element());
        }
        let (channel, _) = self.recorded_lately.as_ref()?;
        let figures = self.desk.figures(channel)?;
        let gigabytes = |bytes: f64| format!("{:.1} GB", bytes / 1e9);
        let mut rows = vec![
            ("So far", format!("{}, {}", duration(figures.seconds), super::library_page::size(figures.bytes as u64))),
            ("Per hour", gigabytes(figures.rate * 3600.0)),
        ];
        rows.extend(figures.likely.map(|likely| ("Likely total", gigabytes(likely))));
        let room = self.desk.room;
        rows.extend(room.map(|room| ("Room", gigabytes(room.left as f64))));
        let rows = rows.into_iter().map(|(fact, value)| {
            div().flex().gap(px(16.0)).child(div().w(px(80.0)).text_color(look.over_dim).child(fact)).child(value)
        });
        let limit = self.setup.settings.amount(&LIMIT) * 1e9;
        let title = heading(format!("Recording {channel}"), 16.0, look);
        let panel = card().px(px(18.0)).py(px(15.0));
        let panel = panel
            .child(div().flex().items_center().gap(px(9.0)).child(dot(look)).child(title))
            .child(div().mt(px(9.0)).mb(px(11.0)).flex().flex_col().gap(px(3.0)).children(rows))
            .children(room.map(|room| bar((room.used as f64 / limit) as f32, look)));
        Some(panel.into_any_element())
    }

    fn trouble_note(&self, notice: &Notice, look: &Look, cx: &mut Context<Self>) -> AnyElement {
        if !notice.is_over {
            let note = div().absolute().left_0().top_0().max_w_full().px(px(16.0)).py(px(9.0)).bg(look.over);
            let note = note.text_color(look.over_text).text_size(look.size).line_height(look.line_height);
            return note.font_weight(FontWeight::BOLD).child(notice.text.clone()).into_any_element();
        }
        let mut ways = vec![("ended-pick", Command::PickChannel)];
        if self.tabs.len() > 1 {
            ways.insert(0, ("ended-next", Command::NextChannel));
        }
        ways.push(("ended-close", Command::CloseChannel));
        let ways = ways.into_iter().map(|(id, does)| {
            let way = div().flex().items_center().gap(px(12.0)).px(px(8.0)).py(px(3.0)).rounded(look.radius);
            let way = way.child(key(self.key_of(&does), look)).child(does.does());
            button(id, way, does, cx).hover(|way| way.bg(look.picked))
        });
        let ways = div().mt(px(12.0)).ml(px(-8.0)).children(ways.collect::<Vec<_>>());
        let ended = raised(look).w(px(400.0)).max_w(relative(0.94)).px(px(28.0)).py(px(24.0));
        let ended = ended.child(heading(notice.text.clone(), 24.0, look)).child(ways);
        let shade = div().absolute().inset_0().bg(black().opacity(0.65)).flex().items_center().justify_center();
        shade.child(ended).into_any_element()
    }

    /// Why there is no new picture, or a worse one.
    pub(super) fn find_trouble(&self) -> Option<Notice> {
        let tab = self.tabs.get(self.watched())?;
        let is_offline = tab.info.as_ref().is_some_and(|info| info.since.is_none()) && tab.replay.is_none();
        let notice = |text: String, is_over| Some(Notice { text: text.into(), is_over });
        let Some(screen) = &tab.screen else {
            return match is_offline {
                true => notice(format!("{} is offline", tab.title()), true),
                false if self.since.elapsed() > PATIENCE => notice(format!("Waiting for {}", tab.title()), false),
                false => None,
            };
        };
        match screen.trouble()? {
            Trouble::Lost(since) if !is_offline => {
                let lost = since.elapsed();
                if lost < PATIENCE {
                    return None;
                }
                notice(format!("No connection for {}", duration(lost.as_secs_f64())), false)
            }
            // What is saved still plays.
            Trouble::Over | Trouble::Lost(_) => notice(format!("{} ended the stream", tab.title()), screen.is_live()),
            Trouble::SmallCopy => notice("Ad break, smaller picture".to_owned(), false),
            Trouble::NoCopy => notice("Ad break".to_owned(), false),
        }
    }

    /// Whether the picture is not the newest one, so that the timeline shows.
    pub(super) fn is_away(&self) -> bool {
        let screen = self.tabs.get(self.watched()).and_then(|tab| tab.screen.as_ref());
        !self.shows_page() && screen.is_some_and(|screen| screen.is_saved() || screen.is_paused() || !screen.is_live())
    }

    /// The buttons along the lower side of the picture, below the part of the stream that can be played.
    pub(super) fn controls(&self, has_timeline: bool, look: &Look, cx: &mut Context<Self>) -> Div {
        let tab = &self.tabs[self.watched()];
        let screen = tab.screen.as_ref();
        let is_paused = is_paused(tab);
        let is_narrow = f32::from(self.areas.picture.get().size.width) < NARROW;
        let mut control = |id: &'static str, text: SharedString, does: Command, is_on: bool| {
            let part = div().relative().h_full().flex().flex_none().items_center();
            let part = part.child(clickable(&self.areas.clickable, Target::Command(does.clone()))).child(text);
            let color = if is_on { look.recording } else { look.over_text };
            button(id, part, does, cx).text_color(color).hover(|part| part.text_color(look.over_dim))
        };
        let pause = control("pause", if is_paused { "Play" } else { "Pause" }.into(), Command::Pause, false);
        let place = match screen {
            Some(screen) if screen.is_saved() => screen.place().unwrap_or_default().into(),
            Some(screen) if screen.is_live() => "Live".into(),
            Some(screen) => format!("{} behind", duration(screen.behind())).into(),
            None => SharedString::default(),
        };
        let is_live = tab.replay.is_none() && screen.is_some_and(|screen| screen.is_live());
        let live = control("live", place, Command::Live, is_live);
        let mute = control("mute", if self.is_muted { "Muted" } else { "Sound" }.into(), Command::Mute, false);
        let mut right = Vec::new();
        if tab.replay.is_none() {
            let is_recorded = self.desk.records(&tab.name);
            let text = if is_recorded { "Stop" } else { "Record" };
            right.push(control("record", text.into(), Command::Record, is_recorded));
        }
        right.push(control("clip", "Clip".into(), Command::Clip, false));
        if !is_narrow {
            right.push(control("stats", "Stats".into(), Command::Stats, false));
            right.push(control("chat", "Chat".into(), Command::Chat, false));
        }
        right.push(control("fullscreen", "Fullscreen".into(), Command::Fullscreen, false));
        let quality =
            screen.filter(|_| !is_narrow).map(|screen| div().text_color(look.over_dim).child(screen.quality()));
        let loud = if self.is_muted { 0.0 } else { self.volume };
        let volume = slider(loud, &self.areas.volume, look)
            .w(px(90.0))
            .on_mouse_down(MouseButton::Left, cx.listener(|app, event, _, cx| app.grab(Grip::Volume, event, cx)));
        let row = div()
            .h(CONTROLS_HEIGHT)
            .px(px(18.0))
            .flex()
            .items_center()
            .gap(px(20.0))
            .child(pause)
            .child(live)
            .child(mute)
            .child(volume)
            .child(div().flex_1())
            .children(quality)
            .children(right);
        let above = match (has_timeline, self.is_away()) {
            (true, _) => None,
            (false, true) => Some(self.timeline(look, true, cx)),
            (false, false) => Some(self.seek_bar(look, cx).mx(px(18.0)).mt(px(6.0))),
        };
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .bg(look.over)
            .text_color(look.over_text)
            .text_size(look.size)
            .line_height(look.line_height)
            .children(above)
            .child(row)
    }

    /// The timeline over a picture without controls.
    pub(super) fn timeline_over(&self, look: &Look, cx: &mut Context<Self>) -> Div {
        div().absolute().left_0().right_0().bottom_0().bg(look.over).child(self.timeline(look, true, cx))
    }

    /// The part of the stream that can be played, as a thin line.
    fn seek_bar(&self, look: &Look, cx: &mut Context<Self>) -> Div {
        slider(self.share_of_now().unwrap_or(1.0), &self.areas.timeline, look)
            .children(self.hovered_moment(look))
            .on_mouse_down(MouseButton::Left, cx.listener(|app, event, _, cx| app.grab(Grip::Timeline, event, cx)))
    }

    /// How far the picture is into what can be played, from 0 to 1.
    fn share_of_now(&self) -> Option<f32> {
        let screen = self.tabs.get(self.watched())?.screen.as_ref()?;
        let (oldest, live) = screen.range()?;
        Some(((screen.moment() - oldest) / (live - oldest).max(1.0)).clamp(0.0, 1.0) as f32)
    }

    /// The time under the mouse on the timeline.
    fn hovered_moment(&self, look: &Look) -> Option<Div> {
        let tab = self.tabs.get(self.watched())?;
        let (oldest, live) = tab.screen.as_ref()?.range()?;
        let share = share_along(self.mouse_on_timeline?, &self.areas.timeline);
        let text = match tab.replay {
            Some(_) => duration(f64::from(share) * (live - oldest)),
            None => format!("-{}", duration(f64::from(1.0 - share) * (live - oldest))).into(),
        };
        let label = div().absolute().left(relative(share)).top(px(-24.0)).ml(px(-20.0));
        Some(label.px(px(6.0)).bg(look.raised).text_color(look.text).child(text))
    }

    /// What can be played: how fast chat was, the marks, the stretch that is picked, and where the picture is.
    pub(super) fn timeline(&self, look: &Look, is_over: bool, cx: &mut Context<Self>) -> Div {
        let area = div().relative().w_full().h(px(128.0)).text_size(look.size).line_height(look.line_height);
        let Some(tab) = self.tabs.get(self.watched()) else { return area };
        let Some(screen) = &tab.screen else { return area };
        let Some((oldest, live)) = screen.range() else { return area };
        let (text, dim) = if is_over { (look.over_text, look.over_dim) } else { (look.text, look.dim) };
        let length = (live - oldest).max(1.0);
        let place = |moment: Moment| ((moment - oldest) / length).clamp(0.0, 1.0) as f32;
        let now = place(screen.moment());
        let counts = tab.pace.over(oldest.0 / 1000..live.0 / 1000, STRETCHES);
        let most = counts.iter().copied().fold(1.0, f32::max);
        let graph = bars(counts.into_iter().map(|count| count / most).collect(), dim);
        let label = |share: f32, text: SharedString| {
            let anchor = div().absolute().left(relative(share)).w(px(0.0)).flex().justify_center();
            anchor.child(div().flex_none().whitespace_nowrap().child(text))
        };
        let clip = self.picked_from.map(|from| {
            let (start, end) = (place(from).min(now), place(from).max(now));
            let clip = div().absolute().top(px(-6.0)).bottom(px(-4.0)).left(relative(start));
            clip.w(relative(end - start)).min_w(px(3.0)).bg(look.alert)
        });
        let marks = tab.marks.iter().filter(|(_, moment)| **moment >= oldest).map(|(letter, moment)| {
            let sign = div().flex_none().px(px(5.0)).font(look.code_font.clone()).font_weight(FontWeight::BOLD);
            let sign = sign.text_size(px(11.5)).line_height(px(16.0)).bg(look.alert).text_color(look.panel);
            let sign = sign.child(letter.to_string());
            let anchor = div().absolute().left(relative(place(*moment))).top(px(-26.0)).w(px(0.0));
            anchor.flex().justify_center().child(sign)
        });
        let is_saved = screen.is_saved();
        let where_text = match self.picked_from {
            Some(from) => format!("clip of {:.0} s", (screen.moment() - from).abs()).into(),
            None if is_saved => duration(screen.moment() - oldest),
            None if screen.is_live() => "live".into(),
            None => format!("{} ago", duration(screen.behind())).into(),
        };
        let step = if length > 3.0 * 3600.0 {
            3600.0
        } else if length > 1500.0 {
            600.0
        } else {
            120.0
        };
        let ticks = (1..).map(|count| f64::from(count) * step).take_while(|time| *time < length * 0.94);
        let ticks = ticks.map(|time| {
            let share = (if is_saved { time / length } else { 1.0 - time / length }) as f32;
            let text = if is_saved { duration(time) } else { format!("{:.0} min", time / 60.0).into() };
            label(share, text).bottom(px(-23.0))
        });
        let end: SharedString = if is_saved { duration(length) } else { "live".into() };
        let end = div().absolute().right_0().bottom(px(-23.0)).child(end);
        let small_text = div().absolute().inset_0().text_size(px(11.5)).text_color(dim).children(ticks).child(end);
        let line = div().absolute().left(relative(now)).top(px(-10.0)).bottom(px(-4.0)).w(px(2.0)).bg(text);
        let body = div()
            .absolute()
            .left(px(20.0))
            .right(px(20.0))
            .top(px(34.0))
            .bottom(px(26.0))
            .cursor_pointer()
            .children(clip)
            .child(div().absolute().inset_0().child(graph))
            .children(marks.collect::<Vec<_>>())
            .child(small_text)
            .child(line)
            .child(label(now.clamp(0.04, 0.96), where_text).top(px(-31.0)).font_weight(FontWeight::SEMIBOLD))
            .children(self.hovered_moment(look))
            .child(remember(&self.areas.timeline))
            .on_mouse_down(MouseButton::Left, cx.listener(|app, event, _, cx| app.grab(Grip::Timeline, event, cx)));
        area.text_color(text).child(body)
    }

    /// The name of the channel on a picture that stays while chat changes.
    pub(super) fn pinned_label(&self, look: &Look) -> Option<Div> {
        let is_free = self.is_away() || self.shows_controls();
        let role = self.pinned.as_ref().map(|_| "pinned");
        let role = role.or_else(|| self.has_second_pane().then_some("sound").filter(|_| self.second.is_some()));
        role.filter(|_| !is_free).map(|role| self.label_over(self.watched(), Some(role), look))
    }

    /// Whether the layout has a place for a second picture.
    fn has_second_pane(&self) -> bool {
        let panes = self.layout().panes(self.is_tall(), true);
        panes.iter().any(|place| place.contains(&|pane| *pane == Pane::Second))
    }

    /// The second picture, where the layout has a place for it. A click brings it to the front.
    pub(super) fn second_pane(&self, area: Div, look: &Look, cx: &mut Context<Self>) -> Stateful<Div> {
        let area = area.id("second-pane").bg(black());
        let Some(index) = self.tabs.iter().position(|tab| Some(&tab.name) == self.second.as_ref()) else { return area };
        area.cursor_pointer()
            .occlude()
            .child(screen(self.tabs[index].picture.clone()).size_full())
            .child(self.label_over(index, None, look))
            .on_click(cx.listener(|app, _, window, cx| app.swap_pictures(window, cx)))
    }

    /// The channel that shows small over the picture, where the layout has no place for it.
    fn second_picture(&self, look: &Look, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let index = self.tabs.iter().position(|tab| Some(&tab.name) == self.second.as_ref())?;
        if self.has_second_pane() || self.layout().shows_wall() {
            return None;
        }
        let place = self.floating.second;
        let picture = div()
            .id("second-picture")
            .absolute()
            .left(relative(place.x))
            .top(relative(place.y))
            .w(relative(SECOND))
            .aspect_ratio(ASPECT)
            .bg(black())
            .cursor(CursorStyle::OpenHand)
            .child(screen(self.tabs[index].picture.clone()).size_full())
            .child(self.label_over(index, None, look))
            .on_mouse_down(MouseButton::Left, cx.listener(|app, event, _, cx| app.grab(Grip::Second, event, cx)));
        Some(picture)
    }

    /// Lies over the head of a chat over the picture. It moves the chat, and its corner makes it larger.
    pub(super) fn handle(&self, look: &Look, cx: &mut Context<Self>) -> Div {
        let corner = div()
            .absolute()
            .right_0()
            .top_0()
            .size(px(12.0))
            .border_t_2()
            .border_r_2()
            .border_color(look.over_dim)
            .cursor(CursorStyle::ResizeUpRightDownLeft)
            .on_mouse_down(MouseButton::Left, cx.listener(|app, event, _, cx| app.grab(Grip::ChatCorner, event, cx)));
        div()
            .absolute()
            .left_0()
            .right_0()
            .top_0()
            .h(look.bar_height)
            .cursor(CursorStyle::OpenHand)
            .on_mouse_down(MouseButton::Left, cx.listener(|app, event, _, cx| app.grab(Grip::Chat, event, cx)))
            .child(corner)
    }

    fn grab(&mut self, grip: Grip, event: &MouseDownEvent, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let was = match grip {
            Grip::Second => Bounds { origin: self.floating.second, size: Default::default() },
            Grip::Chat | Grip::ChatCorner => self.floating.chat.unwrap_or_else(|| self.usual_chat_place()),
            Grip::Timeline | Grip::Volume => Bounds::default(),
        };
        self.held = Some(Held { grip, from: event.position, was, has_moved: false });
        if matches!(grip, Grip::Timeline | Grip::Volume) {
            self.drag_to(event.position, cx);
        }
        cx.notify();
    }

    /// Where a layout puts a chat over the picture, in shares of the window.
    fn usual_chat_place(&self) -> Bounds<f32> {
        let window = self.size;
        let width = (380.0 / f32::from(window.width.max(px(381.0)))).min(1.0);
        Bounds { origin: point(0.98 - width, 0.06), size: gpui::size(width, 0.6) }
    }

    /// Follows the mouse with what it holds.
    fn drag_to(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(held) = self.held else { return };
        let picture = self.areas.picture.get().size;
        let moved = position - held.from;
        let around = if matches!(held.grip, Grip::Chat | Grip::ChatCorner) { self.size } else { picture };
        let by = point(moved.x / around.width.max(px(1.0)), moved.y / around.height.max(px(1.0)));
        match held.grip {
            Grip::Timeline => {
                let share = f64::from(share_along(position.x, &self.areas.timeline));
                self.mouse_on_timeline = Some(position.x);
                self.on_screen(|screen| {
                    if let Some((oldest, live)) = screen.range() {
                        screen.go_to(oldest + share * (live - oldest));
                    }
                });
            }
            Grip::Volume => {
                self.is_muted = false;
                self.turn_to(share_along(position.x, &self.areas.volume), cx);
            }
            Grip::Second => {
                let place = held.was.origin;
                self.floating.second =
                    point((place.x + by.x).clamp(0.0, 1.0 - SECOND), (place.y + by.y).clamp(0.0, 0.95));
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
        }
        cx.notify();
    }

    pub(super) fn move_mouse(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.is_mouse_on_picture = self.areas.picture.get().contains(&event.position);
        if self.is_mouse_on_picture {
            if self.mouse_until.is_none() {
                cx.notify();
            }
            self.mouse_until = Some(Instant::now() + CONTROLS);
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
            self.held = None;
        } else if held.has_moved {
            self.drag_to(event.position, cx);
        }
    }

    pub(super) fn release_mouse(&mut self, _: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(held) = self.held.take() else { return };
        if held.grip == Grip::Second && !held.has_moved {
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
            self.say("Open another channel first", cx);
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
