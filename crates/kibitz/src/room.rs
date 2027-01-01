//! The messages of a chat on screen, and the cursor that moves through them.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, Div, Entity, EventEmitter, FontWeight, Global, Image, InteractiveElement, IntoElement,
    ListAlignment, ListState, MouseButton, ParentElement, Pixels, Render, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Window, div, img, list, px,
};
use twitch::emotes::Provider;

use crate::app::labels::{Clickable, Target, clickable};
use crate::app::player::{Area, remember};
use crate::badges::is_shown;
use crate::chat::{Line, Piece, address};
use crate::filter::{Filter, Verdict};
use crate::hint;
use crate::icons::{Icon, icon};
use crate::keys::Command;
use crate::moving::Moving;
use crate::settings::{ANIMATE, DELETED, EMOTES_FROM, KEPT_MESSAGES, LAST_READ, Settings};
use crate::theme::Theme;

/// What the viewer did with a message.
pub enum Click {
    /// They clicked on the name of its author.
    Chatter,
    /// They clicked on the button that copies it.
    Copy,
}

impl EventEmitter<Click> for Room {}

/// Whose messages a room has, and how each one says where it is from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Those of one channel.
    Single,
    /// Those of all channels, with the number of the channel.
    Shared,
    /// Mentions, with the channel and the time above each.
    Mentions,
}

/// The images of the emotes in all messages on hand, by their address.
#[derive(Default)]
pub struct Images(pub HashMap<SharedString, Arc<Image>>);

impl Global for Images {}

impl Images {
    /// Takes out the images that none of `rooms` has a message for.
    pub fn take_unused(&mut self, used: &HashSet<SharedString>) -> Vec<(SharedString, Arc<Image>)> {
        self.0.extract_if(|url, _| !used.contains(url)).collect()
    }
}

/// Frees the decoded pictures of images, which GPUI keeps for good. One that shows again is decoded anew.
pub fn drop_decoded(images: Vec<Arc<Image>>, cx: &mut gpui::App) {
    for window in cx.windows() {
        let dropped = window.update(cx, |_, window, cx| {
            for image in &images {
                if let Some(decoded) = image.clone().get_render_image(window, cx) {
                    window.drop_image(decoded).ok();
                }
            }
        });
        if let Err(error) = dropped {
            log::warn!("emotes stay in memory: {error:#}");
        }
    }
    images.into_iter().for_each(|image| image.remove_asset(cx));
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
    /// Whether new messages wait.
    is_held: bool,
    /// How many messages there were when chat began to stand still.
    read: usize,
    /// The number of the message at the other end, while the viewer picks several.
    anchor: Option<usize>,
    /// The number after the last message that showed when the viewer went away.
    left_at: Option<usize>,
    /// The text that is searched, in small letters.
    wanted: String,
    /// Whether it lies over a picture.
    is_over: bool,
    kind: Kind,
    /// The names of the open channels in their order.
    channels: Vec<SharedString>,
    /// Whether messages that a moderator removed do not show.
    hides_deleted: bool,
    /// Where the message with the cursor is on screen.
    pub cursor_area: Area,
    /// Where the messages are that show.
    pub clickable: Clickable,
}

impl Room {
    /// An empty room that shows the newest messages.
    pub fn new(kind: Kind) -> Self {
        Self {
            lines: VecDeque::new(),
            shown: 0,
            until: None,
            list: ListState::new(0, ListAlignment::Bottom, px(200.0)),
            count: 0,
            cursor: None,
            is_held: false,
            read: 0,
            anchor: None,
            left_at: None,
            wanted: String::new(),
            is_over: false,
            kind,
            channels: Vec::new(),
            hides_deleted: false,
            cursor_area: Area::default(),
            clickable: Clickable::default(),
        }
    }

    /// Adds a message at the end. Beyond `kept` of them, the oldest one goes.
    ///
    /// What the viewer wrote, and what Twitch says to that, does not wait for the picture.
    pub fn add(&mut self, mut line: Line, kept: usize) {
        match self.until.filter(|until| line.concerns_the_viewer() && line.sent > *until) {
            Some(until) => {
                line.sent = until;
                self.lines.insert(self.shown, line);
            }
            None => self.lines.push_back(line),
        }
        self.count += 1;
        while self.lines.len() > kept {
            self.lines.pop_front();
            if self.shown > 0 {
                self.shown -= 1;
                self.list.splice(0..1, 0);
            }
            for number in [&mut self.cursor, &mut self.anchor].into_iter().flatten() {
                *number = (*number).max(self.count - self.lines.len());
            }
        }
        self.show_until(self.until);
    }

    /// Forgets all messages.
    pub fn clear(&mut self) {
        self.list.splice(0..self.shown, 0);
        self.lines.clear();
        (self.shown, self.count, self.read) = (0, 0, 0);
        (self.cursor, self.anchor, self.left_at) = (None, None, None);
    }

    /// The messages that were sent between two times in milliseconds since 1970.
    pub fn between(&self, from: i64, to: i64) -> impl Iterator<Item = &Line> {
        self.lines.iter().filter(move |line| (from..=to).contains(&line.sent))
    }

