//! The messages of a chat on screen, and the cursor that moves through them.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, Global, Image, InteractiveElement, IntoElement, ListAlignment, ListState, MouseButton,
    ParentElement, Render, SharedString, Styled, Window, div, img, list, px,
};

use crate::chat::{Line, Piece};
use crate::look::Look;

/// Messages that a room keeps.
const KEPT: usize = 5000;

/// The images of the emotes in all messages on hand, by their address.
#[derive(Default)]
pub struct Images(pub HashMap<SharedString, Arc<Image>>);

impl Global for Images {}

impl Images {
    /// Takes out the images that none of `rooms` has a message for.
    pub fn take_unused<'a>(&mut self, rooms: impl IntoIterator<Item = &'a Room>) -> Vec<(SharedString, Arc<Image>)> {
        let used: HashSet<&SharedString> = rooms.into_iter().flat_map(Room::emotes).collect();
        self.0.extract_if(|url, _| !used.contains(url)).collect()
    }
}

/// The messages of one channel, or of several.
pub struct Room {
    lines: VecDeque<Line>,
    /// How many of them show. The others come after the moment that the picture shows.
    shown: usize,
    /// The time in milliseconds up to which messages show, or none for all.
    until: Option<i64>,
    list: ListState,
    /// All messages so far, also those that are gone. Numbers of messages count from the first one.
    count: usize,
    /// The number of the message that keys act on. Chat stands still while there is one.
    cursor: Option<usize>,
    /// How many messages there were when chat began to stand still.
    read: usize,
    /// The text that is searched, in small letters.
    wanted: String,
    /// Whether it lies over a picture.
    is_over: bool,
}

impl Room {
    /// An empty room that shows the newest messages.
    pub fn new() -> Self {
        Self {
            lines: VecDeque::new(),
            shown: 0,
            until: None,
            list: ListState::new(0, ListAlignment::Bottom, px(200.0)),
            count: 0,
            cursor: None,
            read: 0,
            wanted: String::new(),
            is_over: false,
        }
    }

    /// Adds a message at the end.
    pub fn add(&mut self, line: Line) {
        self.lines.push_back(line);
        self.count += 1;
        if self.lines.len() > KEPT {
            self.lines.pop_front();
            if self.shown > 0 {
                self.shown -= 1;
                self.list.splice(0..1, 0);
            }
            self.cursor = self.cursor.map(|cursor| cursor.max(self.first()));
        }
        self.show_until(self.until);
    }

    /// Shows only messages that were sent up to `until`, in milliseconds since 1970. Returns whether that changed any.
    pub fn show_until(&mut self, until: Option<i64>) -> bool {
        self.until = until;
        let is_due = |line: &Line| until.is_none_or(|until| line.sent <= until);
        let before = self.shown;
        while self.shown > 0 && !is_due(&self.lines[self.shown - 1]) {
            self.shown -= 1;
        }
        while self.lines.get(self.shown).is_some_and(is_due) {
            self.shown += 1;
        }
        if self.shown < before {
            self.list.splice(self.shown..before, 0);
            self.cursor = self.cursor.filter(|cursor| *cursor < self.end());
            self.read = self.read.min(self.end());
        } else if self.shown > before {
            self.list.splice(before..before, self.shown - before);
        }
        self.shown != before
    }

    /// The number after the last message that shows.
    fn end(&self) -> usize {
        self.first() + self.shown
    }

    /// The addresses of the emotes in its messages.
    fn emotes(&self) -> impl Iterator<Item = &SharedString> {
        self.lines.iter().flat_map(|line| &line.pieces).filter_map(|piece| match piece {
            Piece::Emote { url, .. } => Some(url),
            Piece::Word(_) => None,
        })
    }

    /// All messages so far, also those that are gone.
    pub fn count(&self) -> usize {
        self.count
    }

    /// Marks the messages that a moderator removed.
    pub fn remove(&mut self, is_meant: impl Fn(&Line) -> bool) {
        for line in self.lines.iter_mut().filter(|line| is_meant(line)) {
            line.is_deleted = true;
        }
    }

