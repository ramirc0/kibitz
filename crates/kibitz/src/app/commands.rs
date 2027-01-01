//! What the keys do.

use std::time::{Duration, Instant};

use gpui::{ClipboardItem, Context, Entity, KeyDownEvent, SharedString, Window};

use super::command_line::is_channel;
use super::player::CARD;
use super::{App, Ask, BRIEF, ChatPane, Mode, Page};
use crate::channel::Screen;
use crate::keys::{Command, Order, Reading, name_of};
use crate::layout::{Chatters, Pane};
use crate::moment::Moment;
use crate::room::Room;
use crate::settings::{
    ALERT_LIVE, ALWAYS, CLIP_LENGTH, KEY_MENU, KEY_MENU_DELAY, KEY_TIMEOUT, LAYOUT, LOW_LATENCY, Setting, Value,
};

/// Messages that `Ctrl-d` skips.
const HALF_A_PAGE: isize = 12;

/// Seconds between a message and what it is about.
const REACTION: f64 = 10.0;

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
        self.tabs[self.current].room.update(cx, |room, _| room.leave());
        self.tabs[self.current].visited = Instant::now();
        self.make_current(index, is_pinned, window, cx);
        cx.notify();
    }

    /// Lets the viewer go on in the channel at `index`. A pinned picture stays.
    fn make_current(&mut self, index: usize, is_pinned: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.focused = ChatPane::Current;
        self.current = index;
        let tab = &mut self.tabs[index];
        (tab.visited, tab.mentions) = (Instant::now(), 0);
        let draft = tab.draft.clone();
        self.choose_warm();
        self.arrive(is_pinned);
        if self.mode == Mode::Writing {
            self.input().clone().update(cx, |input, cx| input.set_value(draft, window, cx));
        }
    }

    /// Notes that the viewer sees something else from now on.
    pub(super) fn arrive(&mut self, is_pinned: bool) {
        let now = Instant::now();
        (self.brief_until, self.names_until) = (Some(now + BRIEF), Some(now + BRIEF));
        if !is_pinned {
            self.since = now;
            self.open_screens(now);
            self.measurements.note_change(now);
        }
    }

    pub(super) fn keep_draft(&mut self, cx: &Context<Self>) {
        if self.mode != Mode::Writing {
            return;
        }
        self.history.leave();
        let draft = self.input().read(cx).value();
        if let Some(tab) = self.tabs.get_mut(self.current) {
            tab.draft = draft;
        }
    }

    /// Changes what keys do.
    pub(super) fn enter(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_draft(cx);
        self.mode = mode;
        self.typed.clear();
        self.input().clone().update(cx, |input, cx| {
            // A secret has to go before the line shows its text again.
            input.set_value("", window, cx);
            input.set_masked(false, window, cx);
        });
        let (text, placeholder) = match mode {
            Mode::Normal => {
                window.focus(&self.focus, cx);
                cx.notify();
                return;
            }
            Mode::Writing => (self.tabs.get(self.current).map(|tab| tab.draft.clone()).unwrap_or_default(), ""),
            Mode::Searching => (SharedString::default(), ""),
            Mode::Picking => (SharedString::default(), ""),
            Mode::Commanding => (SharedString::default(), ""),
            Mode::Asking => (SharedString::default(), ""),
        };
        self.picked = 0;
        self.input().clone().update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
            input.set_value(text, window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    /// Sees keys before the line for text does. Only keys that leave it, or choose from its list, stop here.
    pub(super) fn press_early(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let name = name_of(&event.keystroke);
        let gets_new_keys = matches!(&self.page, Some(Page::Options(options)) if options.takes_keys());
        if name == "Cmd-q" || self.setup.keys.quits(&name) && !gets_new_keys {
            cx.stop_propagation();
            return self.quit(window, cx);
        }
        if self.mode == Mode::Normal {
            return;
        }
        match name.as_str() {
            "Escape" | "Ctrl-[" => {
                let was_searching = self.mode == Mode::Searching;
                self.ask = None;
                self.enter(Mode::Normal, window, cx);
                if was_searching {
                    self.in_room(cx, Room::follow);
                }
            }
            "Up" | "Down" | "Ctrl-p" | "Ctrl-n" if self.is_recalling(cx) => self.recall(&name, window, cx),
            "Down" | "Ctrl-n" if let Some(last) = self.last_choice(cx) => self.picked = (self.picked + 1).min(last),
            "Up" | "Ctrl-p" if let Some(last) = self.last_choice(cx) => {
                self.picked = self.picked.min(last).saturating_sub(1);
            }
            key @ ("Tab" | "Shift-Tab") if matches!(self.ask, Some(Ask::Filter)) => {
                if let Some(Page::Options(options)) = &mut self.page {
                    options.turn_filter(key == "Tab");
                }
            }
            "Tab" if self.mode == Mode::Writing => drop(self.complete(window, cx)),
            "Tab" if self.mode == Mode::Commanding => self.complete_command(window, cx),
            "Ctrl-s" if self.mode == Mode::Picking => self.show_picked_beside(window, cx),
            "Ctrl-t" if self.mode == Mode::Picking => self.open_picked_behind(cx),
            "Ctrl-x" if self.mode == Mode::Picking => self.close_picked(cx),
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
        if ["shift", "control", "alt", "platform", "function"].contains(&event.keystroke.key.as_str())
            || name.is_empty()
        {
            return;
        }
        cx.stop_propagation();
        window.prevent_default();
        if self.press_on_top(&name, window, cx) {
            return cx.notify();
        }
        self.typed.push(name);
        self.typed_at = Instant::now();
        if self.is_picking(cx) && self.setup.keys.copies(&self.typed) {
            self.typed.clear();
            return self.take_picked(cx);
        }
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

    /// Gives a key to what lies over everything. Returns whether something took it.
    fn press_on_top(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.labels.is_some() {
            if name == "Escape" {
                self.hide_labels(cx)
            } else {
                self.press_label(name, window, cx)
            }
            return true;
        }
        let Some(page) = &self.page else { return false };
        if matches!(page, Page::Options(options) if options.takes_keys()) {
            self.press_new_key(name, window, cx);
            return true;
        }
        if matches!(name, "Escape" | "q") {
            self.close_page(cx);
            return true;
        }
        match page {
            Page::Options(_) => self.press_on_options(name, window, cx),
            Page::Card(_) => self.press_on_card(name, window, cx),
            Page::SignIn(_) => self.press_on_sign_in(name, window, cx),
            Page::Recordings(_) => self.press_on_library(name, window, cx),
            Page::Help => self.page = None,
            // Its messages take the same keys as a chat.
            Page::Mentions => return false,
        }
        true
    }

    /// Whether the viewer picks a stretch of video.
    pub(super) fn is_picking_anything(&self) -> bool {
        self.picked_from.is_some()
    }

    /// Whether chat shows what a search has found.
    pub(super) fn is_searching(&self, cx: &gpui::App) -> bool {
        self.room().is_some_and(|room| !room.read(cx).searched().is_empty())
    }

    /// Whether a message is picked, so that chat stands still.
    fn reads_back(&self, cx: &gpui::App) -> bool {
        self.room().is_some_and(|room| room.read(cx).picked().is_some())
    }

    /// Whether the viewer picks messages or a stretch of video.
    fn is_picking(&self, cx: &gpui::App) -> bool {
        self.picked_from.is_some() || self.room().is_some_and(|room| room.read(cx).is_picking())
    }

    /// Copies the messages, or saves the stretch, that the viewer has picked.
    fn take_picked(&mut self, cx: &mut Context<Self>) {
        if let Some(from) = self.picked_from.take() {
            let Some(now) = self.screen().map(|screen| screen.moment()) else { return };
            return self.save_clip(from.min(now), from.max(now), cx);
        }
        let mut text = None;
        self.in_room(cx, |room| text = room.take_picked());
        self.copy_text(text, cx);
    }

    /// The place of the last entry in the list that belongs to the line for text.
    fn last_choice(&self, cx: &gpui::App) -> Option<usize> {
        let count = match self.mode {
            Mode::Picking => self.matching_channels(cx).len(),
            Mode::Commanding => self.offers(&self.input().read(cx).value()).len(),
            Mode::Writing => self.completions(cx).len(),
            _ => 0,
        };
        count.checked_sub(1)
    }

    /// Writes the picked command into the command line.
    pub(super) fn complete_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let offers = self.offers(&self.input().read(cx).value());
        if let Some(offer) = offers.get(self.picked.min(offers.len().saturating_sub(1))) {
            let text = offer.line.clone();
            self.picked = 0;
            self.input().clone().update(cx, |input, cx| input.set_value(text, window, cx));
        }
    }

    /// Forgets keys that nobody finished in time. Returns whether there were any.
    pub(super) fn forget_typed(&mut self, now: Instant) -> bool {
        let limit = self.setup.settings.amount(&KEY_TIMEOUT) / 1e3;
        let is_late = limit > 0.0 && !self.typed.is_empty() && (now - self.typed_at).as_secs_f64() > limit;
        if is_late {
            self.typed.clear();
        }
        is_late
    }

    /// Whether it is time to show the keys that can follow.
    pub(super) fn is_menu_due(&self, now: Instant) -> bool {
        let passed = now - self.typed_at;
        let delay = self.menu_delay();
        !self.typed.is_empty() && passed >= delay && passed < delay + Duration::from_millis(200)
    }

    /// Time after which the keys that can follow show.
    fn menu_delay(&self) -> Duration {
        Duration::from_secs_f64(self.setup.settings.amount(&KEY_MENU_DELAY) / 1e3)
    }

    /// The keys that can follow what was typed, once the viewer hesitates.
    pub(super) fn menu(&self) -> Vec<(String, Command)> {
        let hesitates = !self.typed.is_empty() && self.typed_at.elapsed() >= self.menu_delay();
        if hesitates && self.setup.settings.is_on(&KEY_MENU) {
            self.setup.keys.following(&self.typed)
        } else {
            Vec::new()
        }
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
            Command::Nothing => {}
            Command::Quit => self.quit(window, cx),
            Command::Restart => {
                if let Err(problem) = self.restart(&[], cx) {
                    self.refuse(problem, cx);
                }
            }
            Command::Update => self.go_on_with_update(window, cx),
            Command::Layout(name) => self.change_layout(name, window, cx),
            Command::Help => {
                self.page = match self.page {
                    Some(Page::Help) => None,
                    _ => Some(Page::Help),
                }
            }
            Command::Settings => self.show_options(),
            Command::SignIn => self.sign_in_or_out(window, cx),
            Command::ByName => self.enter(Mode::Commanding, window, cx),
            Command::Labels => self.show_labels(cx),
            Command::Mentions => {
                self.page = match self.page {
                    Some(Page::Mentions) => None,
                    _ => Some(Page::Mentions),
                }
            }
            Command::Recordings => self.show_library(cx),
            Command::LatestAlert => self.go_to_latest_alert(window, cx),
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
                let is_busy = self.shows_stats || self.is_picking(cx) || self.is_searching(cx) || self.reads_back(cx);
                if self.is_fullscreen && !is_busy {
                    window.toggle_fullscreen();
                }
                if self.shows_update() {
                    self.put_update_off();
                }
                self.shows_stats = false;
                self.picked_from = None;
                self.in_room(cx, Room::follow);
            }
            // Everything below needs a channel.
            _ if tabs == 0 => {}
            Command::NextChannel => {
                let next = order.count.map_or((self.current + 1) % tabs, |number| number.max(1) - 1);
                self.watch(next, window, cx);
            }
            Command::Channel(number) => self.watch(number.max(&1) - 1, window, cx),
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
                    None => self.refuse("Nobody mentioned you", cx),
                }
            }
            Command::PinPicture => self.pin(cx),
            Command::PictureHere => {
                if self.pinned.take().is_some() {
                    self.arrive(false);
                }
            }
            Command::CloseChannel => self.close(window, cx),
            Command::MoveChannelUp => self.move_channel(self.current.saturating_sub(count)),
            Command::MoveChannelDown => self.move_channel((self.current + count).min(tabs - 1)),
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
            Command::Write if self.tabs[self.current].replay.is_some() => {}
            Command::Write if self.account.is_none() => self.sign_in_or_out(window, cx),
            Command::Write => {
                let current = self.current;
                self.shows_chat = true;
                if self.tabs[current].draft.is_empty() {
                    self.tabs[current].answers = None;
                }
                self.enter(Mode::Writing, window, cx);
            }
            Command::Paste => self.paste(window, cx),
            Command::Chatter => {
                let line = self.room().and_then(|room| room.read(cx).picked().cloned());
                self.show_card(line, cx);
            }
            Command::PickMessages => self.in_room(cx, Room::pick_several),
            Command::PickMoments => {
                self.picked_from = match self.picked_from {
                    Some(_) => None,
                    None => self.screen().map(|screen| screen.moment()),
                };
            }
            Command::CopyMessage => {
                if let Some(room) = self.room().cloned() {
                    self.copy_from(&room, cx);
                }
            }
            Command::OpenLink => match self.room().and_then(|room| room.read(cx).nearest_link()) {
                Some(address) => cx.open_url(&address),
                None => self.refuse("No link", cx),
            },
            Command::OpenOnTwitch => {
                cx.open_url(&format!("https://www.twitch.tv/{}", self.tabs[self.current].channel_name()))
            }
            Command::NextChat => self.focus_next_chat(cx),
            Command::AlwaysRecord => self.toggle_channel(&ALWAYS, "Auto-record", window, cx),
            Command::AlertAbout => self.toggle_channel(&ALERT_LIVE, "Notify when live", window, cx),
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
                let name = self.tabs[self.current].channel_name().to_string();
                let note = match self.record(&name, cx) {
                    Ok(true) => {
                        self.recorded_lately = Some((name, Instant::now() + CARD));
                        return;
                    }
                    Ok(false) => "Recording saved",
                    Err(error) => return self.refuse(format!("{error:#}"), cx),
                };
                self.say(note, cx);
            }
            Command::Mark => {
                let Some((letter, moment)) = order.letter.zip(self.screen().map(|screen| screen.moment())) else {
                    return;
                };
                let watched = self.watched();
                self.tabs[watched].marks.insert(letter, moment);
                self.say(format!("Mark {letter}"), cx);
            }
            Command::GoToMark => match self.mark(order.letter) {
                Some(moment) => self.on_screen(|screen| screen.go_to(moment)),
                None => self.refuse("No such mark", cx),
            },
            Command::Clip => self.save_last(self.setup.settings.amount(&CLIP_LENGTH) * seconds, cx),
            Command::ShortDelay => {
                let is_on = !self.setup.settings.is_on(&LOW_LATENCY);
                self.choose(&LOW_LATENCY, Some(Value::Switch(is_on)), window, cx);
                self.say(
                    match is_on {
                        true if self.low_latency_shows_ads() => "Low latency on, some ads may show",
                        true => "Low latency on",
                        false => "Low latency off",
                    },
                    cx,
                );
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
        self.watching.expect_a_jump(Instant::now());
        self.brief_until = Some(Instant::now() + BRIEF);
        self.show_controls();
    }

    /// The room that chat keys act on. Where all channels share a chat, that is the shared one.
    pub(super) fn room(&self) -> Option<&Entity<Room>> {
        match self.chat_with_keys() {
            _ if matches!(self.page, Some(Page::Mentions)) => Some(&self.mentions),
            ChatPane::Mentions => Some(&self.mentions),
            ChatPane::Last if self.other_tab().is_some() => self.other_tab().map(|tab| &tab.room),
            _ if self.shares_chat() => Some(&self.everyone),
            _ => self.tabs.get(self.current).map(|tab| &tab.room),
        }
    }

    /// The chat that has the keys. The one that got them last can be gone, as with another layout.
    pub(super) fn chat_with_keys(&self) -> ChatPane {
        if self.chat_panes().contains(&self.focused) { self.focused } else { ChatPane::Current }
    }

    /// The chats on screen, from left to right and top to bottom.
    fn chat_panes(&self) -> Vec<ChatPane> {
        fn collect(places: &[crate::layout::Place], found: &mut Vec<ChatPane>) {
            for place in places {
                match &place.pane {
                    Pane::Row(inner) | Pane::Column(inner) | Pane::Layers(inner) => collect(inner, found),
                    Pane::Chat(Chatters::Last) => found.push(ChatPane::Last),
                    Pane::Chat(_) => found.push(ChatPane::Current),
                    Pane::Mentions => found.push(ChatPane::Mentions),
                    _ => {}
                }
            }
        }
        let mut found = Vec::new();
        collect(self.layout().panes(self.shape(), self.second.is_some()), &mut found);
        found
    }

    fn focus_next_chat(&mut self, cx: &mut Context<Self>) {
        let panes = self.chat_panes();
        let place = panes.iter().position(|pane| *pane == self.chat_with_keys()).map_or(0, |place| place + 1);
        match panes.get(place).or(panes.first()) {
            Some(_) if panes.len() < 2 => self.refuse("Only one chat", cx),
            Some(pane) => self.focused = *pane,
            None => {}
        }
    }

    /// Puts the current channel on a list, or takes it from there.
    fn toggle_channel(&mut self, setting: &'static Setting, title: &str, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.tabs[self.current].channel_name().clone();
        let mut names = self.setup.settings.words(setting);
        let was_there = names.contains(&name);
        if was_there {
            names.retain(|other| *other != name)
        } else {
            names.push(name.clone())
        }
        self.choose(setting, Some(Value::Words(names)), window, cx);
        self.say(format!("{title} {}: {name}", if was_there { "off" } else { "on" }), cx);
    }

    /// Goes to the channel of the message with the cursor. Returns who wrote it and when.
    fn go_to_picked_message(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<(SharedString, i64)> {
        let line = self.room().and_then(|room| room.read(cx).picked().cloned());
        let Some(line) = line else {
            self.refuse("No message selected", cx);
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

    /// Uses another layout.
    pub(super) fn change_layout(&mut self, name: &SharedString, window: &mut Window, cx: &mut Context<Self>) {
        if self.setup.layouts.iter().any(|(known, _)| known == name) {
            if self.layout.is_some() {
                self.layout = Some(name.clone());
            } else {
                self.choose(&LAYOUT, Some(Value::Text(name.clone())), window, cx);
            }
            let end = Some(Instant::now() + BRIEF);
            (self.brief_until, self.names_until) = (end, end);
            self.ask_for_channel(window, cx);
            cx.notify();
        } else {
            self.refuse(format!("There is no layout {name}"), cx);
        }
    }

    /// Asks for a channel if none is open.
    pub(super) fn ask_for_channel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.is_empty() {
            self.enter(Mode::Picking, window, cx);
        }
    }

    fn pin(&mut self, cx: &mut Context<Self>) {
        if self.pinned.take().is_some() {
            self.arrive(false);
            return self.say("Unpinned", cx);
        }
        let tab = &self.tabs[self.current];
        self.pinned = Some(tab.name.clone());
        self.say(format!("Pinned {}", tab.title()), cx);
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_draft(cx);
        let place = self.current;
        let note = format!("{} is closed", self.tabs[place].title());
        self.forget_tab(place);
        if self.tabs.is_empty() {
            (self.current, self.last) = (0, None);
            self.ask_for_channel(window, cx);
        } else {
            self.make_current(place.min(self.tabs.len() - 1), self.pinned.is_some(), window, cx);
        }
        self.say(note, cx);
    }

    /// Closes the channel at `place`.
    fn forget_tab(&mut self, place: usize) {
        let tab = self.tabs.remove(place);
        self.leave_unused(&tab.name);
        for shown in [&mut self.pinned, &mut self.second] {
            shown.take_if(|name| *name == tab.name);
        }
        if tab.replay.is_none() {
            self.closed.push((place, tab.name));
        }
    }

    /// Closes a channel that is not the current one, which stays.
    pub(super) fn close_beside(&mut self, place: usize) {
        self.forget_tab(place);
        self.current -= usize::from(place < self.current);
        self.choose_warm();
    }

    fn reopen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((place, name)) = self.closed.pop() else { return self.refuse("Nothing to reopen", cx) };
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
        self.switcher.follow();
    }

    fn reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let line = self.room().and_then(|room| room.read(cx).picked().cloned());
        if self.go_to_picked_message(window, cx).is_none() {
            return;
        }
        self.tabs[self.current].answers = line.map(|line| line.as_target());
        self.enter(Mode::Writing, window, cx);
    }

    fn play_from_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, sent)) = self.go_to_picked_message(window, cx) else { return };
        if self.watched() != self.current {
            return self.refuse("Video is pinned", cx);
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
                    None => self.refuse("No such mark", cx),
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
        self.copy_text(text, cx);
    }

    /// Copies the messages that the viewer has picked in a chat, or else the one with the cursor.
    pub(super) fn copy_from(&mut self, room: &Entity<Room>, cx: &mut Context<Self>) {
        let text = room.update(cx, |room, cx| {
            cx.notify();
            room.take_picked().or_else(|| room.text(0))
        });
        self.copy_text(text, cx);
    }

    fn copy_text(&mut self, text: Option<String>, cx: &mut Context<Self>) {
        let Some(text) = text.filter(|text| !text.is_empty()) else { return self.refuse("Nothing to copy", cx) };
        let lines = text.lines().count();
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.say(format!("{lines} {} copied", if lines == 1 { "message" } else { "messages" }), cx);
    }

    /// Saves the seconds before the moment that shows.
    fn save_last(&mut self, seconds: f64, cx: &mut Context<Self>) {
        match self.screen().map(|screen| screen.moment()) {
            Some(now) => self.save_clip(now + -seconds, now, cx),
            None => self.refuse("Nothing to save", cx),
        }
    }

    /// The names of channels that fit what was typed: open ones, then followed ones that are live, then any name.
    pub(super) fn matching_channels(&self, cx: &gpui::App) -> Vec<SharedString> {
        let wanted = self.input().read(cx).value().trim().to_lowercase();
        let mut open: Vec<&super::Tab> = self.tabs.iter().collect();
        // The channel to go to is the last one more often than the one the viewer is on.
        let current = self.tabs.get(self.current).map(|tab| &tab.name);
        open.sort_by_key(|tab| (Some(&tab.name) == current, std::cmp::Reverse(tab.visited)));
        let followed = self.followed.iter().map(|(name, _)| SharedString::from(name.clone()));
        let mut names: Vec<SharedString> = open.into_iter().map(|tab| tab.name.clone()).collect();
        names.extend(followed.filter(|name| !self.tabs.iter().any(|tab| tab.name == *name)));
        let mut found: Vec<(usize, SharedString)> =
            names.into_iter().filter_map(|name| Some((rank(&name, &wanted)?, name))).collect();
        found.sort_by_key(|(rank, _)| *rank);
        let mut names: Vec<SharedString> = found.into_iter().map(|(_, name)| name).collect();
        if is_channel(&wanted) && !names.iter().any(|name| *name == wanted) {
            names.push(wanted.into());
        }
        names
    }

    pub(super) fn picked_channel(&self, cx: &gpui::App) -> Option<SharedString> {
        let names = self.matching_channels(cx);
        names.get(self.picked.min(names.len().saturating_sub(1))).cloned()
    }

    pub(super) fn go_to_picked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.picked_channel(cx) else { return };
        self.enter(Mode::Normal, window, cx);
        self.go_to(&name, window, cx);
    }

    /// Watches a channel, and opens it first if it is not open yet.
    pub fn go_to(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let place = self.tabs.iter().position(|tab| tab.name == name).unwrap_or_else(|| {
            self.open_channel(name, cx);
            self.tabs.len() - 1
        });
        if self.tabs.len() == 1 {
            self.arrive(false);
        }
        self.watch(place, window, cx);
    }

    /// Shows the picked channel small over the picture.
    fn show_picked_beside(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.picked_channel(cx) else { return };
        self.enter(Mode::Normal, window, cx);
        if !self.tabs.iter().any(|tab| tab.name == name) {
            self.open_channel(&name, cx);
        }
        let is_watched = self.tabs.get(self.watched()).is_some_and(|tab| tab.name == name);
        self.second = (!is_watched).then_some(name);
        self.choose_warm();
    }

    /// Opens the picked channel, and stays on this one.
    fn open_picked_behind(&mut self, cx: &mut Context<Self>) {
        if let Some(name) = self.picked_channel(cx).filter(|name| !self.tabs.iter().any(|tab| tab.name == *name)) {
            self.open_channel(&name, cx);
        }
    }

    /// Closes the picked channel, unless it is the current one.
    fn close_picked(&mut self, cx: &mut Context<Self>) {
        let place = self.picked_channel(cx).and_then(|name| self.tabs.iter().position(|tab| tab.name == name));
        if let Some(place) = place.filter(|place| *place != self.current) {
            self.close_beside(place);
        }
    }
}

