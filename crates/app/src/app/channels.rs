//! The open channels on screen: as tabs, as a list, as stills, as a wall, and what is on.

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement,
    ScrollEvent, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, black, div, img, px, relative,
};

use super::elements::{dot, face, graph, name, quiet_key, small};
use super::labels::{Target, clickable};
use super::panes::screen;
use super::{App, Tab};
use crate::chat::Piece;
use crate::emoji;
use crate::info::{Info, duration, short};
use crate::keys::Command;
use crate::layout::arrangement::ASPECT;
use crate::look::{CurrentTab, Look};
use crate::room::Images;

/// The width below which tabs have no graph.
const TIGHT: f32 = 1000.0;

/// The width of a tab with a short name and nothing else.
const TAB: f32 = 130.0;

/// The least width of a still. With more channels, those around the current one show.
const STILL: f32 = 120.0;

/// Parts that a row of stills is divided into at least.
const STILLS: usize = 6;

/// How many cells the pictures around the large one need along each side. The large one covers all but one.
fn cells(others: usize) -> usize {
    (others + 1).div_ceil(2).max(2)
}

/// Milliseconds since 1970.
pub(super) fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

impl Tab {
    /// The name as the channel writes it.
    pub(super) fn title(&self) -> SharedString {
        self.info.as_ref().filter(|_| self.replay.is_none()).map_or(self.name.clone(), |info| info.name.clone())
    }

    fn graph(&self, stretches: usize, color: gpui::Hsla) -> impl IntoElement {
        graph(self.pace.lately(now(), stretches), color)
    }
}

impl App {
    /// Signs behind a name: mentions, a recording, and a pinned picture.
    pub(super) fn marks(&self, index: usize, look: &Look) -> Vec<Div> {
        let tab = &self.tabs[index];
        let mut marks = Vec::new();
        if tab.mentions > 0 {
            let count = div().flex_none().text_color(look.alert).font_weight(FontWeight::BOLD);
            marks.push(count.child(format!("@{}", tab.mentions)));
        }
        if self.desk.records(&tab.name) {
            marks.push(dot(look));
        }
        if self.pinned.as_ref() == Some(&tab.name) {
            let screen = div().flex_none().w(px(14.0)).h(px(9.0)).border_1().border_color(look.text).bg(look.alert);
            marks.push(screen);
        }
        marks
    }

    pub(super) fn tabs(&self, width: f32, look: &Look, cx: &mut Context<Self>) -> Div {
        let mut row = div().size_full().flex().overflow_hidden().text_size(look.size).line_height(look.line_height);
        if look.radius > px(0.0) {
            row = row.p(px(6.0)).gap(px(4.0));
        }
        let has_graphs = width >= TIGHT && width / self.tabs.len().max(1) as f32 >= TAB * 1.3;
        for (index, tab) in self.tabs.iter().enumerate() {
            let is_current = index == self.current;
            let is_filled = is_current && look.current_tab == CurrentTab::Filled;
            let number_color = if is_filled { look.on_current } else { look.faint };
            let face = look.has_faces_in_tabs.then(|| face(tab.info.as_ref(), &tab.name, px(22.0), look, cx));
            let graph =
                has_graphs.then(|| div().flex_none().w(px(46.0)).h(px(13.0)).child(tab.graph(18, number_color)));
            let mut one = div()
                .id(("tab", index))
                .relative()
                .min_w(px(40.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .px(px(14.0))
                .rounded(look.radius)
                .text_color(look.dim)
                .cursor_pointer()
                .child(clickable(&self.areas.clickable, Target::Channel(index)))
                .children(face)
                .child(div().flex_none().text_color(number_color).child((index + 1).to_string()))
                .child(name(tab.title(), look).min_w_0().truncate())
                .children(self.marks(index, look))
                .children(graph)
                .on_click(cx.listener(move |app, _, window, cx| app.watch(index, window, cx)))
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |app, _, window, cx| app.close_at(index, window, cx)),
                );
            if is_current {
                one = match look.current_tab {
                    CurrentTab::Picked => one.bg(look.picked).text_color(look.text),
                    CurrentTab::Filled => one.bg(look.current).text_color(look.on_current),
                    CurrentTab::Underlined => one
                        .text_color(look.text)
                        .child(div().absolute().left(px(12.0)).right(px(12.0)).bottom_0().h(px(2.0)).bg(look.current)),
                };
            }
            row = row.child(one);
        }
        let more = div()
            .id("more-channels")
            .relative()
            .flex_none()
            .flex()
            .items_center()
            .px(px(14.0))
            .text_color(look.faint)
            .cursor_pointer()
            .hover(|more| more.text_color(look.text))
            .child(clickable(&self.areas.clickable, Target::Command(Command::PickChannel)))
            .child("+")
            .on_click(cx.listener(|app, _, window, cx| app.do_now(Command::PickChannel, window, cx)));
        row.child(more)
    }