    /// Lies over a picture, or stands beside it.
    pub fn lie_over(&mut self, is_over: bool, cx: &mut Context<Self>) {
        if self.is_over != is_over {
            self.is_over = is_over;
            cx.notify();
        }
    }

    /// The number of the oldest message that is left.
    fn first(&self) -> usize {
        self.count - self.lines.len()
    }

    /// The message with the cursor.
    pub fn picked(&self) -> Option<&Line> {
        self.lines.get(self.cursor?.checked_sub(self.first())?)
    }

    /// How many messages came since chat stands still.
    pub fn newer(&self) -> usize {
        self.cursor.map_or(0, |_| self.end() - self.read)
    }

    fn pick(&mut self, number: usize) {
        if self.shown == 0 {
            return;
        }
        if self.cursor.is_none() {
            self.read = self.end();
        }
        let number = number.clamp(self.first(), self.end() - 1);
        self.cursor = Some(number);
        self.list.scroll_to_reveal_item(number - self.first());
        // Without a place of its own, the list would go on following new messages.
        self.list.scroll_to(self.list.logical_scroll_top());
    }

    /// Moves the cursor down by `steps`, or up if they are negative. The first step puts it on the newest message.
    pub fn move_by(&mut self, steps: isize) {
        let from = self.cursor.unwrap_or(self.end());
        self.pick(from.saturating_add_signed(steps));
    }

    /// Goes to the oldest message.
    pub fn go_to_oldest(&mut self) {
        self.pick(0);
    }

    /// Goes back to the newest message and follows chat again.
    pub fn follow(&mut self) {
        self.cursor = None;
        self.wanted.clear();
        self.list.scroll_to_end();
    }

    /// Searches for a text. The cursor goes to the newest message with it.
    pub fn search(&mut self, text: &str) {
        self.wanted = text.to_lowercase();
        let newest = self.previous_match(self.end());
        newest.into_iter().for_each(|number| self.pick(number));
    }

    /// Searches for a text. The cursor goes from its message to the one before with that text.
    pub fn search_from_here(&mut self, text: &str) {
        self.wanted = text.to_lowercase();
        self.next_match(false);
    }

    fn previous_match(&self, from: usize) -> Option<usize> {
        (self.first()..from).rev().find(|number| self.matches(*number))
    }

    /// Forgets how high the messages are, after the look has changed.
    pub fn measure_again(&mut self, cx: &mut Context<Self>) {
        self.list.remeasure();
        cx.notify();
    }

    /// Goes to the next message with the searched text, toward newer or older ones.
    pub fn next_match(&mut self, is_newer: bool) {
        let from = self.cursor.unwrap_or(self.end());
        let found = if is_newer {
            (from + 1..self.end()).find(|number| self.matches(*number))
        } else {
            self.previous_match(from)
        };
        if let Some(number) = found {
            self.pick(number);
        }
    }

    fn matches(&self, number: usize) -> bool {
        let Some(line) = self.lines.get(number - self.first()) else { return false };
        !self.wanted.is_empty()
            && (line.text.to_lowercase().contains(&self.wanted) || line.name.to_lowercase() == self.wanted)
    }

    /// Which match the cursor is on, and how many there are.
    pub fn matching(&self) -> (usize, usize) {
        let found: Vec<usize> = (self.first()..self.end()).filter(|number| self.matches(*number)).collect();
        let place = found.iter().position(|number| Some(*number) == self.cursor).map_or(0, |place| place + 1);
        (place, found.len())
    }

    /// The text of the message with the cursor and of those `steps` away from it, the oldest first.
    pub fn text(&self, steps: isize) -> Option<String> {
        let from = self.cursor.or(self.end().checked_sub(1))?;
        let to = from.saturating_add_signed(steps).clamp(self.first(), self.end().checked_sub(1)?);
        let lines = (from.min(to)..=from.max(to)).filter_map(|number| self.lines.get(number - self.first()));
        let lines: Vec<String> = lines.map(|line| format!("{}: {}", line.name, line.text)).collect();
        (!lines.is_empty()).then(|| lines.join("\n"))
    }

