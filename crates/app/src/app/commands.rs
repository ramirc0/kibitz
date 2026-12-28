//! What the keys do.

use std::thread;
use std::time::{Duration, Instant};

use gpui::{ClipboardItem, Context, Entity, KeyDownEvent, SharedString, Window};

use super::{App, BRIEF, Mode};
use crate::channel::{DELAY, SHORT_DELAY, Screen};
use crate::keys::{Command, Order, Reading, name_of};
use crate::moment::Moment;
use crate::record::RATE;
use crate::room::Room;
use crate::segment::Arrived;

/// Messages that `Ctrl-d` skips.
const HALF_A_PAGE: isize = 12;

/// Seconds between a message and what it is about.
const REACTION: f64 = 10.0;

/// Seconds that a clip has when nobody says how long it is.
const CLIP: f64 = 30.0;

/// Time after which the keys that can follow show.
const MENU: Duration = Duration::from_millis(400);

impl App {
    /// Watches the channel at `index`.
    pub fn watch(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index == self.current || index >= self.tabs.len() {
            return;
        }
        let is_pinned = self.pinned.is_some();
        self.keep_draft(cx);
        let left = self.tabs[self.current].name.clone();
        if self.second.as_ref() == Some(&self.tabs[index].name) {
            self.second = Some(left.clone());
        }
        self.previous = Some(left);
        self.current = index;
        self.tabs[index].mentions = 0;
        self.arrive(is_pinned);
        if self.mode == Mode::Writing {
            let draft = self.tabs[index].draft.clone();
            self.input.update(cx, |input, cx| input.set_value(draft, window, cx));
        }
        cx.notify();
    }

    /// Notes that the viewer sees something else from now on.
    fn arrive(&mut self, is_pinned: bool) {
        let now = Instant::now();
        self.brief_until = Some(now + BRIEF);
        if !is_pinned {
            self.since = now;
            self.open_screens(now);
            self.measurements.note_change(now);
        }
    }

    fn keep_draft(&mut self, cx: &Context<Self>) {
        if self.mode == Mode::Writing
            && let Some(tab) = self.tabs.get_mut(self.current)
        {
            tab.draft = self.input.read(cx).value();
        }
    }