    pub(super) fn channels(&self, look: &Look, cx: &mut Context<Self>) -> Stateful<Div> {
        let title = |text: &'static str, count: Option<usize>| {
            div()
                .flex_none()
                .flex()
                .items_center()
                .justify_between()
                .h(look.bar_height)
                .px(px(12.0))
                .text_size(small(look))
                .text_color(look.faint)
                .child(text)
                .children(count.map(|count| count.to_string()))
        };
        let open: Vec<_> = (0..self.tabs.len())
            .map(|index| {
                let tab = &self.tabs[index];
                let about = tab.replay.as_ref().map(|replay| replay.about.title.clone());
                let row = self.channel_row(&tab.title(), tab.info.as_ref(), about, Some(index), look, cx);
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
                self.channel_row(&info.name, Some(info), None, None, look, cx)
                    .on_click(cx.listener(move |app, _, window, cx| app.go_to(&channel, window, cx)))
            })
            .collect();
        let signs_in = self.account.is_none().then(|| {
            div()
                .id("sign-in-from-list")
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .px(px(12.0))
                .py(px(2.0))
                .text_color(look.dim)
                .cursor_pointer()
                .hover(|hint| hint.text_color(look.text))
                .child(quiet_key(self.key_of(&Command::SignIn), look))
                .child("sign in to see who you follow")
                .on_click(cx.listener(|app, _, window, cx| app.do_now(Command::SignIn, window, cx)))
        });
        let more = div()
            .id("more-channels")
            .flex()
            .items_center()
            .gap(px(6.0))
            .px(px(12.0))
            .py(px(6.0))
            .text_color(look.faint)
            .cursor_pointer()
            .hover(|more| more.text_color(look.text))
            .child(quiet_key(self.key_of(&Command::PickChannel), look))
            .child("another channel")
            .on_click(cx.listener(|app, _, window, cx| app.do_now(Command::PickChannel, window, cx)));
        div()
            .id("channels")
            .size_full()
            .overflow_y_scroll()
            .text_size(look.size)
            .line_height(px(18.0))
            .px(if look.radius > px(0.0) { px(8.0) } else { px(0.0) })
            .child(title("Open", Some(self.tabs.len())))
            .children(open)
            .child(more)
            .child(title("Live now", self.account.is_some().then_some(count)))
            .children(signs_in)
            .children(follows)
    }

    /// A channel with its face, its name, what it does and how many watch.
    fn channel_row(
        &self,
        channel: &SharedString,
        info: Option<&Info>,
        about: Option<SharedString>,
        index: Option<usize>,
        look: &Look,
        cx: &gpui::App,
    ) -> Stateful<Div> {
        let is_current = index == Some(self.current);
        let viewers = info.filter(|info| info.since.is_some()).map(|info| short(info.viewers));
        let what = about
            .or_else(|| info.map(|info| if info.since.is_some() { info.category.clone() } else { "offline".into() }));
        let number =
            index.map(|index| div().flex_none().text_color(look.faint).child((index + 1).to_string()).mr(px(5.0)));
        let title = name(channel.clone(), look).min_w_0().truncate();
        let title = if index.is_none() { title.font(look.font.clone()).text_color(look.dim) } else { title };
        let graph =
            index.map(|index| div().flex_none().w(px(46.0)).h(px(13.0)).child(self.tabs[index].graph(14, look.faint)));
        let first = div().flex().items_center().h(px(18.0)).children(number).child(title).child(div().flex_1()).child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(7.0))
                .pl(px(8.0))
                .children(index.map(|index| self.marks(index, look)).unwrap_or_default())
                .children(graph),
        );
        let second = div()
            .flex()
            .gap(px(8.0))
            .h(px(17.0))
            .text_size(small(look))
            .text_color(look.dim)
            .child(div().flex_1().min_w_0().truncate().children(what))
            .children(viewers.map(|viewers| div().flex_none().child(viewers)));
        let mut row = div()
            .id(SharedString::from(format!("channel {channel} {index:?}")))
            .relative()
            .flex()
            .items_center()
            .gap(px(10.0))
            .h(if look.has_faces_in_list { px(50.0) } else { px(40.0) })
            .px(px(12.0))
            .rounded(look.radius)
            .cursor_pointer()
            .hover(|row| row.bg(look.picked.opacity(0.6)))
            .children(look.has_faces_in_list.then(|| face(info, channel, px(30.0), look, cx)))
            .child(div().flex_1().min_w_0().child(first).child(second));
        if is_current && look.current_tab == CurrentTab::Underlined {
            row = row.child(div().absolute().left_0().top(px(8.0)).bottom(px(8.0)).w(px(2.0)).bg(look.current));
        } else if is_current {
            row = row.bg(look.picked);
        }
        row
    }

    /// The name of a channel over its picture.
    pub(super) fn label_over(&self, index: usize, role: Option<&'static str>, look: &Look) -> Div {
        let tab = &self.tabs[index];
        let graph = div().flex_none().w(px(46.0)).h(px(13.0)).child(tab.graph(24, look.over_dim));
        div()
            .absolute()
            .left_0()
            .bottom_0()
            .max_w_full()
            .flex()
            .items_center()
            .gap(px(9.0))
            .px(px(11.0))
            .py(px(4.0))
            .overflow_hidden()
            .bg(look.over)
            .text_color(look.over_text)
            .text_size(look.size)
            .line_height(look.line_height)
            .child(div().flex_none().text_color(look.over_dim).child((index + 1).to_string()))
            .child(name(tab.title(), look).min_w_0().truncate())
            .children(self.marks(index, look))
            .children(role.map(|role| div().flex_none().text_color(look.over_dim).child(role)))
            .child(graph)
    }

    /// Puts the watched picture into `area`, and over it what belongs there.
    pub(super) fn watched_picture(&self, area: Div, look: &Look, cx: &mut Context<Self>) -> Div {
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

    /// A picture that a click brings to the front.
    fn small_picture(&self, index: usize, look: &Look, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id(("picture", index))
            .relative()
            .overflow_hidden()
            .bg(black())
            .cursor_pointer()
            .child(screen(self.tabs[index].picture.clone()).size_full())
            .children(self.offline_note(index, look))
            .child(clickable(&self.areas.clickable, Target::Channel(index)))
            .on_click(cx.listener(move |app, _, window, cx| app.watch(index, window, cx)))
    }

    /// Says why a small picture is black.
    fn offline_note(&self, index: usize, look: &Look) -> Option<Div> {
        let is_offline = self.tabs[index].info.as_ref().is_some_and(|info| info.since.is_none());
        is_offline.then(|| {
            let note = div().absolute().inset_0().flex().items_center().justify_center();
            note.text_color(look.over_dim).text_size(small(look)).child("offline")
        })
    }

    pub(super) fn wall(&self, look: &Look, cx: &mut Context<Self>) -> Div {
        let watched = self.watched();
        let others: Vec<usize> = (0..self.tabs.len()).filter(|index| *index != watched).collect();
        let area = div().size_full();
        let large = |app: &Self, area: Div, cx: &mut Context<Self>| {
            let label = (!app.tabs.is_empty()).then(|| app.label_over(watched, Some("sound"), look));
            let controls = app.shows_controls().then(|| app.controls(false, look, cx));
            app.watched_picture(area.overflow_hidden().bg(black()), look, cx).children(label).children(controls)
        };
        if others.is_empty() {
            return large(self, area.relative(), cx);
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
        let cell = || div().absolute().p(px(1.0));
        let main = large(self, div().relative().size_full(), cx);
        let main = cell().left_0().top_0().w(large_size(columns)).h(large_size(rows)).child(main);
        let small = others.into_iter().enumerate().map(|(place, index)| {
            // First down the right side, then along the bottom from the left.
            let (column, row) = match place {
                _ if is_pair => (columns - 1, rows - 1),
                place if place < count => (count - 1, place),
                place => (place - count, count - 1),
            };
            let picture = self.small_picture(index, look, cx).size_full().child(self.label_over(index, None, look));
            let cell = cell().left(share(column, columns)).top(share(row, rows));
            cell.w(share(1, columns)).h(share(1, rows)).child(picture)
        });
        // As large as it fits, so that no cell has black edges.
        let grid = div().relative().w_full().max_h_full().aspect_ratio(ASPECT * columns as f32 / rows as f32);
        area.flex().items_center().justify_center().child(grid.child(main).children(small.collect::<Vec<_>>()))
    }

    /// The channels as moving pictures, with their names below. In a narrow pane they stand one below another.
    pub(super) fn stills(&self, width: f32, height: f32, look: &Look, cx: &mut Context<Self>) -> Div {
        let is_column = height > width;
        let count = self.tabs.len();
        let fitting = if is_column { count } else { ((width / STILL) as usize).clamp(1, count.max(1)) };
        let first = self.current.saturating_sub(fitting / 2).min(count - fitting.min(count));
        let mut area = div().size_full().flex().overflow_hidden().text_size(look.size);
        if is_column {
            area = area.flex_col();
        }
        for index in first..(first + fitting).min(count) {
            let is_current = index == self.current;
            let picture = self.small_picture(index, look, cx);
            let shade = div().absolute().inset_0().bg(black().opacity(0.25));
            if is_column {
                let picture = picture.w_full().aspect_ratio(ASPECT).child(self.label_over(index, None, look));
                area = area.child(picture);
                continue;
            }
            let picture = picture.w_full().aspect_ratio(ASPECT).children((!is_current).then_some(shade));
            let label = div()
                .flex()
                .items_center()
                .gap(px(7.0))
                .h(px(25.0))
                .px(px(8.0))
                .overflow_hidden()
                .child(div().flex_none().text_color(look.faint).child((index + 1).to_string()))
                .child(name(self.tabs[index].title(), look).min_w_0().truncate())
                .child(div().flex_1())
                .children(self.marks(index, look));
            let graph = div().h(px(16.0)).mx(px(8.0)).child(self.tabs[index].graph(48, look.faint));
            let mut one = div()
                .relative()
                .flex_none()
                .w(px(width / fitting.max(STILLS) as f32))
                .h_full()
                .text_color(look.dim)
                .child(picture)
                .child(label)
                .child(graph);
            if is_current {
                let line = div().absolute().left_0().right_0().top_0().h(px(3.0)).bg(look.current);
                one = one.bg(look.picked).text_color(look.text).child(line);
            }
            area = area.child(one);
        }
        area
    }

    /// The title of a stream. Its emoji are images.
    pub(super) fn stream_title(&self, title: &SharedString, cx: &gpui::App) -> Div {
        let look = cx.global::<Look>();
        let line = div().min_w_0().truncate();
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
        line.flex().items_center().children(pieces.collect::<Vec<AnyElement>>())
    }

    /// The title of what plays, and a few facts about it.
    pub(super) fn about(&self, tab: &Tab) -> (SharedString, Vec<SharedString>) {
        if let Some(replay) = &tab.replay {
            let mut facts = vec![replay.about.categories.join(", ").into()];
            facts.push(format!("recorded {}", replay.started).into());
            facts.extend(tab.screen.as_ref().and_then(|screen| screen.length()).map(duration));
            return (replay.about.title.clone(), facts);
        }
        let Some(info) = &tab.info else { return (SharedString::default(), Vec::new()) };
        let Some(since) = info.since else { return (SharedString::default(), vec!["offline".into()]) };
        let time = (chrono::Utc::now() - since).num_seconds() as f64;
        let facts = vec![
            info.category.clone(),
            format!("{} watching", short(info.viewers)).into(),
            format!("live for {}", duration(time)).into(),
        ];
        (info.title.clone(), facts.into_iter().filter(|fact| !fact.is_empty()).collect())
    }

    fn facts(facts: Vec<SharedString>) -> Div {
        let facts = facts.into_iter().map(|fact| div().flex_none().child(fact));
        div().flex().gap(px(18.0)).overflow_hidden().children(facts)
    }

    /// What is on in the watched channel, and in the second one.
    pub(super) fn captions(&self, look: &Look, cx: &gpui::App) -> Div {
        let second = self.tabs.iter().position(|tab| Some(&tab.name) == self.second.as_ref());
        let shown = self.tabs.get(self.watched()).map(|_| self.watched()).into_iter().chain(second);
        let captions = shown.map(|index| {
            let tab = &self.tabs[index];
            let (title, facts) = self.about(tab);
            let size = look.size * (21.0 / 13.0);
            let heading = div()
                .flex()
                .gap(px(8.0))
                .text_size(size)
                .line_height(size * 1.33)
                .child(div().flex_none().text_color(look.faint).child((index + 1).to_string()))
                .child(div().min_w_0().truncate().font(look.name_font.clone()).child(tab.title()));
            let title_size = look.size * (15.0 / 13.0);
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .px(px(16.0))
                .py(px(14.0))
                .child(heading)
                .child(self.stream_title(&title, cx).text_size(title_size).line_height(title_size * 1.4))
                .child(Self::facts(facts).text_color(look.dim))
        });
        div().size_full().flex().text_size(look.size).line_height(look.line_height).children(captions)
    }

    /// What is on, in a single line.
    pub(super) fn caption_line(&self, look: &Look, cx: &gpui::App) -> Div {
        let Some(tab) = self.tabs.get(self.watched()) else { return div() };
        let (title, facts) = self.about(tab);
        div()
            .size_full()
            .flex()
            .items_center()
            .gap(px(14.0))
            .px(px(12.0))
            .text_size(look.size)
            .line_height(look.size * 1.7)
            .child(
                div().flex_none().font(look.name_font.clone()).text_size(look.size * (16.0 / 13.0)).child(tab.title()),
            )
            .child(self.stream_title(&title, cx).flex_1())
            .child(Self::facts(facts).flex_none().text_color(look.dim))
    }

    /// The name of the channel in large letters, what is on, and the names of all channels.
    pub(super) fn names(&self, look: &Look, cx: &gpui::App) -> Div {
        let Some(tab) = self.tabs.get(self.current) else { return div() };
        let (title, facts) = self.about(tab);
        let all = self.tabs.iter().enumerate().map(|(index, tab)| {
            let is_current = index == self.current;
            let name = div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(5.0))
                .child((index + 1).to_string())
                .child(tab.title())
                .children(self.marks(index, look));
            if is_current { name.text_color(look.over_text).font_weight(FontWeight::BOLD) } else { name }
        });
        let big = look.size * (44.0 / 13.0);
        let title_size = look.size * (17.0 / 13.0);
        let heading = div()
            .flex()
            .gap(px(14.0))
            .text_size(big)
            .line_height(big * 1.1)
            .child(div().text_color(look.over_dim).child((self.current + 1).to_string()))
            .child(div().min_w_0().truncate().font(look.name_font.clone()).child(tab.title()));
        div()
            .max_w(relative(0.62))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .px(px(26.0))
            .pt(px(18.0))
            .pb(px(20.0))
            .bg(look.over)
            .text_color(look.over_text)
            .text_size(look.size)
            .line_height(look.line_height)
            .child(heading)
            .child(self.stream_title(&title, cx).text_size(title_size).line_height(title_size * 1.35))
            .child(Self::facts(facts).text_color(look.over_dim))
            .child(div().flex().flex_wrap().gap_x(px(24.0)).text_color(look.over_dim).children(all))
    }

    /// The channels that mentioned the viewer, for a layout without tabs.
    pub(super) fn nudge(&self, look: &Look) -> Option<Div> {
        let named: Vec<_> = (0..self.tabs.len())
            .filter(|index| self.tabs[*index].mentions > 0)
            .flat_map(|index| {
                let number = div().text_color(look.over_dim).child((index + 1).to_string());
                [number, name(self.tabs[index].title(), look)].into_iter().chain(self.marks(index, look))
            })
            .collect();
        (!named.is_empty()).then(|| {
            div()
                .absolute()
                .left_0()
                .top_0()
                .flex()
                .items_center()
                .gap(px(9.0))
                .px(px(12.0))
                .py(px(5.0))
                .bg(look.over)
                .text_color(look.over_text)
                .text_size(look.size)
                .children(named)
        })
    }

    /// Closes the channel at `index`.
    fn close_at(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.watch(index, window, cx);
        self.do_now(Command::CloseChannel, window, cx);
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
