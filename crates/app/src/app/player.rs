//! What lies over the picture: controls, the rewind bar, a second picture and a chat that can be moved.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use futures::StreamExt;
use gpui::{
    AnyElement, Bounds, Context, CursorStyle, Div, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, SharedString, Stateful, StatefulInteractiveElement,
    Styled, Window, canvas, div, point, px, relative,
};

use souvlaki::MediaControlEvent;

use super::labels::{Clickable, Target, clickable};
use super::panes::screen;
use super::{App, Tab};
use crate::icons::icon;
use crate::info::duration;
use crate::keys::Command;
use crate::look::Look;
use crate::media::{MediaKeys, Showing};
use crate::moment::Moment;
use crate::segment::Trouble;
use crate::settings::{LOUDNESS, MEDIA_KEYS};

/// How long the controls stay after the mouse has moved.
const CONTROLS: Duration = Duration::from_millis(2500);

/// How long a picture may be missing before the viewer is told why.
const PATIENCE: Duration = Duration::from_secs(4);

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
    /// The place of chat, once somebody has moved it.
    pub chat: Option<Bounds<f32>>,
}

impl Default for Floating {
    fn default() -> Self {
        Self { second: point(1.0 - SECOND - 0.02, 0.04), chat: None }
    }
}

/// Remembers where its parent was drawn.
pub fn remember(area: &Area) -> impl IntoElement + use<> {
    let area = area.clone();
    canvas(move |bounds, _, _| area.set(bounds), |_, (), _, _| ()).absolute().inset_0()
}

