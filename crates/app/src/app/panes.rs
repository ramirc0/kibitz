//! Draws the panes of a layout.

use gpui::{
    AnyElement, Bounds, Context, Div, FontWeight, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, Pixels, Render, ScrollEvent, SharedString, Stateful, StatefulInteractiveElement, StyleRefinement,
    Styled, Window, canvas, div, img, px, relative,
};
use gpui_component::input::Input;

use super::command_line::matching_commands;
use super::labels::{Target, clickable};
use super::{App, Mode, Page};
use crate::chat::Piece;
use crate::emoji;
use crate::info::{Info, duration, short};
use crate::keys::Command;
use crate::layout::{Chatters, Length, Pane, Place, Side};
use crate::look::Look;
use crate::picture::Picture;
use crate::room::Images;
use crate::settings::{self, CHAT_SIDE, CHAT_WIDTH, STATUS_LINE};

/// Width divided by height of most streams.
const ASPECT: f32 = 16.0 / 9.0;

/// How many rows a list to choose from has.
const MOST: usize = 10;

/// Seconds behind live that nobody has to know about. Segments arrive a little early or late.
const NEARLY_LIVE: f64 = 2.5;

/// How the panes around a pane are arranged.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Around {
    Row,
    Column,
    Layers,
}

/// Draws a picture, or nothing while there is none.
pub(super) fn screen(picture: Option<Picture>) -> gpui::Canvas<()> {
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, _, window, _| {
            if let Some(picture) = picture {
                picture.paint(bounds, window);
            }
        },
    )
}

/// Gives a pane its room.
fn sized(pane: Div, place: &Place, around: Around, is_first: bool) -> Div {
    let width = |pane: Div| match place.width {
        Some(Length::Pixels(width)) => pane.w(px(width)).flex_none(),
        Some(Length::Share(share)) => pane.w(relative(share)).flex_none(),
        None if around == Around::Row => pane.flex_1().min_w_0(),
        None if around == Around::Layers => pane,
        None => pane.w_full(),
    };
    let height = |pane: Div| match place.height {
        Some(Length::Pixels(height)) => pane.h(px(height)).flex_none(),
        Some(Length::Share(share)) => pane.h(relative(share)).flex_none(),
        None if around == Around::Column => pane.flex_1(),
        None => pane.h_full(),
    };
    match around {
        Around::Layers if is_first => pane.absolute().inset_0(),
        Around::Layers => {
            let pane = pane.absolute();
            match place.side {
                Side::Left => width(pane).max_w_full().left_0().top_0().bottom_0(),
                Side::Right => width(pane).max_w_full().right_0().top_0().bottom_0(),
                Side::Bottom => pane.left_0().right_0().bottom_0(),
            }
        }
        Around::Row | Around::Column => height(width(pane)),
    }
}

/// How many cells the pictures around the large one need along each side. The large one covers all but one.
fn cells(others: usize) -> usize {
    (others + 1).div_ceil(2).max(2)
}

impl App {
    /// Whether the layout shows one chat for all channels.
    pub(super) fn shares_chat(&self) -> bool {
        let is_shared = |pane: &Pane| *pane == Pane::Chat(Chatters::All);
        self.layout().is_some_and(|layout| layout.panes(self.is_tall()).iter().any(|place| place.contains(&is_shared)))
    }

    /// The side of chat that the viewer chose, if they did.
    fn chat_side(&self) -> Option<Side> {
        match &*self.setup.settings.text(&CHAT_SIDE) {
            "left" => Some(Side::Left),
            "right" => Some(Side::Right),
            _ => None,
        }
    }