    /// Adds messages from before the first one. They come in order, and some may be here already.
    pub fn add_past(&mut self, past: Vec<Line>) {
        let first = self.lines.front().map_or(i64::MAX, |line| line.sent);
        let known: HashSet<&str> = self.lines.iter().map(|line| line.id.as_str()).collect();
        let is_new = |line: &Line| line.sent <= first && !known.contains(line.id.as_str());
        let past: Vec<Line> = past.into_iter().filter(is_new).collect();
        let added = past.len();
        past.into_iter().rev().for_each(|line| self.lines.push_front(line));
        self.count += added;
        self.read += added;
        for number in [&mut self.cursor, &mut self.anchor, &mut self.left_at].into_iter().flatten() {
            *number += added;
        }
        if self.shown > 0 {
            self.shown += added;
            self.list.splice(0..0, added);
        }
        self.show_until(self.until);
    }

    /// Asks again what the rules say about every message.
    pub fn judge(&mut self, verdict: impl Fn(&Line) -> Verdict) {
        self.lines.iter_mut().for_each(|line| line.verdict = verdict(line));
        self.list.remeasure();
    }

    /// Shows only messages that were sent up to `until`, in milliseconds since 1970. Returns whether that changed any.
    pub fn show_until(&mut self, until: Option<i64>) -> bool {
        self.until = until;
        if self.is_held {
            return false;
        }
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
            self.anchor = self.anchor.filter(|anchor| *anchor < self.end());
            self.read = self.read.min(self.end());
        } else if self.shown > before {
            // At its end, the list follows new messages. A place by pixels holds what the viewer reads.
            if self.cursor.is_some() && self.list.logical_scroll_top().item_ix >= self.list.item_count() {
                self.list.scroll_by(-(self.list.viewport_bounds().size.height + px(1.0)));
            }
            self.list.splice(before..before, self.shown - before);
        }
        self.shown != before
    }

    /// The number after the last message that shows.
    fn end(&self) -> usize {
        self.first() + self.shown
    }

    /// The addresses of the images in its messages.
    pub fn images(&self) -> impl Iterator<Item = SharedString> {
        let emotes = self.lines.iter().flat_map(|line| &line.pieces).filter_map(|piece| match piece {
            Piece::Emote { url, .. } | Piece::Emoji { url, .. } => Some(url.clone()),
            _ => None,
        });
        emotes.chain(self.lines.iter().flat_map(|line| &line.badges).map(|badge| badge.url.clone().into()))
    }

    /// The names of those who wrote lately, the last one first.
    pub fn chatters(&self) -> Vec<SharedString> {
        let mut known = HashSet::new();
        let names = self.lines.iter().rev().map(|line| &line.name).filter(|name| !name.is_empty());
        names.filter(|name| known.insert(*name)).cloned().collect()
    }

    /// The messages of the account with this number, the oldest first.
    pub fn messages_of(&self, chatter: &str) -> Vec<&Line> {
        self.lines.iter().take(self.shown).filter(|line| line.chatter == chatter).collect()
    }

    /// The first address in the message at `index`, if that shows.
    fn link(&self, index: usize) -> Option<String> {
        let line = self.lines.get(index).filter(|line| !self.is_hidden(line))?;
        line.pieces.iter().find_map(|piece| match piece {
            Piece::Link(link) => address(link),
            _ => None,
        })
    }

    /// The address in the message with the cursor, or else the last one that shows.
    pub fn nearest_link(&self) -> Option<String> {
        let from = self.cursor.map_or(self.shown, |cursor| cursor + 1 - self.first());
        (0..from).rev().find_map(|index| self.link(index))
    }

    /// How many of its messages a rule is about.
    pub fn count_of(&self, rule: &Filter, channel: &str, own_name: Option<&str>) -> usize {
        self.lines.iter().filter(|line| rule.fits(line, channel, own_name)).count()
    }

    /// Notes that the viewer goes away. A line shows where new messages begin when they are back.
    pub fn leave(&mut self) {
        self.left_at = Some(self.end());
    }

    /// Starts to pick messages at the cursor, or stops.
    pub fn pick_several(&mut self) {
        if self.anchor.take().is_none() {
            if self.cursor.is_none() {
                self.move_by(-1);
            }
            self.anchor = self.cursor;
        }
    }

    /// Whether the viewer picks several messages.
    pub fn is_picking(&self) -> bool {
        self.anchor.is_some()
    }

    /// The text of the messages that were picked, the oldest first. Then the picking is over.
    pub fn take_picked(&mut self) -> Option<String> {
        let anchor = self.anchor.take()?;
        self.text_between(anchor, self.cursor?)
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

    /// Learns which channels are open, for the numbers in front of messages.
    pub fn know_channels(&mut self, channels: Vec<SharedString>, cx: &mut Context<Self>) {
        if self.channels != channels {
            self.channels = channels;
            cx.notify();
        }
    }

    /// The text that is searched.
    pub fn searched(&self) -> SharedString {
        self.wanted.clone().into()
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
        self.cursor.map_or(0, |_| (self.read..self.end()).filter(|number| self.shows(*number)).count())
    }

    /// Puts the cursor on the message with this number.
    pub fn pick(&mut self, number: usize) {
        if self.shown == 0 {
            return;
        }
        if self.cursor.is_none() {
            self.read = self.end();
        }
        let number = number.clamp(self.first(), self.end() - 1);
        self.cursor = Some(number);
        self.list.scroll_to_reveal_item(number - self.first());
    }

    /// Moves the cursor down by `steps`, or up if they are negative. The first step puts it on the newest message.
    pub fn move_by(&mut self, steps: isize) {
        let next = match self.cursor {
            Some(cursor) => self.away_from(cursor, steps),
            None => self.away_from(self.end(), steps.min(-1)),
        };
        next.into_iter().for_each(|number| self.pick(number));
    }

    /// The number of the message that is `steps` below another one, or above it if they are negative. Messages that do
    /// not show do not count. Where there are fewer of them, it is the last one.
    fn away_from(&self, number: usize, steps: isize) -> Option<usize> {
        let shows = |number: &usize| self.shows(*number);
        if steps < 0 {
            (self.first()..number).rev().filter(shows).take(steps.unsigned_abs()).last()
        } else {
            (number + 1..self.end()).filter(shows).take(steps.unsigned_abs()).last()
        }
    }

    /// Goes to the oldest message.
    pub fn go_to_oldest(&mut self) {
        let oldest = (self.first()..self.end()).find(|number| self.shows(*number));
        oldest.into_iter().for_each(|number| self.pick(number));
    }

    /// Goes back to the newest message and follows chat again.
    pub fn follow(&mut self) {
        self.cursor = None;
        self.anchor = None;
        self.wanted.clear();
        self.list.scroll_to_end();
    }

    /// Lets new messages wait until `release`, so that nothing on screen moves.
    pub fn hold(&mut self) {
        self.is_held = true;
    }

    /// Shows the messages that waited.
    pub fn release(&mut self) {
        self.is_held = false;
        self.show_until(self.until);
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

    /// Forgets how high the messages are, after the theme has changed.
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
            && !self.is_hidden(line)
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
        let from = self.cursor.or_else(|| self.away_from(self.end(), -1))?;
        self.text_between(from, self.away_from(from, steps).unwrap_or(from))
    }

    /// The text of the messages from one number to another one, the oldest first. Several have the names of their
    /// authors. One alone has none, so that it can be written again.
    fn text_between(&self, one: usize, other: usize) -> Option<String> {
        let lines = (one.min(other)..=one.max(other)).filter(|number| self.shows(*number));
        let lines: Vec<&Line> = lines.map(|number| &self.lines[number - self.first()]).collect();
        if let [line] = lines[..] {
            return Some(line.content().to_owned());
        }
        let with_name = |line: &&Line| match line.text.as_str() {
            "" => line.content().to_owned(),
            text => format!("{}: {text}", line.name),
        };
        (!lines.is_empty()).then(|| lines.iter().map(with_name).collect::<Vec<_>>().join("\n"))
    }

    /// Whether a rule or a moderator took a message away.
    fn is_hidden(&self, line: &Line) -> bool {
        line.verdict == Verdict::Hide || line.is_deleted && self.hides_deleted
    }

    /// Whether the message with this number is there to be seen.
    fn shows(&self, number: usize) -> bool {
        let index = number.checked_sub(self.first()).filter(|index| *index < self.shown);
        index.is_some_and(|index| !self.is_hidden(&self.lines[index]))
    }

    /// Whether the message with this number is among those that the viewer picks.
    fn is_picked(&self, number: usize) -> bool {
        match (self.anchor, self.cursor) {
            (Some(anchor), Some(cursor)) => (anchor.min(cursor)..=anchor.max(cursor)).contains(&number),
            _ => self.cursor == Some(number),
        }
    }

    fn row(&self, index: usize, room: &Entity<Self>, cx: &App) -> AnyElement {
        let (theme, settings) = (cx.global::<Theme>(), cx.global::<Settings>());
        let Some(line) = self.lines.get(index).filter(|line| !self.is_hidden(line)) else {
            return div().into_any_element();
        };
        let number = self.first() + index;
        let (dim, faint) = if self.is_over { (theme.over_dim, theme.over_dim) } else { (theme.dim, theme.faint) };
        let edged =
            |row: Div, width: f32, color| row.pl(theme.padding - px(width)).border_l(px(width)).border_color(color);
        let mut row = div().w_full().px(theme.padding).py(theme.gap).flex().flex_wrap().items_center();
        row = row.gap_x(word_gap(theme));
        if number % 2 == 1 && !self.is_over {
            row = row.bg(theme.stripe);
        }
        if line.verdict >= Verdict::Highlight && self.kind != Kind::Mentions {
            let fill = if self.is_over { theme.alert.opacity(0.2) } else { theme.alert_fill };
            row = edged(row, 2.0, theme.alert).bg(fill);
        } else if line.is_first {
            row = edged(row, 2.0, dim);
        } else if line.notice.is_some() {
            row = edged(row, 2.0, faint);
        }
        if self.is_picked(number) {
            let fill = if self.is_over { theme.over_text.opacity(0.15) } else { theme.picked };
            row = edged(row, 3.0, theme.current).bg(fill);
        }
        if self.left_at == Some(number) && index > 0 && settings.is_on(&LAST_READ) {
            row = row.border_t_1().border_color(theme.alert);
        }
        let small = || div().w_full().truncate().text_size(theme.size - px(1.0)).text_color(faint);
        let origin = line.origin.as_ref();
        if let Some(origin) = origin.filter(|_| self.kind == Kind::Mentions) {
            row = row.child(small().child(format!("{origin}, {}", time_of_day(line.sent, "%H:%M"))));
        }
        if let Some((name, text)) = &line.answers {
            row = row.child(small().child(SharedString::from(format!("to {name}: {text}"))));
        }
        if !theme.time_format.is_empty() && self.kind != Kind::Mentions {
            row = row.child(div().text_color(faint).child(time_of_day(line.sent, &theme.time_format)));
        }
        let place = origin.and_then(|origin| self.channels.iter().position(|channel| channel == origin));
        if let Some(place) = place.filter(|_| self.kind == Kind::Shared) {
            let number = div().flex_none().min_w(theme.scaled(15.0)).px(px(3.0)).flex().justify_center();
            let number =
                number.text_size(theme.scaled(11.0)).line_height(theme.scaled(15.0)).font_weight(FontWeight::SEMIBOLD);
            row = row.child(number.text_color(theme.dim).bg(theme.picked).child((place + 1).to_string()));
        }
        if let Some(notice) = &line.notice {
            let is_alone = self.kind != Kind::Shared && theme.time_format.is_empty();
            let text = div().min_w_0().text_color(dim).child(notice.clone());
            row = row.child(if is_alone { text.w_full() } else { text.flex_1() });
            if !line.pieces.is_empty() {
                row = row.child(div().w_full());
            }
        }
        if line.pieces.is_empty() {
            return row.into_any_element();
        }
        row = row.children(self.badges(line, theme, settings, cx));
        let color = theme.name_color(line.color);
        let text = if line.is_action { line.name.clone() } else { format!("{}:", line.name).into() };
        let name = div()
            .id(("name", number))
            .debug_selector(|| "author".to_owned())
            .min_w_0()
            .font(theme.name_font.clone())
            .text_size(theme.size + theme.name_growth)
            .text_color(color)
            .cursor_pointer()
            .hover(|name| name.underline())
            .child(text)
            .on_click({
                let room = room.clone();
                move |_, _, cx| room.update(cx, |_, cx| cx.emit(Click::Chatter))
            });
        row = row.child(name);
        if line.is_action {
            row = row.italic();
        }
        if is_struck(line, settings) {
            row = row.text_color(faint);
        }
        row.children(self.words(line, theme, settings, cx)).into_any_element()
    }

    fn badges(&self, line: &Line, theme: &Theme, settings: &Settings, cx: &App) -> Vec<AnyElement> {
        let images = cx.global::<Images>();
        let badges = line.badges.iter().enumerate().filter(|(_, badge)| is_shown(badge, settings));
        let drawn = badges.filter_map(|(place, badge)| {
            let image = images.0.get(badge.url.as_str())?;
            let behind = badge.background.as_deref().and_then(|color| gpui::Rgba::try_from(color).ok());
            let title = SharedString::from(badge.title.clone());
            let mut frame = div()
                .id(SharedString::from(format!("{}-badge-{place}", line.id)))
                .flex_none()
                .tooltip(hint::with_image(image.clone(), title, None))
                .child(img(image.clone()).size(theme.badge));
            if let Some(behind) = behind {
                frame = frame.bg(behind);
            }
            Some(frame.into_any_element())
        });
        drawn.collect()
    }

    fn words(&self, line: &Line, theme: &Theme, settings: &Settings, cx: &App) -> Vec<AnyElement> {
        let images = cx.global::<Images>();
        let services = settings.words(&EMOTES_FROM);
        let is_wanted =
            |from: &Provider| *from == Provider::Twitch || services.iter().any(|service| service == from.label());
        let is_struck = is_struck(line, settings);
        let mut words: Vec<AnyElement> = Vec::new();
        for (place, piece) in line.pieces.iter().enumerate() {
            let id = || SharedString::from(format!("{}-{place}", line.id));
            match piece {
                Piece::Emote { name, url, from, is_stacked } if is_wanted(from) => {
                    let emote = match images.0.get(url) {
                        Some(image) => {
                            let hint = hint::with_image(image.clone(), name.clone(), Some(from.label().into()));
                            let image = match settings.is_on(&ANIMATE) {
                                true => Moving { image: image.clone(), height: theme.emote, most_width: None }
                                    .into_any_element(),
                                false => img(image.clone()).h(theme.emote).into_any_element(),
                            };
                            div().id(id()).child(image).tooltip(hint).into_any_element()
                        }
                        None => div().child(name.clone()).into_any_element(),
                    };
                    match words.pop_if(|_| *is_stacked) {
                        Some(below) => words.push(stacked(below, emote).into_any_element()),
                        None => words.push(emote),
                    }
                }
                Piece::Emoji { text, url } => words.push(match images.0.get(url) {
                    Some(image) => img(image.clone()).size(theme.size * 1.4).into_any_element(),
                    None => div().child(text.clone()).into_any_element(),
                }),
                Piece::Word(word) | Piece::Name(word) | Piece::Link(word) | Piece::Emote { name: word, .. } => {
                    let is_found = !self.wanted.is_empty() && word.to_lowercase().contains(&self.wanted);
                    let is_plain = matches!(piece, Piece::Word(_)) && !is_found && !is_struck;
                    // Only a long word needs a box, to break in it. Boxes for all words cost a fifth of the time to draw.
                    if is_plain && word.len() < LONG_WORD {
                        words.push(word.clone().into_any_element());
                        continue;
                    }
                    let is_last = place + 1 == line.pieces.len();
                    let mut text = match is_struck {
                        // The space belongs to the word, so that the line goes on to the next one.
                        true if !is_last => div().mr(-word_gap(theme)).child(format!("{word}\u{a0}")),
                        _ => div().child(word.clone()),
                    };
                    text = text.min_w_0();
                    if is_struck {
                        text = text.line_through();
                    }
                    if is_found {
                        text = text.bg(theme.alert).text_color(theme.panel);
                    }
                    words.push(match piece {
                        Piece::Name(_) => text.font_weight(FontWeight::SEMIBOLD).into_any_element(),
                        Piece::Link(link) => {
                            let address = address(link).unwrap_or_default();
                            text.id(id())
                                .underline()
                                .cursor_pointer()
                                .on_click(move |_, _, cx| cx.open_url(&address))
                                .into_any_element()
                        }
                        _ => text.into_any_element(),
                    });
                }
            }
        }
        words
    }
}

