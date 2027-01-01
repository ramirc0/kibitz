//! The card of a chatter: who they are, what they wrote, and what the viewer noted about them.

use gpui::{
    Anchor, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, Pixels, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, Window, anchored, div, img, point, px,
};
use gpui_component::scroll::ScrollableElement;

use super::elements::{action, heading, key, middle, raised, tips};
use super::{App, Ask, Page};
use crate::badges::is_shown;
use crate::chat::{Line, Person};
use crate::filter::{Verdict, rule};
use crate::icons::{Icon, icon};
use crate::keys::Command;
use crate::room::{Images, time_of_day};
use crate::settings::Settings;
use crate::theme::Theme;

/// Height of the messages, from which on they scroll.
const MESSAGES_HEIGHT: f32 = 170.0;

/// How far a key scrolls the messages.
const STEP: f32 = 40.0;

const WIDTH: f32 = 372.0;

const FACE: f32 = 46.0;

/// The card of whoever wrote a message.
pub struct Card {
    /// The message from which it was opened.
    pub line: Line,
    /// What Twitch says about them, once it has answered.
    pub person: Option<Person>,
    scroll: ScrollHandle,
}

impl Card {
    /// Scrolls the messages down by `distance`, or up if it is negative.
    fn scroll_by(&self, distance: Pixels) {
        let (offset, most) = (self.scroll.offset(), self.scroll.max_offset());
        self.scroll.set_offset(point(offset.x, (offset.y - distance).clamp(-most.y, px(0.0))));
    }
}

impl App {
    /// Opens the card of who wrote this message.
    pub(super) fn show_card(&mut self, line: Option<Line>, cx: &mut Context<Self>) {
        let Some(line) = line.filter(|line| !line.login.is_empty()) else {
            return self.refuse("No message selected", cx);
        };
        self.chat.ask_about(&line.login);
        let scroll = ScrollHandle::new();
        scroll.scroll_to_bottom();
        self.page = Some(Page::Card(Box::new(Card { line, person: None, scroll })));
        cx.notify();
    }

    /// Notes what Twitch says about somebody whose card is open.
    pub(super) fn hear_about(&mut self, login: &str, person: Person, cx: &mut Context<Self>) {
        if let Some(Page::Card(card)) = &mut self.page
            && card.line.login == login
        {
            person.face.iter().for_each(|face| self.chat.fetch(face));
            card.person = Some(person);
            cx.notify();
        }
    }

    /// Whether what a page asks for has a place on that page.
    pub(super) fn asks_in_place(&self) -> bool {
        match (&self.ask, &self.page) {
            (Some(Ask::Note(_)), Some(Page::Card(_))) | (Some(Ask::Recordings), Some(Page::Recordings(_))) => true,
            (Some(ask), Some(Page::Options(options))) => options.has_place_for(ask),
            _ => false,
        }
    }