    fn panes(&self, places: &[Place], around: Around, is_over: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let is_busy = self.brief_until.is_some() || self.mode == Mode::Picking;
        let has_news = is_busy || self.mode != Mode::Normal || !self.typed.is_empty() || self.note.is_some();
        let status_line = self.setup.settings.text(&STATUS_LINE);
        let mut panes = Vec::new();
        for (index, place) in places.iter().enumerate() {
            let shows = match (&place.pane, &*status_line) {
                (Pane::Status, "never") => continue,
                (Pane::Status, "always") => true,
                (Pane::Status, _) => has_news || !self.setup.mistakes.is_empty(),
                _ => is_busy,
            };
            let is_brief = place.is_brief || (place.pane == Pane::Status && status_line == "on a key press");
            let is_chat = matches!(place.pane, Pane::Chat(_) | Pane::Mentions);
            let is_list = place.pane == Pane::Channels;
            if (is_brief && !shows) || (is_chat && !self.shows_chat) || (is_list && !self.shows_list) {
                continue;
            }
            let is_first = index == 0;
            let is_over = is_over || (around == Around::Layers && !is_first);
            panes.push(self.pane(place, around, is_first, is_over, cx));
        }
        panes
    }

    fn pane(&self, place: &Place, around: Around, is_first: bool, is_over: bool, cx: &mut Context<Self>) -> AnyElement {
        let look = cx.global::<Look>().clone();
        let floats = around == Around::Layers && matches!(place.pane, Pane::Chat(_));
        let area = match self.floating.chat.filter(|_| floats) {
            Some(Bounds { origin, size }) => {
                let area = div().absolute().left(relative(origin.x)).top(relative(origin.y));
                area.w(relative(size.width)).h(relative(size.height))
            }
            None => match self.setup.settings.chosen_amount(&CHAT_WIDTH) {
                Some(width) if matches!(place.pane, Pane::Chat(_)) && place.width.is_some() => {
                    let width = Some(Length::Pixels(width));
                    sized(div(), &Place { width, ..place.clone() }, around, is_first)
                }
                _ => sized(div(), place, around, is_first),
            },
        };
        let area = area.overflow_hidden();
        let (behind, text) = if is_over { (look.over, look.over_text) } else { (look.panel, look.text) };
        let panel = |area: Div| area.bg(behind).text_color(text);
        match &place.pane {
            Pane::Row(inner) => {
                let mut inner = inner.clone();
                let is_chat = |pane: &Pane| matches!(pane, Pane::Chat(_));
                match self.chat_side() {
                    Some(Side::Left) => inner.sort_by_key(|place| !place.contains(&is_chat)),
                    Some(_) => inner.sort_by_key(|place| place.contains(&is_chat)),
                    None => {}
                }
                area.flex().gap_px().min_h_0().children(self.panes(&inner, Around::Row, is_over, cx)).into_any_element()
            }
            Pane::Column(inner) => {
                let inner = self.panes(inner, Around::Column, is_over, cx);
                area.flex().flex_col().gap_px().min_h_0().children(inner).into_any_element()
            }
            Pane::Layers(inner) => {
                let mut layers = self.panes(inner, Around::Layers, is_over, cx);
                // The other panes would cover them if they were part of the picture.
                if inner.first().is_some_and(|place| place.pane == Pane::Picture) && self.shows_controls() {
                    let has_status = inner.iter().any(|place| place.pane == Pane::Status);
                    let bottom = if has_status { look.status_height } else { px(0.0) };
                    let controls = div().absolute().left_0().right_0().bottom(bottom).child(self.controls(&look, cx));
                    layers.push(controls.into_any_element());
                }
                area.min_h_0().relative().children(layers).into_any_element()
            }
            Pane::Picture => self.picture(place, around, is_first, &look, cx).into_any_element(),
            Pane::Wall => area.min_h_0().child(self.wall(&look, cx)).into_any_element(),
            Pane::Tabs => {
                panel(area.flex_none().h(look.bar_height)).bg(look.bar).child(self.tabs(&look, cx)).into_any_element()
            }
            Pane::Channels => panel(area).child(self.channels(&look, cx)).into_any_element(),
            Pane::Stills => panel(area.min_h(px(96.0))).child(self.stills(&look, cx)).into_any_element(),
            Pane::Caption => panel(area.min_h(px(40.0))).child(self.caption(&look, is_over, cx)).into_any_element(),
            Pane::Names => {
                let names = div().size_full().flex().flex_col().child(self.caption(&look, is_over, cx));
                panel(area).child(names.child(self.channels(&look, cx))).into_any_element()
            }
            Pane::Chat(chatters) => {
                let handle = (floats && self.shows_controls()).then(|| self.handle(&look, cx));
                let chat = div().flex_1().min_h_0().child(self.chat(*chatters, &look, is_over, cx));
                panel(area.min_h(px(120.0))).flex().flex_col().children(handle).child(chat).into_any_element()
            }
            Pane::Mentions => {
                let room = self.mentions.clone().cached(StyleRefinement::default().size_full());
                let title = self.title("Mentions".into(), &look);
                let body = div().flex_1().min_h_0().child(room);
                panel(area.min_h(px(80.0)))
                    .child(div().size_full().flex().flex_col().child(title).child(body))
                    .into_any_element()
            }
            Pane::Status => {
                panel(area.flex_none().h(look.status_height)).child(self.status(&look, cx)).into_any_element()
            }
        }
    }