/// Copies the message with the cursor. It shows while the mouse is over that message, and covers the end of its first line.
fn copy_button(room: Entity<Room>, theme: &Theme) -> Stateful<Div> {
    div()
        .id("copy-message")
        .absolute()
        .top_0()
        .right_0()
        .h(theme.line_height + theme.gap * 2.0)
        .px(theme.scaled(9.0))
        .flex()
        .items_center()
        .bg(theme.key)
        .text_color(theme.dim)
        .cursor_pointer()
        .invisible()
        .group_hover(MESSAGE, |button| button.visible())
        .hover(|button| button.text_color(theme.text))
        .tooltip(hint::with_name(Command::CopyMessage.does()))
        .child(div().debug_selector(|| "copy the message".to_owned()).child(icon(Icon::Copy, theme.scaled(14.0))))
        .on_click(move |_, _, cx| room.update(cx, |_, cx| cx.emit(Click::Copy)))
}

/// What belongs to one message, for what shows while the mouse is over that.
const MESSAGE: &str = "message";

/// Two emotes, one on top of the other. Both take the width of the wider one.
fn stacked(below: AnyElement, above: AnyElement) -> Div {
    let place = |emote| div().col_start(1).row_start(1).flex().justify_center().items_center().child(emote);
    div().grid().child(place(below)).child(place(above))
}