    fn row(&self, index: usize, cx: &App) -> AnyElement {
        let look = cx.global::<Look>();
        let Some(line) = self.lines.get(index) else { return div().into_any_element() };
        let number = self.first() + index;
        let faint = if self.is_over { look.over_dim } else { look.faint };
        let mut row =
            div().w_full().px(look.padding).py(look.gap).flex().flex_wrap().items_center().gap_x(look.size * 0.27);
        if number % 2 == 1 && !self.is_over {
            row = row.bg(look.stripe);
        }
        if self.cursor == Some(number) {
            row = row.bg(look.picked).border_l_2().border_color(look.current);
        }
        if look.timestamps {
            row = row.child(div().text_color(faint).child(time_of_day(line.sent)));
        }
        if let Some(origin) = &line.origin {
            row = row.child(div().text_color(faint).child(origin.clone()));
        }
        if let Some(notice) = &line.notice {
            row = row.bg(look.alert_fill).child(div().w_full().text_color(look.alert).child(notice.clone()));
        }
        if line.pieces.is_empty() {
            return row.into_any_element();
        }
        let color = line.color.map_or(look.dim, |color| look.readable(color));
        let name = div().font(look.name_font.clone()).text_color(color);
        row = row.child(name.child(SharedString::from(format!("{}:", line.name))));
        if line.is_deleted {
            return row.child(div().text_color(faint).child("removed")).into_any_element();
        }
        row.children(self.words(line, look, cx)).into_any_element()
    }

    fn words(&self, line: &Line, look: &Look, cx: &App) -> Vec<AnyElement> {
        let images = cx.global::<Images>();
        let mut words: Vec<AnyElement> = Vec::new();
        for (place, piece) in line.pieces.iter().enumerate() {
            match piece {
                Piece::Word(word) => {
                    let is_found = !self.wanted.is_empty() && word.to_lowercase().contains(&self.wanted);
                    let mut text = div().min_w_0().child(word.clone());
                    if is_found {
                        text = text.bg(look.alert).text_color(look.panel);
                    }
                    words.push(text.into_any_element());
                }
                Piece::Emote { name, url, is_stacked } => {
                    let id = SharedString::from(format!("{}-{place}", line.id));
                    let emote = match images.0.get(url) {
                        Some(image) => img(image.clone()).id(id).h(look.emote).into_any_element(),
                        None => div().child(name.clone()).into_any_element(),
                    };
                    match words.pop_if(|_| *is_stacked) {
                        Some(below) => {
                            let above = div().absolute().inset_0().flex().justify_center().child(emote);
                            words.push(div().relative().child(below).child(above).into_any_element());
                        }
                        None => words.push(emote),
                    }
                }
            }
        }
        words
    }
}

impl Render for Room {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = cx.global::<Look>();
        let room = cx.entity();
        let rows = list(self.list.clone(), move |index, _, cx| {
            let number = room.read(cx).first() + index;
            let pick = {
                let room = room.clone();
                move |_: &gpui::MouseDownEvent, _: &mut Window, cx: &mut App| {
                    room.update(cx, |room, cx| {
                        room.pick(number);
                        cx.notify();
                    });
                }
            };
            div().w_full().on_mouse_down(MouseButton::Left, pick).child(room.read(cx).row(index, cx)).into_any_element()
        });
        div()
            .size_full()
            .text_color(if self.is_over { look.over_text } else { look.text })
            .font(look.font.clone())
            .text_size(look.size)
            .line_height(look.line_height)
            .child(rows.size_full())
    }
}