    fn picture(&self, place: &Place, around: Around, is_first: bool, look: &Look, cx: &mut Context<Self>) -> Div {
        let area = match around {
            // It is as high as its width asks for, and gives way when that is too much.
            Around::Column if place.height.is_none() => {
                div().relative().w_full().aspect_ratio(ASPECT).flex_shrink_1().min_h_0()
            }
            Around::Layers => sized(div(), place, around, is_first),
            _ => sized(div(), place, around, is_first).relative(),
        };
        let area = self.watched_picture(area.overflow_hidden().bg(look.void), look, cx);
        area.children((around != Around::Layers && self.shows_controls()).then(|| self.controls(look, cx)))
    }

    /// Puts the watched picture into `area`, and over it what belongs there.
    fn watched_picture(&self, area: Div, look: &Look, cx: &mut Context<Self>) -> Div {
        area.child(screen(self.last.clone()).size_full())
            .children(self.over_picture(look, cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|app, event: &MouseDownEvent, window, cx| {
                    if event.click_count == 2 {
                        app.do_now(Command::Fullscreen, window, cx);
                    }
                }),
            )
            .on_scroll(cx.listener(|app, event: &ScrollEvent, window, cx| {
                let up = event.delta.pixel_delta(window.line_height()).y;
                app.do_now(if up > px(0.0) { Command::Louder } else { Command::Quieter }, window, cx);
            }))
    }

    /// One picture with its name. A click goes to its channel.
    fn small_picture(&self, index: usize, look: &Look, cx: &mut Context<Self>) -> Stateful<Div> {
        let tab = &self.tabs[index];
        let mut label = div()
            .absolute()
            .left_1()
            .bottom_1()
            .max_w_full()
            .truncate()
            .px_1()
            .bg(look.over)
            .text_color(look.over_text)
            .child(tab.name.clone());
        if tab.mentions > 0 {
            label = label.text_color(look.alert);
        }
        div()
            .id(("picture", index))
            .relative()
            .overflow_hidden()
            .bg(look.void)
            .child(screen(tab.picture.clone()).size_full())
            .child(label)
            .child(clickable(&self.areas.clickable, Target::Channel(index)))
            .on_click(cx.listener(move |app, _, window, cx| app.watch(index, window, cx)))
    }