    /// Changes what keys do.
    pub(super) fn enter(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_draft(cx);
        self.mode = mode;
        self.typed.clear();
        let (text, placeholder) = match mode {
            Mode::Normal => {
                window.focus(&self.focus, cx);
                cx.notify();
                return;
            }
            Mode::Writing => {
                (self.tabs.get(self.current).map(|tab| tab.draft.clone()).unwrap_or_default(), "Write a message")
            }
            Mode::Searching => (SharedString::default(), "Search this chat"),
            Mode::Picking => (SharedString::default(), "Go to a channel"),
        };
        self.picked = 0;
        self.input.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
            input.set_value(text, window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    /// Sees keys before the line for text does. Only keys that leave it, or choose from its list, stop here.
    pub(super) fn press_early(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == Mode::Normal {
            return;
        }
        match name_of(&event.keystroke).as_str() {
            "Escape" | "Ctrl-[" => {
                let was_searching = self.mode == Mode::Searching;
                self.enter(Mode::Normal, window, cx);
                if was_searching {
                    self.in_room(cx, Room::follow);
                }
            }
            "down" | "Ctrl-n" if self.mode == Mode::Picking => self.picked += 1,
            "up" | "Ctrl-p" if self.mode == Mode::Picking => self.picked = self.picked.saturating_sub(1),
            _ => return,
        }
        cx.stop_propagation();
        window.prevent_default();
        cx.notify();
    }

    /// Reads a key in normal mode.
    pub(super) fn press(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode != Mode::Normal || !self.focus.is_focused(window) {
            return;
        }
        let name = name_of(&event.keystroke);
        if ["shift", "control", "alt", "platform", "function"].contains(&name.as_str()) || name.is_empty() {
            return;
        }
        cx.stop_propagation();
        window.prevent_default();
        self.typed.push(name);
        self.typed_at = Instant::now();
        let reading = self.setup.keys.reading(&self.typed);
        if reading != Reading::Waiting {
            self.typed.clear();
        }
        if let Reading::Complete(order) = reading {
            self.carry_out(&order, window, cx);
            let channel = self.tabs.get(self.current).map(|tab| &tab.name);
            log::debug!("{order:?} led to {channel:?}, {:?}, layout {:?}", self.mode, self.layout);
        }
        cx.notify();
    }

    /// Whether it is time to show the keys that can follow.
    pub(super) fn is_menu_due(&self, now: Instant) -> bool {
        let passed = now - self.typed_at;
        !self.typed.is_empty() && passed >= MENU && passed < 2 * MENU
    }

    /// The keys that can follow what was typed, once the viewer hesitates.
    pub(super) fn menu(&self) -> Vec<(String, String)> {
        let hesitates = !self.typed.is_empty() && self.typed_at.elapsed() >= MENU;
        if hesitates { self.setup.keys.following(&self.typed) } else { Vec::new() }
    }

    /// Does what a button stands for.
    pub(super) fn do_now(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        self.carry_out(&Order { command, count: None, copies: false, letter: None }, window, cx);
        cx.notify();
    }

    fn carry_out(&mut self, order: &Order, window: &mut Window, cx: &mut Context<Self>) {
        if order.copies {
            return self.copy(order, cx);
        }
        let (count, tabs) = (order.count.unwrap_or(1), self.tabs.len());
        let steps = isize::try_from(count).unwrap_or(isize::MAX);
        let seconds = count as f64;
        match &order.command {
            Command::Layout(name) => self.change_layout(name, cx),
            Command::NextLook => self.change_look(window, cx),
            Command::Help => self.shows_help = !self.shows_help,
            Command::Stats => self.shows_stats = !self.shows_stats,
            Command::Chat => self.shows_chat = !self.shows_chat,
            Command::Fullscreen => window.toggle_fullscreen(),
            Command::PickChannel => self.enter(Mode::Picking, window, cx),
            Command::ReopenChannel => self.reopen(window, cx),
            Command::Mute => {
                self.is_muted = !self.is_muted;
                self.turn_to(self.volume, cx);
            }
            Command::Louder => self.turn_to(self.volume + 0.05 * count as f32, cx),
            Command::Quieter => self.turn_to(self.volume - 0.05 * count as f32, cx),
            Command::Normal => {
                (self.shows_help, self.shows_stats) = (false, false);
                self.in_room(cx, Room::follow);
            }
            // Everything below needs a channel.
            _ if tabs == 0 => {}
            Command::NextChannel => {
                let next = order.count.map_or((self.current + 1) % tabs, |number| number.max(1) - 1);
                self.watch(next, window, cx);
            }
            Command::PreviousChannel => self.watch((self.current + tabs - count % tabs) % tabs, window, cx),
            Command::LastChannel => {
                let previous = self.previous.clone();
                if let Some(place) = self.tabs.iter().position(|tab| Some(&tab.name) == previous.as_ref()) {
                    self.watch(place, window, cx);
                }
            }
            Command::NextMention => {
                let after = (1..tabs).map(|step| (self.current + step) % tabs);
                match after.into_iter().find(|place| self.tabs[*place].mentions > 0) {
                    Some(place) => self.watch(place, window, cx),
                    None => self.say("Nobody mentioned you", cx),
                }
            }
            Command::PinPicture => self.pin(cx),
            Command::PictureHere => {
                if self.pinned.take().is_some() {
                    self.arrive(false);
                }
            }
            Command::CloseChannel => self.close(window, cx),
            Command::MoveChannelLeft => self.move_channel(self.current.saturating_sub(count)),
            Command::MoveChannelRight => self.move_channel((self.current + count).min(tabs - 1)),
            Command::MessageDown => self.in_room(cx, |room| room.move_by(steps)),
            Command::MessageUp => self.in_room(cx, |room| room.move_by(-steps)),
            Command::MessagesDown => self.in_room(cx, |room| room.move_by(steps.saturating_mul(HALF_A_PAGE))),
            Command::MessagesUp => self.in_room(cx, |room| room.move_by(-steps.saturating_mul(HALF_A_PAGE))),
            Command::OldestMessage => self.in_room(cx, Room::go_to_oldest),
            Command::NewestMessage => self.in_room(cx, Room::follow),
            Command::Search => self.enter(Mode::Searching, window, cx),
            Command::NextMatch => self.in_room(cx, |room| room.next_match(false)),
            Command::PreviousMatch => self.in_room(cx, |room| room.next_match(true)),
            Command::SameChatter => self.in_room(cx, |room| {
                if let Some(name) = room.picked().map(|line| line.name.clone()) {
                    room.search_from_here(&name);
                }
            }),
            Command::Write => self.enter(Mode::Writing, window, cx),
            Command::Reply => self.reply(window, cx),
            Command::Back => self.on_screen(|screen| screen.go_back(seconds * 5.0)),
            Command::Ahead => self.on_screen(|screen| screen.go_back(seconds * -5.0)),
            Command::BackAMinute => self.on_screen(|screen| screen.go_back(seconds * 60.0)),
            Command::AheadAMinute => self.on_screen(|screen| screen.go_back(seconds * -60.0)),
            Command::OldestMoment => self.on_screen(Screen::go_to_oldest),
            Command::Live => self.on_screen(Screen::go_live),
            Command::PlayFromMessage => self.play_from_message(window, cx),
            Command::Pause => self.on_screen(Screen::pause_or_go_on),
            Command::Record => {
                let name = self.tabs[self.current].name.clone();
                let was_recording = self.tabs[self.current].recording.is_some();
                let note = match (self.record(&name), was_recording) {
                    (true, _) => format!("Recording {name}"),
                    (false, true) => format!("The recording of {name} is saved"),
                    (false, false) if self.library.is_none() => "Start with --recordings FOLDER to record".to_owned(),
                    (false, false) => format!("{name} is not live"),
                };
                self.say(note, cx);
            }
            Command::Mark => {
                let Some((letter, moment)) = order.letter.zip(self.screen().map(|screen| screen.moment())) else {
                    return;
                };
                let watched = self.watched();
                self.tabs[watched].marks.insert(letter, moment);
                self.say(format!("Marked {letter}. '{letter} goes back here, y'{letter} saves a clip from here"), cx);
            }
            Command::GoToMark => match self.mark(order.letter) {
                Some(moment) => self.on_screen(|screen| screen.go_to(moment)),
                None => self.say("There is no such mark", cx),
            },
            Command::Clip => self.save_last(CLIP * seconds, cx),
            Command::ShortDelay => {
                self.delay = if self.delay == DELAY { SHORT_DELAY } else { DELAY };
                let delay = self.delay;
                self.tabs.iter_mut().filter_map(|tab| tab.screen.as_mut()).for_each(|screen| screen.stay_behind(delay));
                self.say(format!("{delay:.0} seconds behind what is live"), cx);
            }
            Command::SecondPicture => self.toggle_second(cx),
            Command::ChannelList => self.shows_list = !self.shows_list,
            Command::Copy => {}
        }
    }

    fn screen(&mut self) -> Option<&mut Screen> {
        let watched = self.watched();
        self.tabs.get_mut(watched)?.screen.as_mut()
    }

    /// The moment that was marked with this letter.
    fn mark(&self, letter: Option<char>) -> Option<Moment> {
        self.tabs.get(self.watched())?.marks.get(&letter?).copied()
    }

    /// Changes what the watched channel shows.
    pub(super) fn on_screen(&mut self, change: impl FnOnce(&mut Screen)) {
        if let Some(screen) = self.screen() {
            change(screen);
        }
        self.brief_until = Some(Instant::now() + BRIEF);
    }

    /// The room that chat keys act on. Where all channels share a chat, that is the shared one.
    pub(super) fn room(&self) -> Option<&Entity<Room>> {
        if self.shares_chat() { Some(&self.everyone) } else { self.tabs.get(self.current).map(|tab| &tab.room) }
    }

    /// Goes to the channel of the message with the cursor. Returns who wrote it and when.
    fn go_to_picked_message(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<(SharedString, i64)> {
        let line = self.room().and_then(|room| room.read(cx).picked().cloned());
        let Some(line) = line else {
            self.say("Choose a message with j and k first", cx);
            return None;
        };
        if let Some(place) = self.tabs.iter().position(|tab| Some(&tab.name) == line.origin.as_ref()) {
            self.watch(place, window, cx);
        }
        Some((line.name, line.sent))
    }

    /// Changes the room that chat keys act on.
    pub(super) fn in_room(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Room)) {
        if let Some(room) = self.room() {
            room.update(cx, |room, cx| {
                change(room);
                cx.notify();
            });
        }
    }

    pub(super) fn turn_to(&mut self, volume: f32, cx: &mut Context<Self>) {
        self.volume = volume.clamp(0.0, 1.0);
        if let Some(sound) = &self.sound {
            sound.turn_to(if self.is_muted { 0.0 } else { self.volume });
        }
        let note = if self.is_muted { "Muted".to_owned() } else { format!("Volume {:.0}%", self.volume * 100.0) };
        self.say(note, cx);
    }

    pub(super) fn change_layout(&mut self, name: &SharedString, cx: &mut Context<Self>) {
        if self.setup.layouts.iter().any(|(known, _)| known == name) {
            self.layout = Some(name.clone());
            self.brief_until = Some(Instant::now() + BRIEF);
            cx.notify();
        } else {
            self.say(format!("There is no layout {name}"), cx);
        }
    }

    pub(super) fn change_look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let looks = &self.setup.looks;
        let place = looks.iter().position(|(name, _)| *name == self.look).map_or(0, |place| place + 1);
        if let Some(name) = looks.get(place % looks.len().max(1)).map(|(name, _)| name.clone()) {
            self.wear(&name, window, cx);
        }
    }

    fn pin(&mut self, cx: &mut Context<Self>) {
        self.pinned = match self.pinned {
            Some(_) => None,
            None => Some(self.tabs[self.current].name.clone()),
        };
        match self.pinned.clone() {
            Some(name) => self.say(format!("The picture stays on {name}"), cx),
            None => {
                self.arrive(false);
                self.say("The picture follows chat", cx);
            }
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_draft(cx);
        let place = self.current;
        let tab = self.tabs.remove(place);
        self.chat.leave(&tab.name);
        for shown in [&mut self.pinned, &mut self.second] {
            shown.take_if(|name| *name == tab.name);
        }
        let note = match tab.recording {
            Some(_) => format!("{} is closed, and its recording is saved. u opens it again", tab.name),
            None => format!("{} is closed. u opens it again", tab.name),
        };
        self.closed.push((place, tab.name));
        self.current = place.min(self.tabs.len().saturating_sub(1));
        if self.tabs.is_empty() {
            self.last = None;
            self.enter(Mode::Picking, window, cx);
        } else {
            self.arrive(self.pinned.is_some());
        }
        self.say(note, cx);
    }

    fn reopen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((place, name)) = self.closed.pop() else { return self.say("No channel was closed", cx) };
        let place = place.min(self.tabs.len());
        self.open_channel_at(place, &name, cx);
        self.note = None;
        if self.tabs.len() == 1 {
            self.arrive(false);
            return;
        }
        if place <= self.current {
            self.current += 1;
        }
        self.watch(place, window, cx);
    }

    fn move_channel(&mut self, place: usize) {
        let tab = self.tabs.remove(self.current);
        self.tabs.insert(place, tab);
        self.current = place;
    }

    fn reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((name, _)) = self.go_to_picked_message(window, cx) else { return };
        let draft = &mut self.tabs[self.current].draft;
        if !draft.starts_with(&format!("@{name} ")) {
            *draft = format!("@{name} {draft}").into();
        }
        self.enter(Mode::Writing, window, cx);
    }