/// Hours and minutes in the time zone of the computer.
fn time_of_day(milliseconds: i64) -> SharedString {
    chrono::DateTime::from_timestamp_millis(milliseconds)
        .map(|time| time.with_timezone(&chrono::Local).format("%H:%M").to_string())
        .unwrap_or_default()
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn room(texts: impl IntoIterator<Item = String>) -> Room {
        let mut room = Room::new();
        texts.into_iter().for_each(|text| room.add(line(text)));
        room
    }

    fn line(text: String) -> Line {
        Line {
            origin: None,
            id: text.clone(),
            chatter: "1".to_owned(),
            name: "nightferry".into(),
            color: None,
            notice: None,
            pieces: Vec::new(),
            text,
            sent: 0,
            is_deleted: false,
        }
    }

    #[test]
    fn chat_goes_back_with_the_picture() {
        let mut room = Room::new();
        for sent in 0..5 {
            room.add(Line { sent, ..line(sent.to_string()) });
        }
        room.show_until(Some(2));
        assert_eq!(room.text(0).as_deref(), Some("nightferry: 2"));
        room.add(Line { sent: 5, ..line("5".to_owned()) });
        assert_eq!(room.text(0).as_deref(), Some("nightferry: 2"));
        assert_eq!(room.list.item_count(), 3);
        room.show_until(Some(4));
        assert_eq!(room.text(0).as_deref(), Some("nightferry: 4"));
        room.show_until(None);
        assert_eq!((room.text(0).as_deref(), room.list.item_count()), (Some("nightferry: 5"), 6));
    }

    #[test]
    fn an_emote_goes_with_the_last_message_that_has_it() {
        let emote = |url: &'static str| Piece::Emote { name: "wave".into(), url: url.into(), is_stacked: false };
        let with = |url| Line { pieces: vec![emote(url)], ..line(String::new()) };
        let image = || Arc::new(Image::from_bytes(gpui::ImageFormat::Png, Vec::new()));
        let mut images = Images(["old", "new"].map(|url| (url.into(), image())).into());
        let (mut first, mut second) = (Room::new(), Room::new());
        first.add(with("old"));
        second.add(with("new"));
        assert!(images.take_unused([&first, &second]).is_empty());

        (0..KEPT).for_each(|_| first.add(line(String::new())));
        let unused = images.take_unused([&first, &second]);
        assert_eq!(unused.iter().map(|(url, _)| url.as_ref()).collect::<Vec<_>>(), ["old"]);
        assert!(images.0.contains_key("new"));
    }

    fn picked(room: &Room) -> &str {
        room.picked().map_or("", |line| &line.text)
    }

    #[test]
    fn chat_stands_still_while_the_viewer_reads_back() {
        let mut room = room((0..5).map(|number| number.to_string()));
        assert_eq!(room.newer(), 0);
        room.move_by(-1);
        assert_eq!(picked(&room), "4");
        room.move_by(-2);
        assert_eq!(picked(&room), "2");
        room.add(line("5".to_owned()));
        assert_eq!((picked(&room), room.newer()), ("2", 1));
        room.move_by(99);
        assert_eq!(picked(&room), "5");
        room.follow();
        assert_eq!((picked(&room), room.newer()), ("", 0));
    }

    #[test]
    fn the_cursor_survives_when_old_messages_go() {
        let mut room = room((0..KEPT).map(|number| number.to_string()));
        room.go_to_oldest();
        assert_eq!(picked(&room), "0");
        room.add(line("new".to_owned()));
        assert_eq!(picked(&room), "1");
        assert_eq!(room.lines.len(), KEPT);
    }

    #[test]
    fn searching_goes_from_new_to_old() {
        let mut room = room(["Boss one", "no", "the BOSS", "no"].map(str::to_owned));
        room.search("boss");
        assert_eq!((picked(&room), room.matching()), ("the BOSS", (2, 2)));
        room.next_match(false);
        assert_eq!((picked(&room), room.matching()), ("Boss one", (1, 2)));
        room.next_match(true);
        assert_eq!(picked(&room), "the BOSS");
    }

    #[test]
    fn copying_takes_the_messages_in_order() {
        let mut room = room(["a", "b", "c"].map(str::to_owned));
        room.move_by(-1);
        assert_eq!(room.text(0).expect("a text"), "nightferry: c");
        assert_eq!(room.text(-1).expect("a text"), "nightferry: b\nnightferry: c");
        assert_eq!(room.text(-9).expect("a text").lines().count(), 3);
    }
}
