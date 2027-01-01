//! The open channels on screen: as tabs, as a list, as stills, as a wall, and what is on.

use std::cell::Cell;

use gpui::{
    AnyElement, Context, Div, EntityId, FontWeight, InteractiveElement, MouseButton, MouseDownEvent, ParentElement,
    Pixels, ScrollEvent, ScrollHandle, SharedString, Size, Stateful, StatefulInteractiveElement, Styled, Window, black,
    div, img, prelude::FluentBuilder, px, relative,
};

use super::elements::{
    card, category, chip, face, fact, heading, middle, name, push, quiet_key, recording_dot, ringed_face, small,
    viewers,
};
use super::labels::{Target, clickable};
use super::panes::screen;
use super::{App, Tab};
use crate::chat::Piece;
use crate::emoji;
use crate::hint;
use crate::icons::{Icon, icon};
use crate::info::{Info, duration};
use crate::keys::Command;
use crate::layout::arrangement::ASPECT;
use crate::room::Images;
use crate::settings::ALERT_LIVE;
use crate::theme::{CurrentTab, Theme};

/// The least width of a still. With more channels, those around the current one show.
const STILL: f32 = 120.0;

/// The least height of a pane in which the header of a channel has room.
const HEADER: f32 = 112.0;

/// The least height of a pane in which the headers of two channels have room below each other.
const TWO_HEADERS: f32 = 300.0;

/// The least width of a pane in which they have room beside each other.
const TWO_HEADERS_WIDE: f32 = 360.0;

/// The width below which that header has no buttons.
const NARROW_HEADER: f32 = 620.0;

/// The least width at which it shows the face of the channel.
const WIDTH_WITH_FACE: f32 = 300.0;

/// Texts and emoji of a title that lie in boxes of their own. With one for each, a title could fill the stack.
const NESTED: usize = 16;

/// Parts that a row of stills is divided into at least.
const STILLS: usize = 6;

/// How far the list of open channels is scrolled.
#[derive(Default)]
pub(super) struct Switcher {
    scroll: ScrollHandle,
    /// The channel that it was scrolled to last, and the size of the window at that time.
    shown: Cell<(Option<EntityId>, Size<Pixels>)>,
}

impl Switcher {
    /// Lets the next drawing bring the current channel into sight, wherever it is now.
    pub(super) fn follow(&self) {
        self.shown.take();
    }
}

/// The cells of a wall. The large picture covers `large` of them along both sides.
#[derive(Debug, PartialEq)]
struct Grid {
    columns: usize,
    rows: usize,
    large: usize,
}

/// The most small pictures that stand on one side of the large one only.
const ON_ONE_SIDE: usize = 3;

/// A wall for this many small pictures beside a large one.
fn grid(others: usize, is_tall: bool) -> Grid {
    if others > ON_ONE_SIDE {
        let side = (others + 1).div_ceil(2);
        return Grid { columns: side, rows: side, large: side - 1 };
    }
    let (long, short) = (others + 1, others);
    if is_tall {
        Grid { columns: short, rows: long, large: short }
    } else {
        Grid { columns: long, rows: short, large: short }
    }
}

impl Tab {
    /// The name as the channel writes it.
    pub(super) fn title(&self) -> SharedString {
        match (&self.replay, &self.info) {
            (Some(replay), _) => format!("{}, {}", replay.channel, replay.started).into(),
            (None, Some(info)) => info.name.clone(),
            (None, None) => self.name.clone(),
        }
    }
}

impl App {
    /// The face of the channel, also while a recording plays.
    fn face_of(&self, tab: &Tab, size: Pixels, theme: &Theme, cx: &gpui::App) -> AnyElement {
        face(self.info_of(tab.channel_name()), tab.channel_name(), size, theme, cx)
    }

    /// Signs behind a name: mentions, a recording, and a pinned picture.
    pub(super) fn marks(&self, index: usize, theme: &Theme) -> Vec<Div> {
        let tab = &self.tabs[index];
        let mut marks = Vec::new();
        if tab.mentions > 0 {
            let count = div().flex_none().text_color(theme.alert).font_weight(FontWeight::BOLD);
            marks.push(count.child(format!("@{}", tab.mentions)));
        }
        if let Some(figures) = self.desk.figures(&tab.name) {
            marks.push(recording_dot(figures.state, theme));
        }
        if self.pinned.as_ref() == Some(&tab.name) {
            marks.push(div().flex_none().text_color(theme.alert).child(icon(Icon::Pin, theme.scaled(13.0))));
        }
        marks
    }