    fn wall(&self, look: &Look, cx: &mut Context<Self>) -> Div {
        let watched = self.watched();
        let others: Vec<usize> = (0..self.tabs.len()).filter(|index| *index != watched).collect();
        let area = div().size_full().bg(look.void);
        let controls = self.shows_controls().then(|| self.controls(look, cx));
        if others.is_empty() {
            return self.watched_picture(area.relative(), look, cx).children(controls);
        }
        let count = cells(others.len());
        let is_pair = others.len() == 1;
        let (columns, rows) = match is_pair {
            true if self.is_tall() => (1, 2),
            true => (2, 1),
            false => (count, count),
        };
        let share = |place: usize, of: usize| relative(place as f32 / of as f32);
        let large_size = |of: usize| share(of.saturating_sub(1).max(1), of);
        let mut large = div().absolute().left_0().top_0().w(large_size(columns)).h(large_size(rows)).p_px();
        large = self.watched_picture(large, look, cx).children(controls);
        let small = others.into_iter().enumerate().map(|(place, index)| {
            // First down the right side, then along the bottom from the left.
            let (column, row) = match place {
                _ if is_pair => (columns - 1, rows - 1),
                place if place < count => (count - 1, place),
                place => (place - count, count - 1),
            };
            let picture = self.small_picture(index, look, cx).size_full();
            let cell = div().absolute().left(share(column, columns)).top(share(row, rows));
            cell.w(share(1, columns)).h(share(1, rows)).p_px().child(picture)
        });
        // As large as it fits, so that no cell has black edges.
        let grid = div().relative().w_full().max_h_full().aspect_ratio(ASPECT * columns as f32 / rows as f32);
        area.flex().items_center().justify_center().child(grid.child(large).children(small.collect::<Vec<_>>()))
    }

    fn stills(&self, look: &Look, cx: &mut Context<Self>) -> Div {
        let mut row = div().size_full().p_1().gap_1().flex().justify_center().overflow_hidden();
        for index in 0..self.tabs.len() {
            let edge = if index == self.current { look.current } else { look.panel };
            let picture = self.small_picture(index, look, cx);
            row = row
                .child(picture.h_full().aspect_ratio(ASPECT).flex_shrink_1().min_w_0().border_2().border_color(edge));
        }
        row
    }

    fn tabs(&self, look: &Look, cx: &mut Context<Self>) -> Div {
        let mut row = div().h_full().flex().items_center().text_size(look.size).font(look.name_font.clone());
        for (index, tab) in self.tabs.iter().enumerate() {
            let is_current = index == self.current;
            let mut name = div()
                .id(("tab", index))
                .relative()
                .child(clickable(&self.areas.clickable, Target::Channel(index)))
                .h_full()
                .px(look.padding)
                .gap_1()
                .flex()
                .items_center()
                .text_color(if is_current { look.text } else { look.dim })
                .child(tab.name.clone())
                .on_click(cx.listener(move |app, _, window, cx| app.watch(index, window, cx)));
            if is_current {
                name = name.bg(look.picked).border_b_2().border_color(look.current);
            }
            row = row.child(name.children(self.marks(index, look)));
        }
        row
    }

    /// Signs behind a name: mentions, a recording, and a pinned picture.
    fn marks(&self, index: usize, look: &Look) -> Vec<Div> {
        let tab = &self.tabs[index];
        let mut marks = Vec::new();
        if tab.mentions > 0 {
            marks.push(div().text_color(look.alert).child(format!("{}", tab.mentions)));
        }
        if self.desk.records(&tab.name) {
            marks.push(div().text_color(look.recording).child("REC"));
        }
        if self.pinned.as_ref() == Some(&tab.name) {
            marks.push(div().text_color(look.dim).child("pinned"));
        }
        marks
    }

    fn channels(&self, look: &Look, cx: &mut Context<Self>) -> Div {
        let mut list = div().size_full().flex().flex_col().py_1().text_size(look.size).line_height(look.line_height);
        for (index, tab) in self.tabs.iter().enumerate() {
            let viewers = tab.info.as_ref().filter(|info| info.since.is_some()).map(|info| short(info.viewers));
            let about = tab
                .info
                .as_ref()
                .map(|info| if info.since.is_some() { info.category.clone() } else { "offline".into() })
                .or_else(|| tab.replay.as_ref().map(|replay| replay.about.title.clone()));
            let name = div()
                .flex()
                .gap_1()
                .font(look.name_font.clone())
                .child(div().flex_1().min_w_0().truncate().child(tab.name.clone()))
                .children(self.marks(index, look))
                .children(viewers.map(|viewers| div().text_color(look.dim).font(look.font.clone()).child(viewers)));
            let mut row = div()
                .id(("channel", index))
                .relative()
                .child(clickable(&self.areas.clickable, Target::Channel(index)))
                .w_full()
                .px(look.padding)
                .py(look.gap)
                .border_l_2()
                .border_color(gpui::transparent_black())
                .child(name)
                .child(div().truncate().text_color(look.dim).children(about))
                .on_click(cx.listener(move |app, _, window, cx| app.watch(index, window, cx)));
            if index == self.current {
                row = row.bg(look.picked).border_color(look.current);
            }
            list = list.child(row);
        }
        list
    }