/// How well a name fits what was typed, from best to worst. Nothing if its letters are not there in order.
fn rank(name: &str, wanted: &str) -> Option<usize> {
    if name.starts_with(wanted) {
        return Some(0);
    }
    if name.contains(wanted) {
        return Some(1);
    }
    let mut letters = name.chars();
    wanted.chars().all(|wanted| letters.any(|letter| letter == wanted)).then_some(2)
}

#[cfg(test)]
mod tests {
    use gpui::{Image, TestAppContext};
    use gpui_component::input::{Paste, SelectAll};

    use super::*;
    use crate::app::sign_in::Account;
    use crate::app::trial::Trial;
    use crate::chat::Line;

    #[gpui::test]
    fn the_cursor_ends_with_its_list(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry"], cx);
        trial.press(": r e c o r d");
        let count = trial.app(|app, _, _| app.offers("record").len());
        assert!((2..20).contains(&count), "{count} commands");
        trial.press(&["Down"; 20].join(" "));
        trial.press("Up");
        assert_eq!(trial.app(|app, _, _| app.picked), count - 2);
    }

    #[gpui::test]
    fn a_channel_that_comes_after_a_closed_one_counts_as_visited(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry", "offline"], cx);
        let left = trial.app(|app, window, cx| {
            app.tabs[1].mentions = 2;
            app.tabs[1].draft = "for the other".into();
            app.enter(Mode::Writing, window, cx);
            app.input().clone().update(cx, |input, cx| input.set_value("for the first", window, cx));
            app.do_now(Command::CloseChannel, window, cx);
            (app.tabs[0].mentions, app.input().read(cx).value())
        });
        assert_eq!(left, (0, "for the other".into()));
    }

