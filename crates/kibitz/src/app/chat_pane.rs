//! A chat on screen: whose it is, its messages, and the line below them.

use gpui::{
    AnyElement, Context, Div, Entity, InteractiveElement, IntoElement, ParentElement, SharedString, Stateful,
    StyleRefinement, Styled, div, relative,
};

use super::elements::{field, key, quiet_key};
use super::writing::excess;
use super::{App, ChatPane, Mode, Page, Tab};
use crate::icons::{Icon, icon};
use crate::info::{duration, short};
use crate::keys::Command;
use crate::layout::Chatters;
use crate::room::Room;
use crate::theme::Theme;

/// The head of a chat: whose it is, and a note about it.
struct Head {
    title: SharedString,
    note: Option<SharedString>,
    /// Whether the note is a number of viewers.
    counts_viewers: bool,
    /// Whether the note says that the messages are not those of now.
    is_away: bool,
}

impl App {
    /// The channel that was watched before this one, or else the first one beside it.
    pub(super) fn other_tab(&self) -> Option<&Tab> {
        let others = || self.tabs.iter().enumerate().filter(|(place, _)| *place != self.current).map(|(_, tab)| tab);
        others().find(|tab| Some(&tab.name) == self.previous.as_ref()).or_else(|| others().next())
    }

    /// A chat and the line below it.
    pub(super) fn chat(
        &self,
        area: Div,
        chatters: Chatters,
        is_over: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let shows_mentions = matches!(self.page, Some(Page::Mentions)) && chatters != Chatters::Last;
        if shows_mentions {
            return self.mentions_pane(area, theme, cx);
        }
        let (head, room) = match chatters {
            Chatters::Current => {
                let tab = self.tabs.get(self.current);
                (self.head(tab), tab.map(|tab| tab.room.clone()))
            }
            Chatters::Last => match self.other_tab() {
                Some(tab) => {
                    let viewers = tab.info.as_ref().filter(|info| info.since.is_some());
                    let note = viewers.map(|info| short(info.viewers));
                    (
                        Head { title: tab.title(), counts_viewers: note.is_some(), note, is_away: false },
                        Some(tab.room.clone()),
                    )
                }
                None => {
                    (Head { title: "Last channel".into(), note: None, counts_viewers: false, is_away: false }, None)
                }
            },
            Chatters::All => {
                let note = Some(format!("{} chats", self.tabs.len()).into());
                (
                    Head { title: "All open channels".into(), note, counts_viewers: false, is_away: false },
                    Some(self.everyone.clone()),
                )
            }
        };
        let is_focused = match chatters {
            Chatters::Last => self.chat_with_keys() == ChatPane::Last,
            _ => self.chat_with_keys() == ChatPane::Current,
        };
        let newer = room.as_ref().map_or(0, |room| room.read(cx).newer());
        let messages = room.map(|room| self.messages(room, is_over, cx));
        let footer = (chatters != Chatters::Last).then(|| self.line_for_text(chatters, theme, cx));
        let handle = (is_over && self.shows_controls()).then(|| self.handle(theme, cx));
        let id = if chatters == Chatters::Last { "last-chat" } else { "chat" };
        let body = Self::framed(area, head, is_over, is_focused, theme, |body| {
            let messages = div().relative().flex_1().min_h_0().children(messages);
            body.child(messages.children((newer > 0).then(|| self.newer_note(newer, theme, cx)))).children(footer)
        });
        body.children(handle).id(id).occlude()
    }