    /// Reads a key while a card is open.
    pub(super) fn press_on_card(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Page::Card(card)) = &self.page else { return };
        let (login, chatter) = (card.line.login.clone(), card.line.chatter.clone());
        let step = cx.global::<Theme>().scaled(STEP);
        match key {
            "j" | "Down" => card.scroll_by(step),
            "k" | "Up" => card.scroll_by(-step),
            "Ctrl-d" => card.scroll_by(step * 3.0),
            "Ctrl-u" => card.scroll_by(step * -3.0),
            "r" => {
                self.page = None;
                self.do_now(Command::Reply, window, cx);
            }
            "*" => {
                self.page = None;
                self.do_now(Command::SameChatter, window, cx);
            }
            "h" | "x" => {
                let verdict = if key == "h" { Verdict::Highlight } else { Verdict::Hide };
                let rules = self.setup.filters.about(&login, verdict);
                if rules.is_empty() {
                    self.add_filter(&rule(verdict, "chatter", &login), cx);
                }
                // From the last one, because each place counts from the first.
                for place in rules.into_iter().rev() {
                    self.delete_filter(place, window, cx);
                }
            }
            "e" => {
                let note = self.memory.now.notes.get(&chatter).cloned().unwrap_or_default();
                self.ask(Ask::Note(chatter), note, window, cx);
            }
            "g" => cx.open_url(&format!("https://www.twitch.tv/{login}")),
            _ => {}
        }
    }

    pub(super) fn card(&self, card: &Card, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let (line, settings) = (&card.line, cx.global::<Settings>());
        let images = cx.global::<Images>();
        let color = theme.name_color(line.color);
        let face = card.person.as_ref().and_then(|person| person.face.as_ref()).and_then(|face| images.0.get(face));
        let face = match face {
            Some(face) => img(face.clone()).flex_none().size(theme.scaled(FACE)).rounded_full().into_any_element(),
            None => {
                let letter = line.name.chars().next().unwrap_or(' ').to_uppercase().to_string();
                let circle =
                    div().flex_none().size(theme.scaled(FACE)).rounded_full().bg(color).text_color(theme.raised);
                let circle = circle.flex().items_center().justify_center().text_size(theme.scaled(20.0));
                circle.font_weight(FontWeight::BOLD).child(letter).into_any_element()
            }
        };
        let since = card.person.as_ref().and_then(|person| person.since);
        let since = since.map(|since| format!("Since {}", since.format("%B %Y"))).unwrap_or_default();
        let name = heading(line.name.clone(), 18.0, theme).text_color(color).truncate();
        let titles = div().min_w_0().child(name).child(div().text_color(theme.dim).child(since));
        let head = div().flex().gap(theme.scaled(12.0)).items_center().child(face).child(titles);
        let badges = line.badges.iter().filter(|badge| is_shown(badge, settings)).map(|badge| {
            let image = images.0.get(badge.url.as_str()).map(|image| img(image.clone()).size(theme.scaled(18.0)));
            div()
                .flex()
                .items_center()
                .gap(theme.scaled(6.0))
                .children(image)
                .child(SharedString::from(badge.title.clone()))
        });
        let badges = div()
            .flex()
            .flex_wrap()
            .gap_x(theme.scaled(16.0))
            .gap_y(theme.scaled(4.0))
            .children(badges.collect::<Vec<_>>());
        let note = match self.memory.now.notes.get(&line.chatter) {
            _ if matches!(self.ask, Some(Ask::Note(_))) => self.text(theme, cx),
            Some(note) => div().min_w_0().child(SharedString::from(note.clone())),
            None => div().text_color(theme.faint).child("Note"),
        };
        let note = div()
            .id("note")
            .flex()
            .items_center()
            .gap(theme.scaled(6.0))
            .px(theme.scaled(10.0))
            .py(theme.scaled(6.0))
            .bg(theme.shelf)
            .rounded(theme.radius)
            .cursor_pointer()
            .child(div().text_color(theme.dim).child(icon(Icon::Note, theme.scaled(14.0))))
            .child(note.flex_1())
            .child(key("e", theme))
            .on_click(cx.listener(|app, _, window, cx| app.press_on_card("e", window, cx)));
        let origin = line.origin.as_ref().or(self.tabs.get(self.current).map(|tab| &tab.name));
        let room = self.tabs.iter().find(|tab| Some(&tab.name) == origin).map(|tab| tab.room.read(cx));
        let theirs = room.map(|room| room.messages_of(&line.chatter)).unwrap_or_default();
        let count = format!("{} {}", theirs.len(), if theirs.len() == 1 { "message" } else { "messages" });
        let messages = theirs.iter().map(|line| {
            let time = div().flex_none().text_color(theme.faint).child(time_of_day(line.sent, "%H:%M"));
            let text = div().flex_1().min_w_0().child(SharedString::from(line.text.clone()));
            div().flex().gap(theme.scaled(9.0)).child(time).child(if line.is_deleted {
                text.line_through()
            } else {
                text
            })
        });
        let messages = div().flex().flex_col().gap(theme.scaled(5.0)).children(messages.collect::<Vec<_>>());
        let messages = div()
            .id("messages")
            .debug_selector(|| "messages".to_owned())
            .max_h(theme.scaled(MESSAGES_HEIGHT))
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&card.scroll)
            .child(messages.pr(theme.scaled(12.0)));
        let messages = div().relative().min_h_0().flex().flex_col().child(messages).vertical_scrollbar(&card.scroll);
        let has_rule = |verdict| !self.setup.filters.about(&line.login, verdict).is_empty();
        let highlight = if has_rule(Verdict::Highlight) { "Remove highlight" } else { "Highlight" };
        let hide = if has_rule(Verdict::Hide) { "Unhide" } else { "Hide" };
        let actions = [
            (Icon::Reply, "r", "Reply"),
            (Icon::NextOne, "*", "Step through"),
            (Icon::Highlight, "h", highlight),
            (Icon::Hide, "x", hide),
            (Icon::Browser, "g", "Twitch"),
        ];
        let actions = actions.map(|(sign, key, does)| {
            let action = action(sign, key, does, theme).on_click(cx.listener(move |app, _, window, cx| {
                app.press_on_card(key, window, cx);
                cx.notify();
            }));
            action.into_any_element()
        });
        // In a low window, the messages give their room away.
        let body = div().min_h_0().overflow_hidden().px(theme.scaled(18.0)).py(theme.scaled(16.0));
        let body = body.flex().flex_col().gap(theme.scaled(11.0)).child(head);
        let body = body.children((!line.badges.is_empty()).then_some(badges)).child(note);
        let body = body.child(div().text_color(theme.dim).child(count)).child(messages);
        let card = raised(theme)
            .w(theme.scaled(WIDTH))
            .max_w(self.size.width - theme.scaled(16.0))
            .max_h(self.size.height - theme.scaled(16.0))
            .flex()
            .flex_col()
            .child(body)
            .child(tips(actions, theme));
        let card = card.on_mouse_down_out(cx.listener(|app, _, _, cx| app.close_page(cx)));
        let beside = self.room().map(|room| room.read(cx).cursor_area.get()).filter(|area| area.size.width > px(0.0));
        let Some(area) = beside else {
            return middle().child(card);
        };
        let (corner, position) = if area.left() > theme.scaled(WIDTH) {
            (Anchor::TopRight, point(area.left() - theme.scaled(8.0), area.top() - theme.scaled(32.0)))
        } else {
            (Anchor::TopLeft, point(area.right() + theme.scaled(8.0), area.top() - theme.scaled(32.0)))
        };
        let card =
            anchored().anchor(corner).position(position).snap_to_window_with_margin(theme.scaled(8.0)).child(card);
        div().absolute().size_0().child(card)
    }
}