    /// An app in which the viewer is signed in, and somebody wrote a message.
    fn signed_in(said: &str, cx: &mut TestAppContext) -> Trial {
        let mut trial = Trial::start("", &["ferry"], cx);
        let line = Line { name: "nightferry".into(), text: said.to_owned(), ..Line::default() };
        trial.app(|app, _, cx| {
            app.account = Some(Account { login: "viewer".to_owned() });
            app.tabs[0].room.update(cx, |room, _| room.add(line, 10));
        });
        trial
    }

    #[gpui::test]
    fn a_message_can_be_copied_and_written_again(cx: &mut TestAppContext) {
        let mut trial = signed_in("FeelsStrongMan  two spaces", cx);
        trial.app(|app, _, _| app.tabs[0].draft = "look: ".into());
        trial.press("y y P");
        let written = trial.app(|app, _, cx| (app.mode, app.input().read(cx).value()));
        assert_eq!(written, (Mode::Writing, "look: FeelsStrongMan  two spaces".into()));
        trial.press("Enter");
        let left = trial.app(|app, _, cx| (app.input().read(cx).value(), app.refusal.clone()));
        assert_eq!(left, ("".into(), None), "it was sent");
    }

    #[gpui::test]
    fn pasting_takes_any_text_that_fits_into_a_line(cx: &mut TestAppContext) {
        let mut trial = signed_in("", cx);
        let mut after = |copied: ClipboardItem| {
            trial.cx.write_to_clipboard(copied);
            trial.app(|app, _, _| app.refusal = None);
            trial.press("P");
            let after = trial.app(|app, _, cx| (app.input().read(cx).value(), app.refusal.clone()));
            trial.press("Escape");
            trial.app(|app, _, _| app.tabs[0].draft = SharedString::default());
            after
        };
        let text = |text: &str| ClipboardItem::new_string(text.to_owned());
        assert_eq!(after(text("one\ntwo\tthree")), ("one two three".into(), None));
        assert_eq!(after(text("one\r\ntwo\n")), ("one two ".into(), None));
        let nothing = ("".into(), Some("Nothing to paste".into()));
        assert_eq!(after(text("")), nothing);
        let picture = Image::from_bytes(gpui::ImageFormat::Png, Vec::new());
        assert_eq!(after(ClipboardItem::new_image(&picture)), nothing);
    }