    /// The title of a stream. Its emoji are images.
    fn stream_title(&self, title: &SharedString, look: &Look, cx: &gpui::App) -> Div {
        let line = div().truncate().font_weight(FontWeight::SEMIBOLD);
        if !emoji::is_in(title) {
            return line.child(title.clone());
        }
        let images = cx.global::<Images>();
        let pieces = emoji::apart(title).into_iter().map(|piece| match piece {
            Piece::Emoji { text, url } => match images.0.get(&url) {
                Some(image) => img(image.clone()).flex_none().size(look.size * 1.2).into_any_element(),
                None => div().child(text).into_any_element(),
            },
            Piece::Word(text) | Piece::Name(text) | Piece::Link(text) | Piece::Emote { name: text, .. } => {
                div().flex_none().child(text).into_any_element()
            }
        });
        line.flex().items_center().children(pieces.collect::<Vec<_>>())
    }

    fn caption(&self, look: &Look, is_over: bool, cx: &gpui::App) -> Div {
        let caption = div().px(look.padding).py_1().text_size(look.size).line_height(look.line_height);
        let Some(tab) = self.tabs.get(self.watched()) else { return caption };
        let dim = if is_over { look.over_dim } else { look.dim };
        if let Some(replay) = &tab.replay {
            let categories = replay.about.categories.join(", ");
            let facts = format!("{}  recorded {}  {categories}", tab.channel_name(), replay.started);
            return caption
                .child(self.stream_title(&replay.about.title, look, cx))
                .child(div().truncate().text_color(dim).child(facts));
        }
        let Some(info) = &tab.info else { return caption.child(tab.name.clone()) };
        let Some(since) = info.since else { return caption.child(format!("{} is offline", info.name)) };
        let time = (chrono::Utc::now() - since).num_seconds() as f64;
        let facts = format!("{}  {}  {} viewers  {}", info.name, info.category, short(info.viewers), duration(time));
        caption.child(self.stream_title(&info.title, look, cx)).child(div().truncate().text_color(dim).child(facts))
    }

    fn title(&self, title: SharedString, look: &Look) -> Div {
        div()
            .flex_none()
            .px(look.padding)
            .py_1()
            .text_size(look.size)
            .font(look.name_font.clone())
            .border_b_1()
            .border_color(look.line)
            .child(title)
    }

    fn chat(&self, chatters: Chatters, look: &Look, is_over: bool, cx: &mut Context<Self>) -> Div {
        let area = div().size_full().flex().flex_col();
        let previous = || self.tabs.iter().find(|tab| Some(&tab.name) == self.previous.as_ref());
        let (title, room) = match chatters {
            Chatters::Current => (None, self.tabs.get(self.current).map(|tab| tab.room.clone())),
            Chatters::Last => match previous() {
                Some(tab) => (Some(tab.name.clone()), Some(tab.room.clone())),
                None => (Some("The last channel shows here".into()), None),
            },
            Chatters::All => (Some("All chats".into()), Some(self.everyone.clone())),
        };
        let Some(room) = room else { return area.children(title.map(|title| self.title(title, look))) };
        room.update(cx, |room, cx| room.lie_over(is_over, cx));
        let newer = room.read(cx).newer();
        let messages = room.cached(StyleRefinement::default().size_full());
        let area =
            area.children(title.map(|title| self.title(title, look))).child(div().flex_1().min_h_0().child(messages));
        if chatters == Chatters::Last {
            return area;
        }
        let newer = (newer > 0)
            .then(|| div().px(look.padding).py_1().text_color(look.alert).child(format!("{newer} newer  G")));
        area.children(newer).child(self.line_for_text(look, cx))
    }