/// How far `position` is along `area`, from 0 to 1.
fn share_along(position: Pixels, area: &Area) -> f32 {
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

/// A note over the picture: a few words, and what follows from them.
fn trouble_note((title, text): &(String, String), look: &Look) -> Div {
    let note = div()
        .max_w_full()
        .px_3()
        .py_1()
        .bg(look.over)
        .text_color(look.over_text)
        .text_size(look.size)
        .child(div().font(look.name_font.clone()).child(title.clone()))
        .child(div().text_color(look.over_dim).child(text.clone()));
    div().absolute().left_2().right_2().top_2().flex().justify_center().child(note)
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
        parts.extend(self.trouble.as_ref().map(|trouble| trouble_note(trouble, look).into_any_element()));
        parts
    }

    /// Why there is no new picture, or a worse one, and what the viewer can do.
    pub(super) fn find_trouble(&self) -> Option<(String, String)> {
        let tab = self.tabs.get(self.watched())?;
        let is_offline = tab.info.as_ref().is_some_and(|info| info.since.is_none());
        let back = self.key_of(&Command::Back);
        let others = self.key_of(&Command::PickChannel);
        let Some(screen) = &tab.screen else {
            let (title, text) = if is_offline {
                (format!("{} is offline", tab.name), format!("The picture comes by itself. {others} goes elsewhere."))
            } else {
                (format!("Waiting for {}", tab.name), "The app tries again by itself.".to_owned())
            };
            return (is_offline || self.since.elapsed() > PATIENCE).then_some((title, text));
        };
        let saved = format!("{back} goes back in what is saved.");
        let (title, text) = match screen.trouble()? {
            Trouble::Lost(since) if !is_offline => {
                let lost = since.elapsed();
                if lost < PATIENCE {
                    return None;
                }
                let title = format!("No connection for {}", duration(lost.as_secs_f64()));
                (title, format!("The app tries again by itself. {saved}"))
            }
            // Twitch refuses the last requests of a stream that ends.
            Trouble::Over | Trouble::Lost(_) => {
                ("The stream is over".to_owned(), format!("{saved} {others} goes elsewhere."))
            }
            Trouble::SmallCopy => {
                ("Ad break".to_owned(), "This copy has no ad, but fewer pixels. The better one comes back.".to_owned())
            }
            Trouble::NoCopy => {
                ("Ad break".to_owned(), "Every copy has the ad. The picture goes on after it.".to_owned())
            }
        };
        Some((title, text))
    }

    fn button(
        &self,
        name: &'static str,
        does: Command,
        is_on: bool,
        look: &Look,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let color = match (name, is_on) {
            ("record", true) => look.recording,
            (_, true) => look.over_text,
            (_, false) => look.over_dim,
        };
        let key = self.setup.keys.key_for(&does);
        let hint = key.map(|key| div().text_color(look.over_dim).text_size(look.size * 0.85).child(key));
        div()
            .id(name)
            .flex()
            .items_center()
            .gap_1()
            .p_1()
            .cursor_pointer()
            .hover(|button| button.bg(look.over_text.opacity(0.15)))
            .relative()
            .child(clickable(&self.areas.clickable, Target::Command(does.clone())))
            .child(icon(name).text_color(color))
            .children(hint)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |app, _, window, cx| app.do_now(does.clone(), window, cx)))
    }

    /// The rewind bar and the buttons, along the lower side.
    pub(super) fn controls(&self, look: &Look, cx: &mut Context<Self>) -> Div {
        let tab = &self.tabs[self.watched()];
        let is_paused = is_paused(tab);
        let behind = tab.screen.as_ref().map_or(0.0, |screen| screen.behind());
        let is_live = tab.screen.as_ref().is_some_and(|screen| screen.is_live());
        let text = match tab.screen.as_ref().filter(|screen| screen.is_saved()) {
            Some(screen) => screen.place().unwrap_or_default(),
            None if is_live => "LIVE".to_owned(),
            None => format!("-{}  go live", duration(behind)),
        };
        let is_live = is_live && tab.replay.is_none();
        let live = div()
            .id("live")
            .px_1()
            .cursor_pointer()
            .text_color(if is_live { look.recording } else { look.over_dim })
            .child(text)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|app, _, window, cx| app.do_now(Command::Live, window, cx)));
        let loud = if self.is_muted { 0.0 } else { self.volume };
        let volume = slider(loud, &self.areas.volume, look)
            .w(px(80.0))
            .on_mouse_down(MouseButton::Left, cx.listener(|app, event, _, cx| app.grab(Grip::Volume, event, cx)));
        let row = div()
            .flex()
            .items_center()
            .gap_2()
            .child(self.button(if is_paused { "play" } else { "pause" }, Command::Pause, true, look, cx))
            .child(self.button(if self.is_muted { "muted" } else { "sound" }, Command::Mute, true, look, cx))
            .child(volume)
            .child(live)
            .child(div().flex_1())
            .child(self.button("clip", Command::Clip, true, look, cx))
            .child(self.button("record", Command::Record, self.desk.records(&tab.name), look, cx))
            .child(self.button("second", Command::SecondPicture, self.second.is_some(), look, cx))
            .child(self.button("chat", Command::Chat, self.shows_chat, look, cx))
            .child(self.button("library", Command::Recordings, true, look, cx))
            .child(self.button("settings", Command::Settings, true, look, cx))
            .child(self.button("fullscreen", Command::Fullscreen, true, look, cx));
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .px_3()
            .py_1()
            .bg(look.over)
            .text_color(look.over_text)
            .text_size(look.size)
            .child(self.timeline(tab, look, cx))
            .child(row)
    }

    /// The part of the stream that can be played, with its marks.
    fn timeline(&self, tab: &Tab, look: &Look, cx: &mut Context<Self>) -> Div {
        let screen = tab.screen.as_ref();
        let Some((oldest, live)) = screen.and_then(|screen| screen.range()) else { return div().h(px(20.0)) };
        let place = |moment: Moment| ((moment - oldest) / (live - oldest).max(1.0)).clamp(0.0, 1.0) as f32;
        let shown = screen.map_or(1.0, |screen| place(screen.moment()));
        let mut bar = slider(shown, &self.areas.timeline, look)
            .w_full()
            .on_mouse_down(MouseButton::Left, cx.listener(|app, event, _, cx| app.grab(Grip::Timeline, event, cx)));
        for (letter, moment) in tab.marks.iter().filter(|(_, moment)| **moment >= oldest) {
            let sign = div()
                .absolute()
                .left(relative(place(*moment)))
                .top(px(-6.0))
                .border_l_2()
                .border_color(look.alert)
                .pl_1()
                .h(px(20.0))
                .text_size(look.size * 0.8)
                .text_color(look.alert)
                .child(SharedString::from(letter.to_string()));
            bar = bar.child(sign);
        }
        if let Some(x) = self.mouse_on_timeline {
            let share = share_along(x, &self.areas.timeline);
            let seconds = f64::from(1.0 - share) * (live - oldest);
            let text = match tab.replay {
                Some(_) => duration(f64::from(share) * (live - oldest)).to_string(),
                None if seconds < 1.0 => "live".to_owned(),
                None => format!("-{}", duration(seconds)),
            };
            let label = div().absolute().left(relative(share)).top(px(-22.0)).px_1().bg(look.over).child(text);
            bar = bar.child(label);
        }
        bar
    }

    /// The channel that shows small over the picture.
    fn second_picture(&self, look: &Look, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let tab = self.tabs.iter().find(|tab| Some(&tab.name) == self.second.as_ref())?;
        let place = self.floating.second;
        let name = div().absolute().left_1().bottom_1().px_1().bg(look.over).child(tab.name.clone());
        let picture = div()
            .id("second-picture")
            .absolute()
            .left(relative(place.x))
            .top(relative(place.y))
            .w(relative(SECOND))
            .aspect_ratio(16.0 / 9.0)
            .border_1()
            .border_color(look.over_dim)
            .bg(look.void)
            .text_color(look.over_text)
            .text_size(look.size)
            .cursor(CursorStyle::OpenHand)
            .child(screen(tab.picture.clone()).size_full())
            .child(name)
            .on_mouse_down(MouseButton::Left, cx.listener(|app, event, _, cx| app.grab(Grip::Second, event, cx)));
        Some(picture)
    }

    /// The strip above a chat that lies over the picture. It moves the chat, and its corner makes it larger.
    pub(super) fn handle(&self, look: &Look, cx: &mut Context<Self>) -> Div {
        let corner = div()
            .px_2()
            .cursor(CursorStyle::ResizeUpRightDownLeft)
            .child("size")
            .on_mouse_down(MouseButton::Left, cx.listener(|app, event, _, cx| app.grab(Grip::ChatCorner, event, cx)));
        div()
            .flex_none()
            .h(px(20.0))
            .px_2()
            .flex()
            .items_center()
            .justify_between()
            .text_size(look.size * 0.85)
            .text_color(look.over_dim)
            .bg(look.over)
            .cursor(CursorStyle::OpenHand)
            .child("move")
            .child(corner)
            .on_mouse_down(MouseButton::Left, cx.listener(|app, event, _, cx| app.grab(Grip::Chat, event, cx)))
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

    /// Where a layout puts a chat over the picture: along the right side.
    fn usual_chat_place(&self) -> Bounds<f32> {
        let width = (340.0 / f32::from(self.areas.picture.get().size.width.max(px(341.0)))).min(1.0);
        Bounds { origin: point(1.0 - width, 0.0), size: gpui::size(width, 1.0) }
    }

    /// Follows the mouse with what it holds.
    fn drag_to(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(held) = self.held else { return };
        let picture = self.areas.picture.get().size;
        let moved = position - held.from;
        let by = point(moved.x / picture.width.max(px(1.0)), moved.y / picture.height.max(px(1.0)));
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