/// The length in bytes from which a word may be wider than chat.
const LONG_WORD: usize = 24;

/// The room between two words.
fn word_gap(theme: &Theme) -> Pixels {
    theme.size * 0.27
}

/// Whether a message is struck through because a moderator deleted it.
fn is_struck(line: &Line, settings: &Settings) -> bool {
    line.is_deleted && settings.text(&DELETED) != "shown"
}

impl Render for Room {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.clickable.borrow_mut().clear();
        self.hides_deleted = cx.global::<Settings>().text(&DELETED) == "hidden";
        let theme = cx.global::<Theme>();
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
            let shown = room.read(cx);
            let target = shown.link(index).map_or(Target::Message(number), Target::Link);
            let area = clickable(&shown.clickable, target);
            let row = shown.row(index, &room, cx);
            let has_cursor = shown.cursor == Some(number);
            let cursor = has_cursor.then(|| remember(&shown.cursor_area));
            let copy = has_cursor.then(|| copy_button(room.clone(), cx.global()));
            div()
                .group(MESSAGE)
                .relative()
                .children(cursor)
                .w_full()
                .child(area)
                .on_mouse_down(MouseButton::Left, pick.clone())
                .on_mouse_down(MouseButton::Right, pick)
                .child(row)
                .children(copy)
                .into_any_element()
        });
        div()
            .size_full()
            .text_color(if self.is_over { theme.over_text } else { theme.text })
            .font(theme.font.clone())
            .text_size(theme.size)
            .line_height(theme.line_height)
            .child(rows.size_full())
    }
}