    /// The line below chat, in which the viewer writes.
    fn line_for_text(&self, look: &Look, cx: &mut Context<Self>) -> Div {
        let line = div()
            .flex_none()
            .px(look.padding)
            .py_1()
            .flex()
            .items_center()
            .gap_1()
            .text_size(look.size)
            .border_t_1()
            .border_color(look.line);
        match self.mode {
            Mode::Writing => div().flex_none().children(self.above_the_line(look, cx)).child(line.child(self.text())),
            Mode::Searching => {
                let (place, count) = self.room().map_or((0, 0), |room| room.read(cx).matching());
                line.child("/")
                    .child(self.text())
                    .child(div().text_color(look.dim).child(format!("{place} of {count}")))
            }
            Mode::Normal | Mode::Picking | Mode::Commanding | Mode::Asking => {
                let draft = self.tabs.get(self.current).map(|tab| tab.draft.clone()).filter(|draft| !draft.is_empty());
                let limits = self.tabs.get(self.current).and_then(|tab| tab.limits.clone());
                let is_replay = self.tabs.get(self.current).is_some_and(|tab| tab.replay.is_some());
                let text = draft.unwrap_or_else(|| match (&self.account, limits) {
                    _ if is_replay => "This is a recording".into(),
                    (None, _) => format!("{} to sign in and write", self.key_of(&Command::SignIn)).into(),
                    (Some(_), Some(limits)) => format!("{} to write, {limits}", self.key_of(&Command::Write)).into(),
                    (Some(_), None) => format!("{} to write", self.key_of(&Command::Write)).into(),
                });
                line.text_color(look.faint).child(div().truncate().child(text)).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|app, _, window, cx| app.enter(Mode::Writing, window, cx)),
                )
            }
        }
    }

    /// The keys for a command, or its name if it has none.
    pub(super) fn key_of(&self, command: &Command) -> String {
        self.setup.keys.key_for(command).unwrap_or_else(|| format!(":{}", command.name()))
    }

    fn text(&self) -> Div {
        div().flex_1().min_w_0().child(Input::new(self.input()).appearance(false))
    }

    fn status(&self, look: &Look, cx: &Context<Self>) -> Div {
        let part = |text: SharedString| div().flex_none().child(text);
        let mode = match self.mode {
            Mode::Normal => "NORMAL",
            Mode::Writing => "WRITING",
            Mode::Searching => "SEARCH",
            Mode::Picking => "CHANNEL",
            Mode::Commanding => "COMMAND",
            Mode::Asking => "ANSWER",
        };
        let mut line = div()
            .size_full()
            .px(look.padding)
            .flex()
            .items_center()
            .gap_3()
            .text_size(look.size)
            .overflow_hidden()
            .child(part(mode.into()).font(look.name_font.clone()));
        if let Some(tab) = self.tabs.get(self.watched()) {
            line = line.child(part(tab.name.clone()));
            if let Some(screen) = &tab.screen {
                let behind = screen.behind();
                let place = match (screen.is_paused(), behind > NEARLY_LIVE) {
                    _ if screen.is_saved() => screen.place().unwrap_or_default(),
                    (true, _) => format!("paused, {} behind live", duration(behind)),
                    (false, true) => format!("{} behind live", duration(behind)),
                    (false, false) => {
                        self.trouble.as_ref().map_or("live".to_owned(), |(title, _)| title.to_lowercase())
                    }
                };
                let quality = if screen.is_sharp() { "full" } else { "360p" };
                line = line
                    .child(part(quality.into()).text_color(look.dim))
                    .child(part(place.into()).text_color(look.dim));
            }
        }
        let recordings = self.desk.count();
        if recordings > 0 {
            line = line.child(part(format!("REC {recordings}").into()).text_color(look.recording));
        }
        if self.is_muted {
            line = line.child(part("muted".into()).text_color(look.dim));
        }
        let (place, count) = self.room().map_or((0, 0), |room| room.read(cx).matching());
        if count > 0 && self.mode == Mode::Normal {
            line = line.child(part(format!("match {place} of {count}").into()).text_color(look.dim));
        }
        if let Some(mistake) = self.setup.mistakes.first() {
            line = line.child(div().min_w_0().truncate().text_color(look.alert).child(mistake.clone()));
        } else if let Some((note, _)) = &self.note {
            line = line.child(div().min_w_0().truncate().child(note.clone()));
        }
        line.child(div().flex_1()).child(part(self.typed.join("").into()))
    }

    /// What a player for nerds says about itself.
    pub(super) fn stats(&self, look: &Look) -> Div {
        let mut lines = Vec::new();
        if let Some(tab) = self.tabs.get(self.watched())
            && let Some(screen) = &tab.screen
        {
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
            div().flex().gap_2().child(div().w(px(120.0)).text_color(look.over_dim).child(name)).child(value)
        });
        div()
            .absolute()
            .left_2()
            .top_2()
            .p_2()
            .bg(look.over)
            .text_color(look.over_text)
            .text_size(look.size)
            .children(rows)
    }

    /// A page over everything, in the middle.
    pub(super) fn page(&self, look: &Look) -> Div {
        div()
            .max_h_full()
            .p_4()
            .gap_1()
            .flex()
            .flex_col()
            .bg(look.panel)
            .border_1()
            .border_color(look.line)
            .text_size(look.size)
            .text_color(look.text)
    }

    fn picker(&self, look: &Look, cx: &mut Context<Self>) -> Div {
        let names = self.matching_channels(cx);
        let picked = self.picked.min(names.len().saturating_sub(1));
        let rows = names.into_iter().enumerate().map(|(place, name)| {
            let is_open = self.tabs.iter().any(|tab| tab.name == name);
            let info = self.info_of(&name).filter(|info| info.since.is_some());
            let about = match info {
                Some(info) => format!("{}, {}", info.category, info.title),
                None if is_open => String::new(),
                None => "open".to_owned(),
            };
            let row = div()
                .px_2()
                .py_1()
                .flex()
                .gap_2()
                .child(div().flex_none().font(look.name_font.clone()).child(name))
                .child(div().flex_1().min_w_0().truncate().text_color(look.dim).child(about))
                .child(div().flex_none().text_color(look.dim).children(info.map(|info| short(info.viewers))));
            if place == picked { row.bg(look.picked) } else { row }
        });
        let keys = "Enter goes there. Ctrl-s shows it beside, Ctrl-t opens it behind, Ctrl-x closes it.";
        let hint = match self.tabs.is_empty() {
            true => "Type the name of a channel, as in its address on Twitch.",
            false => keys,
        };
        let first = picked.saturating_sub(MOST - 1);
        self.page(look)
            .w(px(560.0))
            .child(self.text())
            .children(rows.skip(first).take(MOST).collect::<Vec<_>>())
            .child(div().pt_2().text_color(look.faint).child(hint))
    }

    /// What Twitch says about a channel, if it is open or the viewer follows it.
    pub(super) fn info_of(&self, name: &str) -> Option<&Info> {
        let open = self.tabs.iter().find(|tab| tab.name == name).and_then(|tab| tab.info.as_ref());
        open.or_else(|| self.followed.iter().find(|(login, _)| login == name).map(|(_, info)| info))
    }

    /// The commands that fit what was typed.
    fn command_list(&self, look: &Look, cx: &mut Context<Self>) -> Div {
        let names = matching_commands(&self.input().read(cx).value());
        let picked = self.picked.min(names.len().saturating_sub(1));
        let first = picked.saturating_sub(MOST - 1);
        let rows = names.into_iter().enumerate().skip(first).take(MOST).map(|(place, name)| {
            let about = settings::all().find(|setting| name == setting.path).map(|setting| setting.name);
            let key = Command::named(&name).and_then(|command| self.setup.keys.key_for(&command));
            let row = div()
                .px_2()
                .flex()
                .gap_2()
                .child(name)
                .child(div().flex_1().text_color(look.dim).truncate().children(about))
                .child(div().text_color(look.dim).children(key));
            if place == picked { row.bg(look.picked) } else { row }
        });
        let line = div().flex().items_center().child(":").child(self.text());
        self.page(look).w(px(560.0)).child(line).children(rows.collect::<Vec<_>>())
    }

    /// The messages that mention the viewer, over everything.
    fn mentions_page(&self, look: &Look) -> Div {
        let room = self.mentions.clone().cached(StyleRefinement::default().size_full());
        let title = self.title("Mentions. Enter plays the stream from there".into(), look);
        let body = div().flex_1().min_h_0().child(room);
        self.page(look).p_0().w(px(620.0)).h(px(560.0)).child(title).child(body)
    }

    /// The keys that can follow the ones that were typed.
    fn key_menu(&self, look: &Look) -> Option<Div> {
        let keys = self.menu();
        let rows = keys.iter().map(|(key, does)| {
            let key = div().w(px(64.0)).font(look.name_font.clone()).child(key.clone());
            div().w(px(220.0)).flex().child(key).child(div().text_color(look.dim).child(does.replace('-', " ")))
        });
        let rows = div().flex().flex_wrap().children(rows.collect::<Vec<_>>());
        (!keys.is_empty()).then(|| self.page(look).p_2().max_w(px(700.0)).child(rows))
    }

    fn help(&self, look: &Look) -> Div {
        let mut keys: Vec<_> = self.setup.keys.all().collect();
        keys.sort_by(|one, other| one.1.cmp(&other.1));
        let rows = keys.into_iter().map(|(keys, name)| {
            let keys = div().w(px(100.0)).font(look.name_font.clone()).child(keys);
            div().w(px(270.0)).flex().child(keys).child(div().text_color(look.dim).child(name))
        });
        self.page(look).flex_wrap().h(px(480.0)).children(rows.collect::<Vec<_>>())
    }
}