    #[gpui::test]
    fn no_paste_is_so_long_that_video_waits_for_it(cx: &mut TestAppContext) {
        let mut trial = signed_in("", cx);
        let mut after = |copied: usize, keys: &str| {
            trial.cx.write_to_clipboard(ClipboardItem::new_string("\u{e9}".repeat(copied)));
            trial.app(|app, _, _| app.refusal = None);
            trial.cx.dispatch_action(Paste);
            trial.app(|app, _, cx| (app.input().read(cx).value().chars().count(), app.refusal.clone()))
        };
        let refused = |length| (length, Some("Too long to paste".into()));
        trial.press("i");
        assert_eq!(after(&mut trial, 2000), (2000, None));
        assert_eq!(after(&mut trial, 1), refused(2000));
        trial.cx.dispatch_action(SelectAll);
        assert_eq!(after(&mut trial, 2000), (2000, None), "it takes the place of what was there");
        trial.press("Escape /");
        assert_eq!(after(&mut trial, 2001), refused(0));
        assert_eq!(after(&mut trial, 3), (3, None));
    }

    #[gpui::test]
    fn pasting_needs_an_account_like_writing(cx: &mut TestAppContext) {
        let mut trial = signed_in("hello", cx);
        trial.app(|app, _, _| {
            app.account = None;
            app.tabs[0].draft = "mine".into();
        });
        trial.press("y y P");
        trial.app(|app, _, cx| {
            assert!(matches!(app.page, Some(Page::SignIn(_))));
            assert_eq!((app.input().read(cx).value(), app.tabs[0].draft.clone()), ("".into(), "mine".into()));
        });
    }

    #[test]
    fn a_name_is_found_by_its_letters() {
        assert_eq!(rank("nightferry", "nig"), Some(0));
        assert_eq!(rank("nightferry", "ferry"), Some(1));
        assert_eq!(rank("nightferry", "nfy"), Some(2));
        assert_eq!(rank("nightferry", "yn"), None);
    }
}
