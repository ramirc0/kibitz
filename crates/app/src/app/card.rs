//! The card of a chatter: who they are, what they wrote, and what the viewer noted about them.

use gpui::{
    Context, Div, InteractiveElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
    img, px,
};

use super::{App, Ask, Page};
use crate::badges::is_shown;
use crate::chat::{Line, Person};
use crate::filter::about_chatter;
use crate::keys::Command;
use crate::look::Look;
use crate::room::{Images, time_of_day};
use crate::settings::Settings;

/// Messages that the card shows.
const MESSAGES: usize = 8;

/// The card of whoever wrote a message.
pub struct Card {
    /// The message from which it was opened.
    pub line: Line,
    /// What Twitch says about them, once it has answered.
    pub person: Option<Person>,
}

impl App {
    /// Opens the card of who wrote this message.
    pub(super) fn show_card(&mut self, line: Option<Line>, cx: &mut Context<Self>) {
        let Some(line) = line.filter(|line| !line.login.is_empty()) else {
            return self.say("Choose a message with j and k first", cx);
        };
        self.chat.ask_about(&line.login);
        self.page = Some(Page::Card(Box::new(Card { line, person: None })));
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

    /// Reads a key while a card is open.
    pub(super) fn press_on_card(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Page::Card(card)) = &self.page else { return };
        let (login, chatter) = (card.line.login.clone(), card.line.chatter.clone());
        match key {
            "r" => {
                self.page = None;
                self.do_now(Command::Reply, window, cx);
            }
            "*" => {
                self.page = None;
                self.do_now(Command::SameChatter, window, cx);
            }
            "h" | "x" => {
                let verdict = if key == "h" { "highlight" } else { "hide" };
                self.add_filter(&about_chatter(verdict, &login), cx);
                self.page = None;
            }
            "e" => {
                let note = self.memory.now.notes.get(&chatter).cloned().unwrap_or_default();
                self.ask(Ask::Note(chatter), note, window, cx);
            }
            "g" => cx.open_url(&format!("https://www.twitch.tv/{login}")),
            _ => {}
        }
    }

    pub(super) fn card(&self, card: &Card, look: &Look, cx: &mut Context<Self>) -> Div {
        let (line, settings) = (&card.line, cx.global::<Settings>());
        let images = cx.global::<Images>();
        let face = card.person.as_ref().and_then(|person| person.face.as_ref()).and_then(|face| images.0.get(face));
        let since = card.person.as_ref().and_then(|person| person.since);
        let since = since.map(|since| format!("on Twitch since {}", since.format("%B %Y")));
        let name = div()
            .font(look.name_font.clone())
            .text_size(look.size * 1.4)
            .line_height(look.line_height * 1.4)
            .text_color(look.name_color(line.color))
            .child(line.name.clone());
        let head = div()
            .flex()
            .gap_3()
            .items_center()
            .children(face.map(|face| img(face.clone()).size(px(48.0))))
            .child(div().child(name).child(div().text_color(look.dim).child(since.unwrap_or_default())));
        let badges = line.badges.iter().filter(|badge| is_shown(badge, settings)).map(|badge| {
            let image = images.0.get(badge.url.as_str()).map(|image| img(image.clone()).size(look.badge));
            div().flex().gap_2().children(image).child(SharedString::from(badge.title.clone()))
        });
        let note = self.memory.now.notes.get(&line.chatter).cloned();
        let origin = line.origin.as_ref().or(self.tabs.get(self.current).map(|tab| &tab.name));
        let room = self.tabs.iter().find(|tab| Some(&tab.name) == origin).map(|tab| tab.room.read(cx));
        let theirs = room.map(|room| room.messages_of(&line.chatter)).unwrap_or_default();
        let messages = if theirs.len() == 1 { "message" } else { "messages" };
        let count = format!("{} {messages} while you were here", theirs.len());
        let messages = theirs.iter().rev().take(MESSAGES).rev().map(|line| {
            let time = div().flex_none().text_color(look.faint).child(time_of_day(line.sent, "%H:%M"));
            let text = div().min_w_0().child(SharedString::from(line.text.clone()));
            div().flex().gap_2().child(time).child(if line.is_deleted { text.line_through() } else { text })
        });
        let messages: Vec<_> = messages.collect();
        let badges: Vec<_> = badges.collect();
        let actions =
            [("r", "reply"), ("*", "step through"), ("h", "highlight"), ("x", "hide"), ("e", "note"), ("g", "Twitch")];
        let actions = actions.map(|(key, does)| {
            let action = div().id(key).flex().gap_1().cursor_pointer().hover(|action| action.bg(look.picked));
            action
                .child(div().font(look.name_font.clone()).child(key))
                .child(div().text_color(look.dim).child(does))
                .on_click(cx.listener(move |app, _, window, cx| {
                    app.press_on_card(key, window, cx);
                    cx.notify();
                }))
        });
        self.page(look)
            .w(px(460.0))
            .child(head)
            .children(badges)
            .children(
                note.map(|note| div().border_l_2().border_color(look.current).pl_2().child(SharedString::from(note))),
            )
            .child(div().pt_2().text_color(look.dim).child(count))
            .children(messages)
            .child(div().pt_2().flex().flex_wrap().gap_3().children(actions))
    }
}