/// How many messages a room keeps.
pub fn kept_messages(cx: &App) -> usize {
    cx.global::<Settings>().amount(&KEPT_MESSAGES) as usize
}

/// The time of day in the time zone of the computer.
pub fn time_of_day(milliseconds: i64, format: &str) -> SharedString {
    chrono::DateTime::from_timestamp_millis(milliseconds)
        .map(|time| time.with_timezone(&chrono::Local).format(format).to_string())
        .unwrap_or_default()
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEPT: usize = 5000;

    fn room(texts: impl IntoIterator<Item = String>) -> Room {
        let mut room = Room::new(Kind::Single);
        texts.into_iter().for_each(|text| room.add(line(text), KEPT));
        room
    }

    fn line(text: String) -> Line {
        Line { id: text.clone(), chatter: "1".to_owned(), name: "nightferry".into(), text, ..Line::default() }
    }

    #[test]
    fn messages_from_before_go_first() {
        let sent = |sent: i64| Line { sent, ..line(sent.to_string()) };
        let mut room = Room::new(Kind::Single);
        [5, 6, 7].into_iter().for_each(|time| room.add(sent(time), KEPT));
        room.move_by(-2);
        room.leave();
        room.add_past([3, 4, 5].map(sent).to_vec());
        assert_eq!((room.lines.len(), room.shown, room.list.item_count()), (5, 5, 5));
        assert_eq!(picked(&room), "6");
        room.add(sent(8), KEPT);
        assert_eq!((room.left_at, room.newer()), (Some(5), 1));
        room.show_until(Some(3));
        assert_eq!(room.text(0).as_deref(), Some("3"));
    }

    #[test]
    fn several_messages_are_picked() {
        let mut room = room(["a", "b", "c", "d"].map(str::to_owned));
        room.move_by(-2);
        room.pick_several();
        room.move_by(-2);
        assert!(room.is_picking() && room.is_picked(1) && !room.is_picked(3));
        assert_eq!(room.take_picked().as_deref(), Some("nightferry: a\nnightferry: b\nnightferry: c"));
        assert!(!room.is_picking());
    }

    #[test]
    fn the_cursor_skips_hidden_messages() {
        let mut room = room(["a", "bot", "c"].map(str::to_owned));
        room.judge(|line| if line.text == "bot" { Verdict::Hide } else { Verdict::Plain });
        room.move_by(-2);
        assert_eq!(picked(&room), "a");
        room.move_by(1);
        assert_eq!(picked(&room), "c");
        room.search("bot");
        assert_eq!(room.matching().1, 0);
    }

    #[test]
    fn keys_pass_what_does_not_show() {
        let spam = "bot https://spam.example";
        let mut room = room([spam, "a", spam, "gone", "b", spam].map(str::to_owned));
        let judge = |room: &mut Room| {
            room.judge(|line| if line.text == spam { Verdict::Hide } else { Verdict::Plain });
            room.remove(|line| line.text == "gone");
        };
        judge(&mut room);
        room.lines.iter_mut().filter(|line| line.text == spam).for_each(|line| {
            line.pieces = vec![Piece::Link("https://spam.example".into())];
        });
        room.hides_deleted = true;
        assert_eq!((room.text(0).as_deref(), room.nearest_link()), (Some("b"), None));
        room.go_to_oldest();
        assert_eq!(picked(&room), "a");
        assert_eq!(room.text(1).as_deref(), Some("nightferry: a\nnightferry: b"));
        room.move_by(1);
        assert_eq!(picked(&room), "b");
        room.move_by(-1);
        assert_eq!(picked(&room), "a");
        room.pick_several();
        room.move_by(99);
        assert_eq!(room.take_picked().as_deref(), Some("nightferry: a\nnightferry: b"));
        [spam, "c"].into_iter().for_each(|text| room.add(line(text.to_owned()), KEPT));
        judge(&mut room);
        assert_eq!(room.newer(), 1);
        room.search("gone");
        assert_eq!(room.matching().1, 0);
    }

    #[test]
    fn chat_goes_back_with_the_picture() {
        let mut room = Room::new(Kind::Single);
        for sent in 0..5 {
            room.add(Line { sent, ..line(sent.to_string()) }, KEPT);
        }
        room.show_until(Some(2));
        assert_eq!(room.text(0).as_deref(), Some("2"));
        room.add(Line { sent: 5, ..line("5".to_owned()) }, KEPT);
        assert_eq!(room.text(0).as_deref(), Some("2"));
        assert_eq!(room.list.item_count(), 3);
        room.show_until(Some(4));
        assert_eq!(room.text(0).as_deref(), Some("4"));
        room.show_until(None);
        assert_eq!((room.text(0).as_deref(), room.list.item_count()), (Some("5"), 6));
    }

    #[test]
    fn what_the_viewer_writes_shows_at_once() {
        let mut room = Room::new(Kind::Single);
        for sent in 0..5 {
            room.add(Line { sent, ..line(sent.to_string()) }, KEPT);
        }
        room.show_until(Some(2));
        let id = "local-1".to_owned();
        room.add(Line { id, sent: 6, ..line("mine".to_owned()) }, KEPT);
        assert_eq!(room.text(0).as_deref(), Some("mine"));
        // Twitch may say that it did not take the message.
        room.add(Line { sent: 7, notice: Some("Slow mode".into()), ..Line::default() }, KEPT);
        assert_eq!((room.shown, room.list.item_count()), (5, 5));
        room.show_until(Some(4));
        let order: Vec<_> = room.lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!((order, room.shown), (vec!["0", "1", "2", "mine", "", "3", "4"], 7));
        room.show_until(Some(1));
        assert_eq!(room.shown, 2, "it goes back with the picture");
    }

    #[test]
    fn an_emote_goes_with_the_last_message_that_has_it() {
        let emote = |url: &'static str| Piece::Emote {
            name: "wave".into(),
            url: url.into(),
            from: Provider::Bttv,
            is_stacked: false,
        };
        let with = |url| Line { pieces: vec![emote(url)], ..line(String::new()) };
        let image = || Arc::new(Image::from_bytes(gpui::ImageFormat::Png, Vec::new()));
        let mut images = Images(["old", "new"].map(|url| (url.into(), image())).into());
        let (mut first, mut second) = (Room::new(Kind::Single), Room::new(Kind::Single));
        first.add(with("old"), KEPT);
        second.add(with("new"), KEPT);
        assert!(images.take_unused(&first.images().chain(second.images()).collect()).is_empty());

        (0..KEPT).for_each(|_| first.add(line(String::new()), KEPT));
        let unused = images.take_unused(&first.images().chain(second.images()).collect());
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
        room.add(line("5".to_owned()), KEPT);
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
        room.add(line("new".to_owned()), KEPT);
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
        assert_eq!(room.text(0).expect("a text"), "c", "its words alone can be written again");
        assert_eq!(room.text(-1).expect("a text"), "nightferry: b\nnightferry: c");
        assert_eq!(room.text(-9).expect("a text").lines().count(), 3);
        room.pick_several();
        assert_eq!(room.take_picked().as_deref(), Some("c"));
    }

    #[test]
    fn what_twitch_says_can_be_copied() {
        let mut room = room(["a"].map(str::to_owned));
        room.add(Line { notice: Some("nightferry subscribed".into()), ..line(String::new()) }, KEPT);
        assert_eq!(room.text(0).as_deref(), Some("nightferry subscribed"));
        assert_eq!(room.text(-1).as_deref(), Some("nightferry: a\nnightferry subscribed"));
    }

    #[test]
    fn keys_do_nothing_in_a_chat_that_shows_no_messages() {
        let press_all = |room: &mut Room| {
            for steps in [-5, -1, 0, 1, 5] {
                room.move_by(steps);
                assert_eq!(room.text(steps), None);
            }
            room.pick_several();
            room.search("a");
            room.next_match(true);
            room.next_match(false);
            room.go_to_oldest();
            assert_eq!((room.take_picked(), room.nearest_link(), room.matching()), (None, None, (0, 0)));
        };
        press_all(&mut room([]));
        let mut before_all = room([]);
        for number in 0..5 {
            before_all.add(Line { sent: 100, ..line(number.to_string()) }, 3);
        }
        before_all.show_until(Some(1));
        assert!(before_all.first() > 0);
        press_all(&mut before_all);
    }

    #[test]
    fn new_messages_wait_while_a_chat_is_held() {
        let mut room = room(["a"].map(str::to_owned));
        room.hold();
        room.add(line("b".to_owned()), KEPT);
        assert_eq!(room.end(), 1);
        room.release();
        assert_eq!(room.end(), 2);
    }

    #[gpui::test]
    fn a_picked_message_stays_in_its_place(cx: &mut gpui::TestAppContext) {
        let theme =
            Theme::read(include_str!("../files/themes/quiet.kdl"), &gpui::FontFallbacks::from_fonts(Vec::new()));
        cx.update(|cx| {
            cx.set_global(theme.expect("a theme that ships"));
            cx.set_global(Settings::default());
            cx.set_global(Images::default());
        });
        let window = cx.add_window(|_, _| room((0..1000).map(|number| number.to_string())));
        cx.run_until_parked();
        for steps in [-1, -3] {
            let place = |cx: &mut gpui::TestAppContext, change: &dyn Fn(&mut Room)| {
                let update = |room: &mut Room, _: &mut Window, cx: &mut Context<Room>| {
                    change(room);
                    cx.notify();
                };
                window.update(cx, update).expect("an open window");
                cx.run_until_parked();
                window.read_with(cx, |room, _| room.cursor_area.get()).expect("an open window")
            };
            let before = place(cx, &|room| room.move_by(steps));
            assert!(before.size.height > px(0.0));
            let after = place(cx, &|room| (0..5).for_each(|_| room.add(line("new".to_owned()), KEPT)));
            assert!((before.top() - after.top()).abs() <= px(1.0), "{before:?} {after:?}");
            place(cx, &Room::follow);
        }
    }

    #[gpui::test]
    fn a_row_is_as_high_as_its_emotes(cx: &mut gpui::TestAppContext) {
        let fonts = gpui::FontFallbacks::from_fonts(Vec::new());
        let theme = Theme::read(include_str!("../files/themes/quiet.kdl"), &fonts).expect("a theme that ships");
        let theme = Theme { emote: px(60.0), ..theme };
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"/>"#;
        let image = Arc::new(Image::from_bytes(gpui::ImageFormat::Svg, svg.to_vec()));
        cx.update(|cx| {
            cx.set_global(theme);
            cx.set_global(Settings::default());
            cx.set_global(Images([("emote".into(), image)].into_iter().collect()));
        });
        let emote =
            Piece::Emote { name: "emote".into(), url: "emote".into(), from: Provider::Twitch, is_stacked: false };
        let window = cx.add_window(|_, _| {
            let mut room = room([]);
            room.add(Line { pieces: vec![emote], ..line(String::new()) }, KEPT);
            room.move_by(-1);
            room
        });
        cx.run_until_parked();
        let row = window.read_with(cx, |room, _| room.cursor_area.get()).expect("an open window");
        assert!(row.size.height >= px(60.0), "{row:?}");
    }

    #[gpui::test]
    fn a_long_name_stays_inside_a_narrow_chat(cx: &mut gpui::TestAppContext) {
        let theme =
            Theme::read(include_str!("../files/themes/quiet.kdl"), &gpui::FontFallbacks::from_fonts(Vec::new()));
        cx.update(|cx| {
            cx.set_global(theme.expect("a theme that ships"));
            cx.set_global(Settings::default());
            cx.set_global(Images::default());
        });
        let size = gpui::size(px(240.0), px(400.0));
        let window = cx.open_window(size, |_, _| {
            let said = Line { pieces: vec![Piece::Word("a".into())], ..line("a".to_owned()) };
            let mut room = Room::new(Kind::Single);
            room.add(Line { name: "W".repeat(25).into(), ..said }, KEPT);
            room
        });
        cx.run_until_parked();
        let mut cx = gpui::VisualTestContext::from_window(window.into(), cx);
        let name = cx.debug_bounds("author").expect("a name");
        assert!(name.right() <= size.width, "{name:?}");
    }

    #[gpui::test]
    fn the_button_to_copy_is_no_higher_than_a_row(cx: &mut gpui::TestAppContext) {
        for text in [
            include_str!("../files/themes/quiet.kdl"),
            include_str!("../tests/files/themes/paper.kdl"),
            include_str!("../tests/files/themes/roomy.kdl"),
            include_str!("../tests/files/themes/terminal.kdl"),
        ] {
            let theme = Theme::read(text, &gpui::FontFallbacks::from_fonts(Vec::new()));
            cx.update(|cx| {
                cx.set_global(theme.expect("a theme that ships"));
                cx.set_global(Settings::default());
                cx.set_global(Images::default());
            });
            let window = cx.add_window(|_, _| {
                let said = |text: &str| Line { pieces: vec![Piece::Word("a".into())], ..line(text.to_owned()) };
                let mut room = Room::new(Kind::Single);
                ["a", "b"].into_iter().for_each(|text| room.add(said(text), KEPT));
                room.move_by(-2);
                room
            });
            cx.run_until_parked();
            let row = window.read_with(cx, |room, _| room.cursor_area.get()).expect("an open window");
            let mut cx = gpui::VisualTestContext::from_window(window.into(), cx);
            cx.simulate_mouse_move(row.center(), None, gpui::Modifiers::default());
            cx.run_until_parked();
            let button = cx.debug_bounds("copy the message").expect("a button");
            assert!((button.center().y - row.center().y).abs() < px(1.0), "{button:?} in {row:?}");
            assert!(button.right() < row.right(), "{button:?} in {row:?}");
        }
    }

    #[gpui::test]
    fn a_wide_emote_on_a_narrow_one_covers_nothing_else(cx: &mut gpui::TestAppContext) {
        struct Stack;
        impl Render for Stack {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let emote = |width: f32, name: &'static str| {
                    div().w(px(width)).h(px(20.0)).flex_none().debug_selector(|| name.to_owned()).into_any_element()
                };
                let name = div().w(px(50.0)).flex_none();
                div().flex().child(name).child(stacked(emote(20.0, "below"), emote(60.0, "above")).flex_none())
            }
        }
        let window = cx.add_window(|_, _| Stack);
        cx.run_until_parked();
        let mut cx = gpui::VisualTestContext::from_window(window.into(), cx);
        let mut place = |name| cx.debug_bounds(name).expect("an emote");
        let (below, above) = (place("below"), place("above"));
        assert_eq!((above.left(), above.size.width), (px(50.0), px(60.0)));
        assert_eq!((below.center(), below.size.width), (above.center(), px(20.0)));
    }

    #[gpui::test]
    fn a_dropped_emote_leaves_nothing_behind(cx: &mut gpui::TestAppContext) {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"/>"#;
        let image = Arc::new(Image::from_bytes(gpui::ImageFormat::Svg, svg.to_vec()));
        let source = gpui::ImageSource::Image(image.clone());
        let window = cx.add_window(|_, _| gpui::Empty);
        let decode = |_: &mut gpui::Empty, window: &mut Window, cx: &mut Context<gpui::Empty>| {
            image.clone().get_render_image(window, cx);
        };
        window.update(cx, decode).expect("an open window");
        assert!(cx.update(|cx| source.is_asset_cached(cx)));
        cx.update(|cx| drop_decoded(vec![image.clone()], cx));
        assert!(!cx.update(|cx| source.is_asset_cached(cx)));
    }
}
