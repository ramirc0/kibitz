//! The chat of one channel on screen.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use gpui::{
    AnyElement, Context, FontWeight, Global, Image, InteractiveElement, IntoElement, ListAlignment, ListState,
    ParentElement, Render, SharedString, Styled, Window, div, img, list, px,
};

use crate::chat::{Line, Piece};
use crate::look::Look;

/// Messages that a room keeps.
const KEPT: usize = 1000;

/// The images of all emotes that were seen so far.
#[derive(Default)]
pub struct Images(pub HashMap<SharedString, Arc<Image>>);

impl Global for Images {}

/// The chat of one channel.
pub struct Room {
    lines: VecDeque<Line>,
    list: ListState,
    /// All messages so far, also those that are gone. It keeps the tint of a message in place.
    count: usize,
}

impl Room {
    /// An empty room that shows the newest messages.
    pub fn new() -> Self {
        Self { lines: VecDeque::new(), list: ListState::new(0, ListAlignment::Bottom, px(200.0)), count: 0 }
    }

    /// Adds a message at the end.
    pub fn add(&mut self, line: Line) {
        self.lines.push_back(line);
        self.count += 1;
        let last = self.list.item_count();
        self.list.splice(last..last, 1);
        if self.lines.len() > KEPT {
            self.lines.pop_front();
            self.list.splice(0..1, 0);
        }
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

    fn row(&self, index: usize, cx: &gpui::App) -> AnyElement {
        let look = cx.global::<Look>();
        let Some(line) = self.lines.get(index) else { return div().into_any_element() };
        let is_odd = (self.count - self.lines.len() + index) % 2 == 1;
        let mut row = div()
            .w_full()
            .px(look.padding)
            .py(look.gap)
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(look.size * 0.27)
            .bg(if is_odd { look.stripe } else { look.panel });
        if look.timestamps {
            row = row.child(div().text_color(look.faint).child(time_of_day(line.sent)));
        }
        if let Some(notice) = &line.notice {
            row = row.bg(look.alert_fill).child(div().w_full().text_color(look.alert).child(notice.clone()));
        }
        let color = line.color.map_or(look.dim, |color| look.readable(color));
        let name = div().font_family(look.name_font.clone()).font_weight(FontWeight::SEMIBOLD).text_color(color);
        row = row.child(name.child(SharedString::from(format!("{}:", line.name))));
        if line.is_deleted {
            return row.child(div().text_color(look.faint).child("removed")).into_any_element();
        }
        row.children(self.words(index, line, look, cx)).into_any_element()
    }

    fn words(&self, index: usize, line: &Line, look: &Look, cx: &gpui::App) -> Vec<AnyElement> {
        let images = cx.global::<Images>();
        let mut words: Vec<AnyElement> = Vec::new();
        for (place, piece) in line.pieces.iter().enumerate() {
            match piece {
                Piece::Word(word) => words.push(div().child(word.clone()).into_any_element()),
                Piece::Emote { name, url, is_stacked } => {
                    let id = SharedString::from(format!("{}-{index}-{place}", line.id));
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
        div()
            .size_full()
            .bg(look.panel)
            .text_color(look.text)
            .font_family(look.font.clone())
            .text_size(look.size)
            .line_height(look.line_height)
            .child(list(self.list.clone(), move |index, _, cx| room.read(cx).row(index, cx)).size_full())
    }
}

/// Hours and minutes in the time zone of the computer.
fn time_of_day(milliseconds: i64) -> SharedString {
    chrono::DateTime::from_timestamp_millis(milliseconds)
        .map(|time| time.with_timezone(&chrono::Local).format("%H:%M").to_string())
        .unwrap_or_default()
        .into()
}