    /// Lets a list of the open channels scroll, and brings the current one into sight when the viewer goes there or the
    /// window gets another size. There are as many parts in front of the first channel as `before` says.
    fn follow_current(&self, list: Stateful<Div>, before: usize) -> Stateful<Div> {
        let Switcher { scroll, shown } = &self.switcher;
        let now = (self.tabs.get(self.current).map(|tab| tab.room.entity_id()), self.size);
        if shown.replace(now) != now {
            scroll.scroll_to_item(before + self.current);
        }
        list.track_scroll(scroll)
    }

    pub(super) fn tabs(&self, theme: &Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        let row = div().id("tabs").size_full().flex().overflow_x_scroll();
        let mut row = self.follow_current(row, 0).text_size(theme.size).line_height(theme.line_height);
        if theme.radius > px(0.0) {
            row = row.p(theme.scaled(6.0)).gap(theme.scaled(4.0));
        }
        for (index, tab) in self.tabs.iter().enumerate() {
            let is_current = index == self.current;
            let is_filled = is_current && theme.current_tab == CurrentTab::Filled;
            let number_color = if is_filled { theme.on_current } else { theme.faint };
            let face = theme.has_faces_in_tabs.then(|| self.face_of(tab, theme.scaled(22.0), theme, cx));
            let mut one = div()
                .id(("tab", index))
                .group("tab")
                .relative()
                .min_w(theme.scaled(40.0))
                .flex()
                .items_center()
                .gap(theme.scaled(8.0))
                .pl(theme.scaled(14.0))
                .pr(theme.scaled(8.0))
                .rounded(theme.radius)
                .text_color(theme.dim)
                .cursor_pointer()
                .child(clickable(&self.areas.clickable, Target::Channel(index)))
                .children(face)
                .child(div().flex_none().text_color(number_color).child((index + 1).to_string()))
                .child(name(tab.title(), theme).min_w_0().truncate())
                .children(self.marks(index, theme))
                .child(self.close_button(index, theme, cx))
                .on_click(cx.listener(move |app, _, window, cx| app.watch(index, window, cx)))
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |app, _, window, cx| app.close_at(index, window, cx)),
                );
            if is_current {
                one = one.debug_selector(|| "current channel".to_owned());
                one = match theme.current_tab {
                    CurrentTab::Picked => one.bg(theme.picked).text_color(theme.text),
                    CurrentTab::Filled => one.bg(theme.current).text_color(theme.on_current),
                    CurrentTab::Underlined => one.text_color(theme.text).child(
                        div()
                            .absolute()
                            .left(theme.scaled(12.0))
                            .right(theme.scaled(12.0))
                            .bottom_0()
                            .h(px(2.0))
                            .bg(theme.current),
                    ),
                };
            }
            row = row.child(one);
        }
        let more =
            self.icon_button(Icon::Add, theme.scaled(16.0), Command::PickChannel, theme, cx).px(theme.scaled(12.0));
        row.child(more.text_color(theme.dim).hover(|more| more.text_color(theme.text)))
    }

    /// Closes a tab. It shows while the mouse is on that.
    fn close_button(&self, index: usize, theme: &Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id(("close-tab", index))
            .flex_none()
            .p(px(2.0))
            .rounded(theme.radius)
            .invisible()
            .group_hover("tab", |close| close.visible())
            .hover(|close| close.bg(theme.key).text_color(theme.text))
            .child(icon(Icon::Close, theme.scaled(13.0)))
            .on_click(cx.listener(move |app, _, window, cx| {
                cx.stop_propagation();
                app.close_at(index, window, cx);
            }))
    }

    pub(super) fn channels(&self, theme: &Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        let title = |text: &'static str, count: usize| {
            div()
                .flex_none()
                .flex()
                .items_center()
                .justify_between()
                .h(theme.bar_height)
                .px(theme.scaled(12.0))
                .text_size(small(theme))
                .text_color(theme.faint)
                .child(text)
                .child(count.to_string())
        };
        let open: Vec<_> = (0..self.tabs.len())
            .map(|index| {
                let tab = &self.tabs[index];
                let about = tab.replay.as_ref().map(|replay| replay.about.title.clone());
                let row = self.channel_row(&tab.title(), tab.info.as_ref(), about, Some(index), theme, cx);
                row.child(clickable(&self.areas.clickable, Target::Channel(index)))
                    .on_click(cx.listener(move |app, _, window, cx| app.watch(index, window, cx)))
            })
            .collect();
        let others: Vec<&(String, Info)> =
            self.followed.iter().filter(|(login, _)| !self.tabs.iter().any(|tab| tab.name == *login)).collect();
        let count = others.len();
        let follows: Vec<_> = others
            .into_iter()
            .map(|(login, info)| {
                let channel = login.clone();
                self.channel_row(&info.name, Some(info), None, None, theme, cx)
                    .on_click(cx.listener(move |app, _, window, cx| app.go_to(&channel, window, cx)))
            })
            .collect();
        let more = div()
            .flex()
            .items_center()
            .gap(theme.scaled(6.0))
            .px(theme.scaled(12.0))
            .py(theme.scaled(6.0))
            .text_color(theme.faint)
            .child(icon(Icon::Add, theme.scaled(14.0)))
            .child("Open")
            .child(quiet_key(self.key_of(&Command::PickChannel), theme));
        let more =
            self.button("more-channels", more, Command::PickChannel, cx).hover(|more| more.text_color(theme.text));
        self.follow_current(div().id("channels").size_full().overflow_y_scroll(), 1)
            .text_size(theme.size)
            .line_height(theme.scaled(18.0))
            .px(if theme.radius > px(0.0) { theme.scaled(8.0) } else { px(0.0) })
            .child(title("Open", self.tabs.len()))
            .children(open)
            .child(more)
            .children(self.account.is_some().then(|| title("Live now", count)))
            .children(follows)
    }

    /// The faces of the open channels, for a narrow window.
    pub(super) fn channel_faces(&self, theme: &Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        let row = || div().relative().flex_none().w_full().h(theme.scaled(44.0)).flex().items_center().justify_center();
        let mark =
            || div().absolute().left_0().top(theme.scaled(6.0)).bottom(theme.scaled(6.0)).w(px(3.0)).bg(theme.current);
        let faces = self.tabs.iter().enumerate().map(|(index, tab)| {
            let row = row().id(("face", index)).cursor_pointer().hover(|row| row.bg(theme.picked));
            let row = row.when(index == self.current, |row| row.debug_selector(|| "current channel".to_owned()));
            row.child(clickable(&self.areas.clickable, Target::Channel(index)))
                .children((index == self.current).then(mark))
                .child(self.face_of(tab, theme.scaled(30.0), theme, cx))
                .tooltip(hint::with_key(tab.title(), (index + 1).to_string()))
                .on_click(cx.listener(move |app, _, window, cx| app.watch(index, window, cx)))
        });
        let faces: Vec<_> = faces.collect();
        let more = row().text_color(theme.dim).child(self.icon_button(
            Icon::Add,
            theme.scaled(18.0),
            Command::PickChannel,
            theme,
            cx,
        ));
        let list = self.follow_current(div().id("channel-faces").size_full().overflow_y_scroll(), 0);
        list.py(theme.scaled(4.0)).children(faces).child(more)
    }

    /// A channel with its face, its name, what it does and how many watch.
    fn channel_row(
        &self,
        channel: &SharedString,
        info: Option<&Info>,
        about: Option<SharedString>,
        index: Option<usize>,
        theme: &Theme,
        cx: &gpui::App,
    ) -> Stateful<Div> {
        let is_current = index == Some(self.current);
        let viewers = info.filter(|info| info.since.is_some()).map(|info| viewers(info.viewers, theme));
        let what = about
            .or_else(|| info.map(|info| if info.since.is_some() { info.category.clone() } else { "Offline".into() }));
        let number = index.map(|index| {
            div().flex_none().text_color(theme.faint).child((index + 1).to_string()).mr(theme.scaled(5.0))
        });
        let title = name(channel.clone(), theme).min_w_0().truncate();
        let title = if index.is_none() { title.font(theme.font.clone()).text_color(theme.dim) } else { title };
        let first = div()
            .flex()
            .items_center()
            .h(theme.scaled(18.0))
            .children(number)
            .child(title)
            .child(div().flex_1())
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(theme.scaled(7.0))
                    .pl(theme.scaled(8.0))
                    .children(index.map(|index| self.marks(index, theme)).unwrap_or_default()),
            );
        let second = div()
            .flex()
            .gap(theme.scaled(8.0))
            .h(theme.scaled(17.0))
            .text_size(small(theme))
            .text_color(theme.dim)
            .child(div().flex_1().min_w_0().truncate().children(what))
            .children(viewers);
        let mut row = div()
            .id(SharedString::from(format!("channel {channel} {index:?}")))
            .relative()
            .flex()
            .items_center()
            .gap(theme.scaled(10.0))
            .h(if theme.has_faces_in_list { theme.scaled(50.0) } else { theme.scaled(40.0) })
            .px(theme.scaled(12.0))
            .rounded(theme.radius)
            .cursor_pointer()
            .hover(|row| row.bg(theme.picked.opacity(0.6)))
            .children(theme.has_faces_in_list.then(|| match index {
                Some(index) => self.face_of(&self.tabs[index], theme.scaled(30.0), theme, cx),
                None => face(info, channel, theme.scaled(30.0), theme, cx),
            }))
            .child(div().flex_1().min_w_0().child(first).child(second));
        if is_current && theme.current_tab == CurrentTab::Underlined {
            row = row.child(
                div().absolute().left_0().top(theme.scaled(8.0)).bottom(theme.scaled(8.0)).w(px(2.0)).bg(theme.current),
            );
        } else if is_current {
            row = row.bg(theme.picked);
        }
        row.when(is_current, |row| row.debug_selector(|| "current channel".to_owned()))
    }

    /// The name of a channel over its picture.
    pub(super) fn label_over(&self, index: usize, role: Option<Icon>, theme: &Theme) -> Div {
        let tab = &self.tabs[index];
        div()
            .absolute()
            .left_0()
            .bottom_0()
            .max_w_full()
            .flex()
            .items_center()
            .gap(theme.scaled(9.0))
            .px(theme.scaled(11.0))
            .py(theme.scaled(4.0))
            .overflow_hidden()
            .bg(theme.over)
            .text_color(theme.over_text)
            .text_size(theme.size)
            .line_height(theme.line_height)
            .child(div().flex_none().text_color(theme.over_dim).child((index + 1).to_string()))
            .child(name(tab.title(), theme).min_w_0().truncate())
            .children(self.marks(index, theme))
            .children(
                role.map(|role| div().flex_none().text_color(theme.over_dim).child(icon(role, theme.scaled(14.0)))),
            )
    }

    /// Puts the watched picture into `area`, and over it what belongs there.
    pub(super) fn watched_picture(&self, area: Div, theme: &Theme, cx: &mut Context<Self>) -> Div {
        area.child(screen(self.last.clone()).size_full())
            .children(self.over_picture(theme, cx))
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

    /// A picture that a click brings to the front.
    fn small_picture(&self, index: usize, theme: &Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id(("picture", index))
            .relative()
            .overflow_hidden()
            .bg(black())
            .cursor_pointer()
            .child(screen(self.tabs[index].picture.clone()).size_full())
            .children(self.offline_note(index, theme))
            .child(clickable(&self.areas.clickable, Target::Channel(index)))
            .on_click(cx.listener(move |app, _, window, cx| app.watch(index, window, cx)))
    }

    /// Says why a small picture is black.
    fn offline_note(&self, index: usize, theme: &Theme) -> Option<Div> {
        let is_offline = self.tabs[index].info.as_ref().is_some_and(|info| info.since.is_none());
        is_offline.then(|| middle().text_color(theme.over_dim).text_size(small(theme)).child("Offline"))
    }

    pub(super) fn wall(&self, size: Size<f32>, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let watched = self.watched();
        let others: Vec<usize> = (0..self.tabs.len()).filter(|index| *index != watched).collect();
        let area = div().size_full();
        let large = |app: &Self, area: Div, height: f32, cx: &mut Context<Self>| {
            let label = (!app.tabs.is_empty()).then(|| app.label_over(watched, Some(Icon::Sound), theme));
            let controls = app.shows_controls().then(|| app.controls(theme, cx));
            let picture = app.watched_picture(area.overflow_hidden().bg(black()), theme, cx);
            let picture = picture.children(label).children(controls);
            picture.children(app.ended_card(height, theme, cx)).children(app.corner(height, theme, cx))
        };
        if others.is_empty() {
            return large(self, area.relative(), size.height, cx);
        }
        let Grid { columns, rows, large: large_cells } = grid(others.len(), self.is_tall());
        let share = |place: usize, of: usize| relative(place as f32 / of as f32);
        let cell = || div().absolute().p(px(1.0));
        // As large as it fits, so that no cell has black edges.
        let shape = ASPECT * columns as f32 / rows as f32;
        let height = size.height.min(size.width / shape) * large_cells as f32 / rows as f32;
        let main = large(self, div().relative().size_full(), height, cx);
        let main = cell().left_0().top_0().w(share(large_cells, columns)).h(share(large_cells, rows)).child(main);
        let small = others.into_iter().enumerate().map(|(place, index)| {
            // First down the right side, if there is one, then along the bottom from the left.
            let beside = if columns > large_cells { rows } else { 0 };
            let (column, row) = if place < beside { (large_cells, place) } else { (place - beside, large_cells) };
            let picture = self.small_picture(index, theme, cx).size_full().child(self.label_over(index, None, theme));
            let cell = cell().left(share(column, columns)).top(share(row, rows));
            cell.w(share(1, columns)).h(share(1, rows)).child(picture)
        });
        let grid = div().relative().w_full().max_h_full().aspect_ratio(shape);
        area.flex().items_center().justify_center().child(grid.child(main).children(small.collect::<Vec<_>>()))
    }

    /// The channels as moving pictures, with their names below. In a narrow pane they stand one below another.
    pub(super) fn stills(&self, width: f32, height: f32, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let is_column = height > width;
        let count = self.tabs.len();
        let fitting = if is_column { height * ASPECT / width } else { px(width) / theme.scaled(STILL) };
        let fitting = (fitting as usize).clamp(1, count.max(1));
        let first = self.current.saturating_sub(fitting / 2).min(count - fitting.min(count));
        let mut area = div().size_full().flex().overflow_hidden().text_size(theme.size);
        if is_column {
            area = area.flex_col();
        }
        for index in first..(first + fitting).min(count) {
            let is_current = index == self.current;
            let picture = self.small_picture(index, theme, cx);
            let shade = div().absolute().inset_0().bg(black().opacity(0.25));
            if is_column {
                let picture = picture.w_full().aspect_ratio(ASPECT).child(self.label_over(index, None, theme));
                let picture = picture.when(is_current, |one| one.debug_selector(|| "current channel".to_owned()));
                area = area.child(picture);
                continue;
            }
            let picture = picture.w_full().aspect_ratio(ASPECT).children((!is_current).then_some(shade));
            let label = div()
                .flex()
                .items_center()
                .gap(theme.scaled(7.0))
                .h(theme.scaled(25.0))
                .px(theme.scaled(8.0))
                .overflow_hidden()
                .child(div().flex_none().text_color(theme.faint).child((index + 1).to_string()))
                .child(name(self.tabs[index].title(), theme).min_w_0().truncate())
                .child(div().flex_1())
                .children(self.marks(index, theme));
            let mut one = div()
                .relative()
                .flex_none()
                .w(px(width / fitting.max(STILLS) as f32))
                .h_full()
                .text_color(theme.dim)
                .child(picture)
                .child(label);
            if is_current {
                let line = div().absolute().left_0().right_0().top_0().h(px(3.0)).bg(theme.current);
                one = one.bg(theme.picked).text_color(theme.text).child(line);
            }
            area = area.child(one);
        }
        area
    }

    /// The title of a stream on one line. Its emoji are images.
    pub(super) fn stream_title(&self, title: &SharedString, cx: &gpui::App) -> Div {
        let theme = cx.global::<Theme>();
        if !emoji::is_in(title) {
            return div().min_w_0().truncate().child(title.clone());
        }
        let images = cx.global::<Images>();
        let pieces = emoji::apart(title).into_iter().map(|piece| {
            let part = div().flex_none();
            match piece {
                Piece::Emoji { url, .. } if images.0.contains_key(&url) => {
                    part.child(img(images.0[&url].clone()).size(theme.size * 1.2))
                }
                Piece::Emoji { text, .. }
                | Piece::Word(text)
                | Piece::Name(text)
                | Piece::Link(text)
                | Piece::Emote { name: text, .. } => {
                    part.max_w_full().truncate().debug_selector(|| "end of the title".to_owned()).child(text)
                }
            }
        });
        let mut pieces: Vec<Div> = pieces.collect();
        let last = pieces.split_off(pieces.len().min(NESTED));
        let row = || div().min_w_0().flex().items_center();
        // Every piece has the room that the ones before it leave. So the text that does not fit ends with an ellipsis.
        let line = pieces.into_iter().rfold(row().children(last), |rest, piece| row().child(piece).child(rest));
        line.overflow_hidden().debug_selector(|| "title".to_owned())
    }

    /// The title of what plays, and a few facts about it.
    fn about(&self, tab: &Tab, theme: &Theme) -> (SharedString, Vec<Div>) {
        if let Some(replay) = &tab.replay {
            let categories = replay.about.categories.join(", ");
            let mut facts = Vec::new();
            facts.extend((!categories.is_empty()).then(|| category(categories, theme)));
            facts.push(fact(Icon::Day, replay.started.clone(), theme));
            let length = tab.screen.as_ref().and_then(|screen| screen.length());
            facts.extend(length.map(|length| fact(Icon::Uptime, duration(length), theme)));
            return (replay.about.title.clone(), facts);
        }
        let Some(info) = &tab.info else { return (SharedString::default(), Vec::new()) };
        let Some(uptime) = info.uptime() else {
            return (SharedString::default(), vec![fact(Icon::Offline, "Offline", theme)]);
        };
        let mut facts = Vec::new();
        facts.extend((!info.category.is_empty()).then(|| category(info.category.clone(), theme)));
        let uptime = fact(Icon::Uptime, duration(uptime), theme).debug_selector(|| "uptime".to_owned());
        facts.extend([viewers(info.viewers, theme), uptime]);
        (info.title.clone(), facts)
    }

    fn facts(facts: Vec<Div>, theme: &Theme) -> Div {
        div().flex().items_center().gap(theme.scaled(16.0)).overflow_hidden().children(facts)
    }

    /// What is on in the watched channel, and in the second one if there is room for it.
    pub(super) fn captions(&self, room: Size<f32>, theme: &Theme, cx: &mut Context<Self>) -> Div {
        if px(room.height) < theme.scaled(HEADER) {
            return self.caption_line(theme, cx);
        }
        let is_column = px(room.height) >= theme.scaled(TWO_HEADERS);
        let has_room = is_column || px(room.width) >= theme.scaled(TWO_HEADERS_WIDE);
        let second = self.tabs.iter().position(|tab| has_room && Some(&tab.name) == self.second.as_ref());
        let shown: Vec<usize> =
            self.tabs.get(self.watched()).map(|_| self.watched()).into_iter().chain(second).collect();
        let width = if is_column { room.width } else { room.width / shown.len().max(1) as f32 };
        let headers = shown.into_iter().map(|index| {
            let part = div().flex().min_w_0().child(self.channel_header(index, width, theme, cx));
            if is_column { part.w_full() } else { part.flex_1() }
        });
        let headers = headers.collect::<Vec<_>>();
        let area = div().size_full().flex().items_start().gap(theme.scaled(10.0)).p(theme.scaled(10.0));
        let area = if is_column { area.flex_col() } else { area };
        area.text_size(theme.size).line_height(theme.line_height).children(headers)
    }

    /// Whose stream it is, what is on, and what can be done with it.
    fn channel_header(&self, index: usize, width: f32, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let tab = &self.tabs[index];
        let info = self.info_of(tab.channel_name());
        let live = tab.info.as_ref().filter(|info| tab.replay.is_none() && info.since.is_some());
        let face = ringed_face(info, tab.channel_name(), live.is_some(), theme.scaled(60.0), theme, cx);
        let (title, facts) = self.about(tab, theme);
        let heading =
            div().flex().items_center().gap(theme.scaled(9.0)).child(heading(tab.title(), 20.0, theme).truncate());
        let title_size = theme.size * (15.0 / 13.0);
        let mut texts = div()
            .debug_selector(|| format!("header {index}"))
            .flex_1()
            .min_w_0()
            .child(heading.children(self.marks(index, theme)))
            .child(self.stream_title(&title, cx).text_size(title_size).line_height(title_size * 1.45));
        let mut facts = facts;
        if let Some(live) = live {
            let cover = live.cover.as_ref().and_then(|url| cx.global::<Images>().0.get(url));
            let cover = cover.map(|cover| img(cover.clone()).w(theme.scaled(18.0)).h(theme.scaled(24.0)));
            let category = (!live.category.is_empty()).then(|| {
                facts.remove(0);
                let has_cover = cover.is_some();
                let category = chip("", theme).gap(theme.scaled(8.0)).overflow_hidden().text_color(theme.text);
                let category = category.when(has_cover, |category| category.pl_0()).children(cover);
                let category = category.children((!has_cover).then(|| icon(Icon::Category, theme.scaled(14.0))));
                category.max_w_full().child(div().min_w_0().truncate().child(live.category.clone()))
            });
            let tags = live.tags.iter().map(|tag| chip(tag.clone(), theme));
            let chips = div()
                .flex()
                .flex_wrap()
                .gap(theme.scaled(6.0))
                .mt(theme.scaled(6.0))
                .h(theme.scaled(24.0))
                .overflow_hidden();
            texts = texts.child(chips.children(category).children(tags));
        }
        let facts = Self::facts(facts, theme).text_color(theme.dim);
        let header = card(theme)
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(theme.scaled(16.0))
            .px(theme.scaled(18.0))
            .py(theme.scaled(14.0));
        if px(width) < theme.scaled(NARROW_HEADER) {
            let face = (px(width) >= theme.scaled(WIDTH_WITH_FACE)).then_some(face);
            // The time goes to another line if it does not fit, and that one is out of sight.
            let facts = facts.when(live.is_some(), |facts| facts.flex_wrap().h(theme.line_height));
            return header.children(face).child(texts.child(facts.mt(theme.scaled(6.0)).gap_x(theme.scaled(12.0))));
        }
        let can_act = tab.replay.is_none() && index == self.current;
        let buttons = can_act.then(|| self.channel_buttons(tab, theme, cx));
        let side =
            div().flex().flex_col().flex_none().items_end().gap(theme.scaled(10.0)).child(facts).children(buttons);
        header.child(face).child(texts).child(side)
    }

    /// What can be done with the current channel.
    fn channel_buttons(&self, tab: &Tab, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let is_recorded = self.desk.records(&tab.name);
        let has_alert = self.setup.settings.words(&ALERT_LIVE).contains(&tab.name);
        let mut pressable = |part: Div, does: Command| {
            let hint = hint::with_key(does.does(), self.key_of(&does));
            let id = SharedString::from(format!("header {}", does.name()));
            self.button(id, part, does, cx).hover(|part| part.bg(theme.edge)).tooltip(hint)
        };
        let record = match is_recorded {
            true => push(Icon::Stop, Some("Stop"), theme).text_color(theme.recording).border_color(theme.recording),
            false => push(Icon::Record, Some("Record"), theme),
        };
        let bell = push(Icon::Alerts, None, theme);
        let bell = if has_alert { bell.bg(theme.current).text_color(theme.on_current) } else { bell };
        div()
            .flex()
            .gap(theme.scaled(8.0))
            .child(pressable(record, Command::Record))
            .child(pressable(push(Icon::Clip, Some("Clip"), theme), Command::Clip))
            .child(pressable(bell, Command::AlertAbout))
            .child(pressable(push(Icon::Browser, None, theme), Command::OpenOnTwitch))
    }

    /// What is on, in a single line.
    pub(super) fn caption_line(&self, theme: &Theme, cx: &gpui::App) -> Div {
        let Some(tab) = self.tabs.get(self.watched()) else { return div() };
        let (title, facts) = self.about(tab, theme);
        div()
            .size_full()
            .flex()
            .items_center()
            .gap(theme.scaled(12.0))
            .px(theme.scaled(12.0))
            .bg(theme.panel)
            .text_size(theme.size)
            .line_height(theme.size * 1.7)
            .child(self.face_of(tab, theme.scaled(24.0), theme, cx))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font(theme.name_font.clone())
                    .text_size(theme.size * (16.0 / 13.0))
                    .child(tab.title()),
            )
            .child(self.stream_title(&title, cx).flex_1())
            .child(Self::facts(facts, theme).min_w_0().max_w(relative(0.5)).text_color(theme.dim))
    }

    /// The name of the channel in large letters, what is on, and the names of all channels.
    pub(super) fn names(&self, theme: &Theme, cx: &gpui::App) -> Div {
        let Some(tab) = self.tabs.get(self.current) else { return div() };
        let (title, facts) = self.about(tab, theme);
        let all = self.tabs.iter().enumerate().map(|(index, tab)| {
            let is_current = index == self.current;
            let name = div()
                .flex()
                .flex_none()
                .items_center()
                .gap(theme.scaled(5.0))
                .child((index + 1).to_string())
                .child(tab.title())
                .children(self.marks(index, theme));
            if is_current { name.text_color(theme.over_text).font_weight(FontWeight::BOLD) } else { name }
        });
        let big = theme.size * (44.0 / 13.0);
        let title_size = theme.size * (17.0 / 13.0);
        let heading = div()
            .flex()
            .gap(theme.scaled(14.0))
            .text_size(big)
            .line_height(big * 1.1)
            .child(div().text_color(theme.over_dim).child((self.current + 1).to_string()))
            .child(div().min_w_0().truncate().font(theme.name_font.clone()).child(tab.title()));
        div()
            .max_w(relative(0.62))
            .flex()
            .flex_col()
            .gap(theme.scaled(10.0))
            .px(theme.scaled(26.0))
            .pt(theme.scaled(18.0))
            .pb(theme.scaled(20.0))
            .bg(theme.over)
            .text_color(theme.over_text)
            .text_size(theme.size)
            .line_height(theme.line_height)
            .child(heading)
            .child(self.stream_title(&title, cx).text_size(title_size).line_height(title_size * 1.35))
            .child(Self::facts(facts, theme).text_color(theme.over_dim))
            .child(div().flex().flex_wrap().gap_x(theme.scaled(24.0)).text_color(theme.over_dim).children(all))
    }

    /// The channels that mentioned the viewer, for a layout without tabs.
    pub(super) fn nudge(&self, theme: &Theme) -> Option<Div> {
        let named: Vec<_> = (0..self.tabs.len())
            .filter(|index| self.tabs[*index].mentions > 0)
            .flat_map(|index| {
                let number = div().text_color(theme.over_dim).child((index + 1).to_string());
                [number, name(self.tabs[index].title(), theme)].into_iter().chain(self.marks(index, theme))
            })
            .collect();
        (!named.is_empty()).then(|| {
            div()
                .absolute()
                .left_0()
                .top_0()
                .flex()
                .items_center()
                .gap(theme.scaled(9.0))
                .px(theme.scaled(12.0))
                .py(theme.scaled(5.0))
                .bg(theme.over)
                .text_color(theme.over_text)
                .text_size(theme.size)
                .children(named)
        })
    }

    /// Closes the channel at `index`.
    fn close_at(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index == self.current {
            return self.do_now(Command::CloseChannel, window, cx);
        }
        self.close_beside(index);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use chrono::{TimeDelta, Utc};
    use gpui::{TestAppContext, size};

    use super::*;
    use crate::app::trial::Trial;
    use crate::layout::Layout;

    #[gpui::test]
    fn the_current_channel_is_in_sight_among_many(cx: &mut TestAppContext) {
        fn check(trial: &mut Trial, after: &str) {
            for _ in 0..2 {
                trial.app(|_, _, cx| cx.notify());
                trial.pass(Duration::from_millis(20));
            }
            let current = trial.cx.debug_bounds("current channel").expect("the current channel");
            let size = trial.app(|app, _, _| app.size);
            assert!(current.left() >= px(0.0) && current.right() <= size.width, "{after}: {current:?}");
            assert!(current.top() >= px(0.0) && current.bottom() <= size.height, "{after}: {current:?}");
        }

        let names: Vec<String> = (1..=60).map(|number| format!("channel_{number}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let list = include_str!("../../files/layouts/rail.kdl");
        let tabs = include_str!("../../tests/files/layouts/strip.kdl");
        let stills = "panes { row { picture; stills width=\"18%\" }; status }";
        for (font, layout) in [("9", list), ("28", list), ("13", tabs), ("13", stills)] {
            let mut trial = Trial::start(&format!("theme.font-size {font}"), &names, cx);
            trial.app(|app, _, cx| {
                app.setup.layouts = vec![("this".into(), Layout::read(layout).expect("a layout"))];
                cx.notify();
            });
            for keys in ["6 0 g t", "5 0 < <", "3 g t", "5 0 > >", "1 g t", "5 0 g t"] {
                trial.press(keys);
                check(&mut trial, keys);
            }
            trial.app(|app, _, _| app.switcher = Switcher::default());
            check(&mut trial, "a new start");
            trial.cx.simulate_resize(size(px(1280.0), px(400.0)));
            check(&mut trial, "a lower window");
        }
    }

    #[gpui::test]
    fn headers_of_two_channels_have_room_for_their_texts(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry", "offline"], cx);
        trial.press("s");
        for (width, height, count) in [(1920.0, 1200.0, 2), (1920.0, 1040.0, 2), (1280.0, 800.0, 2), (1366.0, 768.0, 1)]
        {
            trial.cx.simulate_resize(size(px(width), px(height)));
            trial.pass(Duration::from_millis(20));
            let headers = ["header 0", "header 1"].map(|header| trial.cx.debug_bounds(header));
            assert_eq!(headers.iter().flatten().count(), count, "in {width} x {height}");
            for header in headers.into_iter().flatten() {
                assert!(header.size.width > px(160.0), "{header:?} in {width} x {height}");
                assert!(header.bottom() < px(height), "{header:?} in {width} x {height}");
            }
        }
    }

    #[gpui::test]
    fn a_narrow_header_shows_the_whole_time_or_none(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry", "offline"], cx);
        trial.press("s");
        trial.app(|app, _, cx| {
            let since = Some(Utc::now() - TimeDelta::hours(12));
            app.hear_info("ferry", Info { name: "Ferry".into(), viewers: 45_200, since, ..Info::default() }, cx);
        });
        for (width, height) in [(1280.0, 800.0), (1100.0, 800.0), (900.0, 700.0)] {
            trial.cx.simulate_resize(size(px(width), px(height)));
            trial.pass(Duration::from_millis(20));
            let [header, uptime] =
                ["header 0", "uptime"].map(|name| trial.cx.debug_bounds(name).unwrap_or_else(|| panic!("{name}")));
            let is_out_of_sight = uptime.top() >= header.bottom();
            assert!(
                is_out_of_sight || uptime.right() <= header.right(),
                "{uptime:?} in {header:?} in {width} x {height}"
            );
        }
    }

    #[gpui::test]
    fn a_title_with_emoji_ends_inside_its_box(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry"], cx);
        let long = "long ".repeat(60);
        for title in [format!("🔴 DROPS 🔴 {long}"), format!("{long}🔥 end"), "🔴a".repeat(70)] {
            let is_nested = title.contains(&long);
            let info = Info { title: title.into(), since: Some(Utc::now()), ..Info::default() };
            trial.app(|app, _, cx| app.hear_info("ferry", info, cx));
            let line = trial.cx.debug_bounds("title").expect("a title");
            let end = trial.cx.debug_bounds("end of the title").expect("its last text");
            assert!(!is_nested || end.right() <= line.right(), "{end:?} in {line:?}");
        }
    }

    #[test]
    fn a_wall_has_a_cell_for_every_channel() {
        for others in 1..20 {
            for is_tall in [true, false] {
                let grid = grid(others, is_tall);
                let free = grid.columns * grid.rows - grid.large * grid.large;
                assert!((others..=others + 1).contains(&free), "{others} pictures in {grid:?}");
            }
        }
        assert_eq!(grid(2, false), Grid { columns: 3, rows: 2, large: 2 });
        assert_eq!(grid(5, false), Grid { columns: 3, rows: 3, large: 2 });
    }
}