impl Render for App {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.collect_pictures();
        self.areas.clickable.borrow_mut().clear();
        let look = cx.global::<Look>().clone();
        let panes = match self.layout().map(|layout| layout.panes(self.is_tall()).to_vec()) {
            Some(places) => self.panes(&places, Around::Column, false, cx),
            None => vec![],
        };
        let page = match self.mode {
            Mode::Picking => Some(self.picker(&look, cx)),
            Mode::Commanding => Some(self.command_list(&look, cx)),
            Mode::Asking => Some(self.page(&look).w(px(560.0)).child(self.text())),
            _ => match &self.page {
                Some(Page::Help) => Some(self.help(&look)),
                Some(Page::Options(options)) => Some(self.options(options, &look, cx)),
                Some(Page::Card(card)) => Some(self.card(card, &look, cx)),
                Some(Page::SignIn(state)) => Some(self.sign_in_page(state, &look, cx)),
                Some(Page::Mentions) => Some(self.mentions_page(&look)),
                Some(Page::Recordings(page)) => Some(self.library_page(page, &look, cx)),
                None if self.layout().is_none() => Some(self.first_page(&look, cx)),
                None => None,
            },
        };
        let menu = self.key_menu(&look).map(|menu| {
            div().absolute().left_0().right_0().bottom(look.status_height * 2.0).flex().justify_center().child(menu)
        });
        let labels = self.labels(&look);
        let page = page.map(|page| div().absolute().inset_0().p_4().flex().items_center().justify_center().child(page));
        div()
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(Self::press_early))
            .on_key_down(cx.listener(Self::press))
            .on_mouse_move(cx.listener(Self::move_mouse))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::release_mouse))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .gap_px()
            .bg(look.void)
            .font(look.font.clone())
            .text_color(look.text)
            .children(panes)
            .children(menu)
            .children(page)
            .children(labels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wall_has_a_cell_for_every_channel() {
        for others in 1..20 {
            let count = cells(others);
            assert!(others < 2 * count, "{others} pictures in {count} cells");
        }
        assert_eq!((cells(3), cells(5)), (2, 3));
    }
}