    /// Draws the head of a chat, and `fill` puts the rest below it.
    fn framed(
        area: Div,
        head: Head,
        is_over: bool,
        is_focused: bool,
        theme: &Theme,
        fill: impl FnOnce(Div) -> Div,
    ) -> Div {
        let (text, dim) = if is_over { (theme.over_text, theme.over_dim) } else { (theme.text, theme.dim) };
        let note_color = match () {
            () if head.is_away => theme.alert,
            () if head.counts_viewers => theme.recording,
            () => dim,
        };
        let title_size = theme.size + theme.name_growth;
        let title = div().min_w_0().truncate().font(theme.name_font.clone()).text_size(title_size).child(head.title);
        let sign = head.counts_viewers.then(|| icon(Icon::Viewers, theme.size));
        let note = head.note.map(|note| {
            let line = div().flex().flex_none().items_center().gap(theme.scaled(6.0)).text_color(note_color);
            line.children(sign).child(note)
        });
        let area = area.text_size(theme.size).line_height(theme.line_height);
        if theme.is_framed && !is_over {
            let color = if is_focused { theme.current } else { theme.line };
            let title = title.text_color(if is_focused { theme.current } else { theme.text });
            let on_frame = |part: Div| part.px(theme.scaled(6.0)).bg(theme.panel);
            let head = div()
                .absolute()
                .left(theme.scaled(7.0))
                .right(theme.scaled(7.0))
                .top_0()
                .h(theme.scaled(18.0))
                .flex()
                .items_center();
            let head = head.child(on_frame(title)).child(div().flex_1()).children(note.map(on_frame));
            let body = div().size_full().pt(theme.scaled(9.0)).border_1().border_color(color).flex().flex_col();
            return area.bg(theme.panel).pt(theme.scaled(9.0)).child(fill(body)).child(head);
        }
        let head = div()
            .flex_none()
            .h(theme.bar_height)
            .px(theme.padding)
            .flex()
            .items_center()
            .gap(theme.scaled(10.0))
            .child(title.text_color(text))
            .child(div().flex_1())
            .children(note);
        let body = div().size_full().flex().flex_col();
        if is_over {
            return area.bg(theme.over.alpha(theme.chat_opacity)).text_color(text).child(fill(body.child(head)));
        }
        let head = head.border_b_1().border_color(theme.line);
        area.bg(theme.panel).border_l_1().border_color(theme.line).child(fill(body.child(head)))
    }

    fn head(&self, tab: Option<&Tab>) -> Head {
        let Some(tab) = tab else {
            return Head { title: "Chat".into(), note: None, counts_viewers: false, is_away: false };
        };
        let is_shown = self.tabs.get(self.watched()).is_some_and(|watched| watched.name == tab.name);
        let screen = tab.screen.as_ref().filter(|_| is_shown);
        let info = tab.info.as_ref();
        let (note, is_away) = match screen {
            Some(screen) if screen.is_saved() => {
                let start = screen.range().map_or(screen.moment(), |(start, _)| start);
                (Some(format!("At {}", duration(screen.moment() - start)).into()), true)
            }
            Some(screen) if !screen.is_live() => (Some(format!("{} ago", duration(screen.behind())).into()), true),
            _ => {
                let is_live = info.is_some_and(|info| info.since.is_some());
                (info.map(|info| if is_live { short(info.viewers) } else { "Offline".into() }), false)
            }
        };
        let counts_viewers = !is_away && info.is_some_and(|info| info.since.is_some());
        Head { title: tab.title(), note, counts_viewers, is_away }
    }

    fn messages(&self, room: Entity<Room>, is_over: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let channels = self.tabs.iter().map(|tab| tab.name.clone()).collect();
        room.update(cx, |room, cx| {
            room.lie_over(is_over, cx);
            room.know_channels(channels, cx);
        });
        self.areas.chats.borrow_mut().push(room.clone());
        room.cached(StyleRefinement::default().size_full())
    }

    /// How many messages came since the cursor made chat stand still. A click goes to them.
    fn newer_note(&self, newer: usize, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let messages = if newer == 1 { "message" } else { "messages" };
        let note = div()
            .flex()
            .items_center()
            .gap(theme.scaled(8.0))
            .px(theme.scaled(12.0))
            .py(theme.scaled(5.0))
            .rounded(theme.radius)
            .bg(theme.raised)
            .border_1()
            .border_color(theme.edge)
            .shadow_md()
            .text_color(theme.text)
            .child(icon(Icon::Newest, theme.scaled(14.0)))
            .child(format!("{newer} new {messages}"))
            .child(key(self.key_of(&Command::NewestMessage), theme));
        let note = self.button("newer", note, Command::NewestMessage, cx);
        div().absolute().left_0().right_0().bottom(theme.scaled(8.0)).flex().justify_center().child(note)
    }