    fn play_from_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, sent)) = self.go_to_picked_message(window, cx) else { return };
        if self.watched() != self.current {
            return self.say("The picture stays on another channel. gv brings it here", cx);
        }
        self.on_screen(|screen| screen.go_to(Moment(sent * 1000) + -REACTION));
    }

    /// Copies messages, or saves a stretch of video.
    fn copy(&mut self, order: &Order, cx: &mut Context<Self>) {
        let count = order.count.unwrap_or(1);
        let steps = isize::try_from(count).unwrap_or(isize::MAX);
        let steps = match order.command {
            Command::Back => return self.save_last(count as f64 * 5.0, cx),
            Command::BackAMinute => return self.save_last(count as f64 * 60.0, cx),
            Command::OldestMoment => return self.save_last(f64::from(u32::MAX), cx),
            Command::GoToMark => {
                let (mark, now) = (self.mark(order.letter), self.screen().map(|screen| screen.moment()));
                return match mark.zip(now) {
                    Some((mark, now)) => self.save_clip(mark.min(now), mark.max(now), cx),
                    None => self.say("There is no such mark", cx),
                };
            }
            Command::MessageDown => steps,
            Command::MessageUp => -steps,
            Command::MessagesDown => steps.saturating_mul(HALF_A_PAGE),
            Command::MessagesUp => -steps.saturating_mul(HALF_A_PAGE),
            Command::OldestMessage => isize::MIN + 1,
            Command::NewestMessage => isize::MAX,
            // `3yy` takes this message and two more.
            _ => steps - 1,
        };
        let mut text = None;
        self.in_room(cx, |room| text = room.text(steps));
        let Some(text) = text else { return self.say("There is nothing to copy", cx) };
        let lines = text.lines().count();
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.say(format!("{lines} {} copied", if lines == 1 { "message" } else { "messages" }), cx);
    }

    /// Saves the seconds before the moment that shows.
    fn save_last(&mut self, seconds: f64, cx: &mut Context<Self>) {
        match self.screen().map(|screen| screen.moment()) {
            Some(now) => self.save_clip(now + -seconds, now, cx),
            None => self.say("There is nothing to save", cx),
        }
    }

    fn save_clip(&mut self, from: Moment, to: Moment, cx: &mut Context<Self>) {
        let Some(library) = self.library.clone() else {
            return self.say("Start with --recordings FOLDER to save clips", cx);
        };
        let name = self.tabs[self.watched()].name.clone();
        let segments = self.screen().map(|screen| screen.stretch(from, to)).unwrap_or_default();
        if segments.is_empty() {
            return self.say("There is nothing to save", cx);
        }
        let length: f64 = segments.iter().map(Arrived::duration).sum();
        thread::spawn(move || {
            let mut clip = library.record(&format!("{name} clip"), RATE);
            for segment in segments {
                let written = segment.bytes().and_then(|bytes| Ok(clip.write(&bytes, segment.duration())?));
                match written {
                    Ok(recorder::Outcome::Saved) => {}
                    other => return log::error!("the clip of {name} ended early: {other:?}"),
                }
            }
        });
        self.say(format!("A clip of {length:.0} seconds is saved"), cx);
    }

    /// The names of channels that fit what was typed. The last one may not be open yet.
    pub(super) fn matching_channels(&self, cx: &gpui::App) -> Vec<SharedString> {
        let wanted = self.input.read(cx).value().trim().to_lowercase();
        let mut names: Vec<SharedString> =
            self.tabs.iter().map(|tab| tab.name.clone()).filter(|name| name.contains(&wanted)).collect();
        let is_name =
            |text: &str| text.len() <= 25 && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
        if !wanted.is_empty() && is_name(&wanted) && !names.iter().any(|name| *name == wanted) {
            names.push(wanted.into());
        }
        names
    }

    pub(super) fn go_to_picked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let names = self.matching_channels(cx);
        let Some(name) = names.get(self.picked.min(names.len().saturating_sub(1))) else { return };
        self.enter(Mode::Normal, window, cx);
        let place = self.tabs.iter().position(|tab| tab.name == *name).unwrap_or_else(|| {
            self.open_channel(name, cx);
            self.tabs.len() - 1
        });
        if self.tabs.len() == 1 {
            self.arrive(false);
        }
        self.watch(place, window, cx);
    }
}