    /// The messages of all channels that mention the viewer.
    pub(super) fn mentions_pane(&self, area: Div, theme: &Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        let head =
            Head { title: "Mentions".into(), note: Some("All channels".into()), counts_viewers: false, is_away: false };
        let is_focused = self.chat_with_keys() == ChatPane::Mentions || matches!(self.page, Some(Page::Mentions));
        let messages = self.messages(self.mentions.clone(), false, cx);
        let is_empty = self.mentions.read(cx).count() == 0;
        let hint = is_empty.then(|| {
            div().absolute().bottom_0().px(theme.padding).py(theme.scaled(6.0)).text_color(theme.faint).child("None")
        });
        Self::framed(area, head, false, is_focused, theme, |body| {
            body.child(div().relative().flex_1().min_h_0().child(messages).children(hint))
        })
        .id("mentions")
        .occlude()
    }

    fn footer(theme: &Theme) -> Div {
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(theme.scaled(8.0))
            .h(theme.bar_height + theme.scaled(4.0))
            .px(theme.padding)
            .border_t_1()
            .border_color(theme.line)
            .text_color(theme.faint)
            .overflow_hidden()
    }

    /// The line below chat, in which the viewer writes.
    fn line_for_text(&self, chatters: Chatters, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        if self.mode == Mode::Writing {
            return self.writing_box(theme, cx).into_any_element();
        }
        let tab = self.tabs.get(self.current);
        if let Some(replay) = tab.and_then(|tab| tab.replay.as_ref()) {
            return Self::footer(theme).child(replay.started.clone()).into_any_element();
        }
        let does = if self.account.is_some() { Command::Write } else { Command::SignIn };
        let draft = tab.map(|tab| tab.draft.clone()).filter(|draft| !draft.is_empty());
        let limits = tab.and_then(|tab| tab.limits.clone());
        let text: SharedString = match (&self.account, draft, limits) {
            (_, Some(draft), _) => draft,
            (None, ..) => "Sign in".into(),
            (_, _, Some(limits)) => format!("Write, {limits}").into(),
            _ if chatters == Chatters::All => format!("Write in {}", tab.map(Tab::title).unwrap_or_default()).into(),
            _ => "Write".into(),
        };
        let line = Self::writing_line(theme)
            .text_color(theme.faint)
            .child(icon(if self.account.is_some() { Icon::Chat } else { Icon::SignIn }, theme.scaled(15.0)))
            .child(div().flex_1().min_w_0().truncate().text_color(theme.dim).child(text))
            .child(quiet_key(self.key_of(&does), theme));
        let line = Self::around_writing(theme).child(field(theme).child(line));
        self.button("write", line, does, cx).hover(|line| line.text_color(theme.text)).into_any_element()
    }

    /// The space between the messages, the field for writing and the edges.
    fn around_writing(theme: &Theme) -> Div {
        div().relative().flex_none().px(theme.padding).py(theme.scaled(8.0))
    }

    /// What is in the field for writing. It is as high while the viewer writes as before.
    fn writing_line(theme: &Theme) -> Div {
        div().flex().items_center().gap(theme.scaled(8.0)).h(theme.bar_height - theme.scaled(4.0))
    }

    /// The box in which the viewer writes, with what it answers and what the last word can become.
    fn writing_box(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let completions = self.completion_list(theme, cx);
        let list = completions
            .map(|list| div().absolute().left(theme.padding).right(theme.padding).bottom(relative(1.0)).child(list));
        let sign = div().flex_none().text_color(theme.dim).child(icon(Icon::Chat, theme.scaled(15.0)));
        let length = excess(&self.input().read(cx).value()).map(|length| {
            let length = div().flex_none().text_color(theme.alert).child(length);
            length.debug_selector(|| "length of the message".to_owned())
        });
        let line = Self::writing_line(theme).child(sign).child(self.text(theme, cx)).children(length);
        let field = field(theme).debug_selector(|| "line for text".to_owned());
        Self::around_writing(theme).child(field.children(self.answered(theme)).child(line)).children(list)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui::{Bounds, Modifiers, Pixels, Point, TestAppContext, point, px};

    use crate::app::ChatPane;
    use crate::app::trial::Trial;
    use crate::chat::{Event, Line, Piece};

    /// An app with the chats of two channels. Each has one message with the name of its channel.
    fn two_chats(cx: &mut TestAppContext) -> Trial {
        let mut trial = Trial::start("", &["ferry", "offline"], cx);
        let layouts = trial.folder.join("layouts");
        std::fs::create_dir_all(&layouts).expect("a folder");
        std::fs::write(layouts.join("both.kdl"), "panes {\n chat\n chat of=\"last\"\n mentions\n}").expect("a file");
        trial.app(|app, window, cx| {
            app.obey("reload", window, cx);
            app.obey("layout both", window, cx);
            let said = |text: &str| Line {
                text: text.to_owned(),
                pieces: vec![Piece::Word(text.to_owned().into())],
                sent: 0,
                ..Line::made_up(0)
            };
            let said = ["ferry", "offline"].map(|channel| Event::Message(channel.to_owned(), said(channel)));
            app.hear(said.into(), cx);
        });
        trial
    }

    /// Where the last message of a channel is.
    fn message_of(channel: &str, trial: &mut Trial) -> Bounds<Pixels> {
        trial.app(|app, _, cx| {
            let tab = app.tabs.iter().find(|tab| tab.name == channel).expect("a channel");
            tab.room.read(cx).clickable.borrow().last().expect("a message").0
        })
    }

    #[gpui::test]
    fn the_mouse_copies_the_message_that_it_is_over(cx: &mut TestAppContext) {
        let mut trial = two_chats(cx);
        let [ferry, offline] = ["ferry", "offline"].map(|channel| message_of(channel, &mut trial));
        let button_at = |trial: &mut Trial, place: Point<Pixels>| {
            trial.cx.simulate_mouse_move(place, None, Modifiers::default());
            trial.pass(Duration::from_millis(20));
            trial.cx.debug_bounds("copy the message")
        };
        assert_eq!(button_at(&mut trial, ferry.center()), None, "a message in a chat that goes on would move away");
        for message in [ferry, offline] {
            trial.cx.simulate_click(message.center(), Modifiers::default());
        }
        assert_eq!(button_at(&mut trial, point(px(640.0), px(780.0))), None, "the mouse is elsewhere");
        let button = button_at(&mut trial, ferry.center()).expect("a button");
        assert!(ferry.contains(&button.origin) && ferry.contains(&button.bottom_right()), "{button:?} in {ferry:?}");
        trial.cx.simulate_click(button.center(), Modifiers::default());
        let copied = trial.cx.read_from_clipboard().and_then(|copied| copied.text());
        assert_eq!(copied.as_deref(), Some("ferry"), "the keys went to the other chat before");
    }

    #[gpui::test]
    fn the_mouse_copies_all_messages_that_were_picked(cx: &mut TestAppContext) {
        let mut trial = two_chats(cx);
        trial.app(|app, _, cx| {
            let said = Line { text: "more".to_owned(), sent: 0, ..Line::made_up(1) };
            app.hear(vec![Event::Message("ferry".to_owned(), said)], cx);
            app.focused = ChatPane::Current;
        });
        trial.press("V k");
        trial.app(|app, _, cx| assert!(app.room().expect("a chat").read(cx).is_picking()));
        let first = trial.app(|app, _, cx| app.room().expect("a chat").read(cx).cursor_area.get());
        trial.cx.simulate_mouse_move(first.center(), None, Modifiers::default());
        trial.pass(Duration::from_millis(20));
        let button = trial.cx.debug_bounds("copy the message").expect("a button");
        trial.cx.simulate_click(button.center(), Modifiers::default());
        let copied = trial.cx.read_from_clipboard().and_then(|copied| copied.text());
        assert_eq!(copied.expect("a text").lines().count(), 2);
    }

    #[gpui::test]
    fn keys_act_on_the_chat_that_was_clicked(cx: &mut TestAppContext) {
        let mut trial = two_chats(cx);
        for channel in ["ferry", "offline"] {
            let place = message_of(channel, &mut trial).center();
            trial.cx.simulate_click(place, Modifiers::default());
            let picked = trial.app(|app, _, cx| Some(app.room()?.read(cx).picked()?.text.clone()));
            assert_eq!(picked.as_deref(), Some(channel));
        }
        let rail = trial.app(|app, window, cx| {
            app.obey("layout rail", window, cx);
            app.room() == Some(&app.tabs[0].room)
        });
        assert!(rail, "the other chat is no longer on screen");
    }
}
