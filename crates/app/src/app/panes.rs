//! Puts the panes of a layout on screen, and everything that opens over them.

use gpui::{
    AnyElement, Bounds, Context, Div, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, Render,
    StatefulInteractiveElement, Styled, Window, black, bounds, canvas, div, point, px, size,
};
use gpui_component::input::Input;

use super::elements::{field, raised, tip, tips};
use super::{App, Mode, Page};
use crate::keys::Command;
use crate::layout::arrangement::{ASPECT, Placed, arrange};
use crate::layout::{Chatters, Edges, Length, Pane, Place};
use crate::look::Look;
use crate::picture::Picture;
use crate::settings::{CHAT_SIDE, CHAT_WIDTH, STATUS_LINE};

/// The width below which a page covers a picture that has no panes beside it.
const NARROW: f32 = 800.0;

/// The width of a chat that lies over the picture.
const CHAT_OVER: f32 = 380.0;

/// The share of the width that a second picture takes in the corner of the first one, and the chat above it.
const CORNER: f32 = 0.26;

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

/// The largest area with the shape of a stream in the middle of this one.
fn fitted(area: Bounds<f32>) -> Bounds<f32> {
    let width = area.size.width.min(area.size.height * ASPECT);
    let height = width / ASPECT;
    let left = area.origin.x + (area.size.width - width) / 2.0;
    let top = area.origin.y + (area.size.height - height) / 2.0;
    bounds(point(left, top), size(width, height))
}

/// Whether these panes, or some inside them, are what `is_wanted` looks for.
fn have(places: &[Place], is_wanted: impl Fn(&Pane) -> bool) -> bool {
    places.iter().any(|place| place.contains(&is_wanted))
}

impl App {
    /// Whether the layout shows one chat for all channels.
    pub(super) fn shares_chat(&self) -> bool {
        have(self.layout().panes(self.is_tall(), self.second.is_some()), |pane| *pane == Pane::Chat(Chatters::All))
    }

    /// Whether a page stands where the picture was.
    pub(super) fn shows_page(&self) -> bool {
        matches!(self.page, Some(Page::Options(_) | Page::Recordings(_)))
    }

    /// The panes that show now.
    pub(super) fn places(&self, look: &Look) -> Vec<Place> {
        let layout = self.layout().panes(self.is_tall(), self.second.is_some());
        layout.iter().filter_map(|place| self.shown(place, look)).collect()
    }

    /// Whether panes show that a layout has only for a moment.
    fn is_busy(&self) -> bool {
        self.brief_until.is_some() || self.mode == Mode::Picking
    }

    fn shows_status(&self, is_brief: bool) -> bool {
        let has_news = self.is_busy()
            || self.mode != Mode::Normal
            || self.shows_page()
            || !self.typed.is_empty()
            || self.note.is_some()
            || self.trouble.is_some()
            || !self.setup.mistakes.is_empty();
        match &*self.setup.settings.text(&STATUS_LINE) {
            // What is typed there has to show.
            "never" => matches!(self.mode, Mode::Searching | Mode::Commanding),
            "always" => true,
            "on a key press" => has_news,
            _ => has_news || !is_brief,
        }
    }

    /// The place as it is now, with what is inside it. Nothing if it does not show.
    fn shown(&self, place: &Place, look: &Look) -> Option<Place> {
        let shows_page = self.shows_page();
        let shows = match &place.pane {
            Pane::Status => self.shows_status(place.is_brief),
            Pane::Channels => self.shows_list,
            Pane::Chat(_) | Pane::Mentions => self.shows_chat,
            Pane::Second => self.second.is_some() && !shows_page,
            Pane::Caption { is_line: true } => self.shows_chat,
            Pane::Caption { .. } => !shows_page,
            Pane::Names => self.is_busy() && !shows_page,
            _ => true,
        };
        if !shows {
            return None;
        }
        let inside = |inner: &[Place]| inner.iter().filter_map(|place| self.shown(place, look)).collect::<Vec<_>>();
        let pane = match &place.pane {
            Pane::Row(inner) => Pane::Row(self.on_chosen_side(inside(inner))),
            Pane::Column(inner) => Pane::Column(self.with_timeline(inside(inner))),
            Pane::Layers(inner) => Pane::Layers(self.over_each_other(inside(inner), look)),
            Pane::Picture | Pane::Wall if shows_page => Pane::Page,
            // Without chat, the names of the channels are enough.
            Pane::Stills if !self.shows_chat => Pane::Tabs,
            pane => pane.clone(),
        };
        if matches!(&pane, Pane::Row(inner) | Pane::Column(inner) | Pane::Layers(inner) if inner.is_empty()) {
            return None;
        }
        let height = place.height.filter(|_| pane != Pane::Page);
        let chosen = self.setup.settings.chosen_amount(&CHAT_WIDTH).map(Length::Pixels);
        let is_chat = matches!(pane, Pane::Chat(_)) && place.width.is_some();
        let width = place.width.map(|width| chosen.filter(|_| is_chat).unwrap_or(width));
        Some(Place { pane, width, height, ..place.clone() })
    }

    /// Puts chat on the side that the viewer chose, if they did.
    fn on_chosen_side(&self, mut row: Vec<Place>) -> Vec<Place> {
        let has_chat = |place: &Place| place.contains(&|pane| matches!(pane, Pane::Chat(_)));
        match &*self.setup.settings.text(&CHAT_SIDE) {
            "left" => row.sort_by_key(|place| !has_chat(place)),
            "right" => row.sort_by_key(has_chat),
            _ => {}
        }
        row
    }

    /// Puts the timeline between the picture and what is on. Elsewhere it lies over the picture.
    fn with_timeline(&self, mut column: Vec<Place>) -> Vec<Place> {
        let has_picture = column.first().is_some_and(|place| place.pane == Pane::Picture);
        let has_caption = have(&column, |pane| *pane == Pane::Caption { is_line: false });
        if self.is_away() && self.shows_chat && has_picture && has_caption {
            column.insert(1, Place::of(Pane::Timeline));
        }
        column
    }

    /// Arranges what lies over a picture.
    fn over_each_other(&self, mut layers: Vec<Place>, look: &Look) -> Vec<Place> {
        let status = f32::from(look.status_height);
        let (window, zero) = (f32::from(self.size.width), Some(Length::Pixels(0.0)));
        if self.is_fullscreen && !self.shows_page() {
            self.change_switcher(&mut layers);
        }
        for place in &mut layers {
            match place.pane {
                Pane::Names | Pane::Stills | Pane::Channels => {
                    place.edges.bottom = Some(Length::Pixels(status));
                }
                Pane::Chat(_) if self.second.is_some() && place.width.is_some() => {
                    place.width = Some(Length::Share(CORNER));
                }
                _ => {}
            }
        }
        if let Some(first) = layers.first_mut().filter(|place| place.pane == Pane::Page) {
            first.pane = Pane::Picture;
            let mut page = Place::of(Pane::Page);
            page.edges = if window < NARROW {
                Edges { left: zero, right: zero, top: zero, bottom: Some(Length::Pixels(status)) }
            } else {
                let height = f32::from(self.size.height);
                let edge = |share: f32| Some(Length::Share(share));
                let bottom = Some(Length::Pixels(height * 0.04 + status));
                page.width = Some(Length::Pixels((window * 0.94 - CHAT_OVER).min(1320.0)));
                Edges { left: edge(0.02), right: None, top: edge(0.04), bottom }
            };
            layers.push(page);
        }
        layers
    }

    /// Shows in fullscreen what the layout has to change channels with, in place of the names.
    fn change_switcher(&self, layers: &mut [Place]) {
        let Some(names) = layers.iter_mut().find(|place| place.pane == Pane::Names) else { return };
        let usual = self.windowed_layout().panes(self.is_tall(), false);
        let zero = Some(Length::Pixels(0.0));
        let (pane, edges) = if have(usual, |pane| *pane == Pane::Channels) {
            (Pane::Channels, Edges { left: zero, top: zero, ..Edges::default() })
        } else if have(usual, |pane| *pane == Pane::Stills) {
            (Pane::Stills, Edges { left: zero, right: zero, ..Edges::default() })
        } else if have(usual, |pane| *pane == Pane::Tabs) {
            (Pane::Tabs, Edges { left: zero, right: zero, top: zero, bottom: None })
        } else {
            return;
        };
        (names.pane, names.edges) = (pane, edges);
    }

    fn pane(&self, placed: &Placed, has_timeline: bool, look: &Look, cx: &mut Context<Self>) -> AnyElement {
        let mut room = placed.area;
        let is_moved = placed.is_over && matches!(placed.place.pane, Pane::Chat(_));
        if let Some(chosen) = self.floating.chat.filter(|_| is_moved) {
            let (width, height) = (f32::from(self.size.width), f32::from(self.size.height));
            let origin = point(chosen.origin.x * width, chosen.origin.y * height);
            room = bounds(origin, size(chosen.size.width * width, chosen.size.height * height));
        }
        let size = room.size;
        let place = |room: Bounds<f32>| {
            let area = div().absolute().left(px(room.origin.x)).top(px(room.origin.y));
            area.w(px(room.size.width)).h(px(room.size.height)).overflow_hidden()
        };
        let area = place(room);
        let is_over = placed.is_over;
        match &placed.place.pane {
            Pane::Row(_) | Pane::Column(_) | Pane::Layers(_) => area.into_any_element(),
            Pane::Tabs => {
                let tabs = area.occlude().bg(look.bar).border_b_1().border_color(look.line);
                tabs.child(self.tabs(size.width, look, cx)).into_any_element()
            }
            Pane::Channels => {
                let list = area.occlude().bg(look.panel).border_r_1().border_color(look.line);
                list.child(self.channels(look, cx)).into_any_element()
            }
            Pane::Stills => {
                area.occlude().bg(look.panel).child(self.stills(size.width, size.height, look, cx)).into_any_element()
            }
            Pane::Picture => {
                let picture = self.watched_picture(place(fitted(room)).bg(black()), look, cx);
                let nudge = self.nudge(look).filter(|_| !self.is_busy() && !self.shows_stats && !self.shows_switcher());
                let timeline =
                    (self.is_away() && !has_timeline && !self.shows_controls()).then(|| self.timeline_over(look, cx));
                let picture = picture.children(self.pinned_label(look)).children(nudge).children(timeline);
                let controls = self.shows_controls().then(|| self.controls(has_timeline, look, cx));
                div().child(picture.children(controls)).into_any_element()
            }
            Pane::Wall => area.child(self.wall(look, cx)).into_any_element(),
            Pane::Second => self.second_pane(place(room), look, cx).into_any_element(),
            Pane::Caption { is_line: true } => {
                area.bg(look.panel).child(self.caption_line(look, cx)).into_any_element()
            }
            Pane::Caption { .. } => area.child(self.captions(look, cx)).into_any_element(),
            Pane::Timeline => area.bg(look.panel).child(self.timeline(look, false, cx)).into_any_element(),
            Pane::Page => {
                let page = area.occlude().bg(look.panel);
                let page = if is_over { page.border_1().border_color(look.edge) } else { page };
                page.children(self.page_instead(size.width - if is_over { 2.0 } else { 0.0 }, look, cx))
                    .into_any_element()
            }
            Pane::Names => {
                area.flex().flex_col().justify_end().items_start().child(self.names(look, cx)).into_any_element()
            }
            Pane::Chat(chatters) => self.chat(area, *chatters, is_over, look, cx).into_any_element(),
            Pane::Mentions => self.mentions_pane(area, look, cx).into_any_element(),
            Pane::Status => self.status(area, size.width, look, cx).into_any_element(),
        }
    }

    /// Whether the layout itself says which channels are open.
    fn shows_switcher(&self) -> bool {
        let panes = self.layout().panes(self.is_tall(), self.second.is_some());
        have(panes, |pane| matches!(pane, Pane::Tabs | Pane::Channels | Pane::Stills | Pane::Wall))
    }

    /// The page that stands where the picture was.
    fn page_instead(&self, width: f32, look: &Look, cx: &mut Context<Self>) -> Option<AnyElement> {
        match &self.page {
            Some(Page::Options(options)) => Some(self.options(options, width, look, cx).into_any_element()),
            Some(Page::Recordings(page)) => Some(self.library_page(page, width, look, cx).into_any_element()),
            _ => None,
        }
    }

    /// The line in which something is typed.
    pub(super) fn text(&self) -> Div {
        div().flex_1().min_w_0().child(Input::new(self.input()).appearance(false).p_0())
    }

    /// The keys for a command, or its name if it has none.
    pub(super) fn key_of(&self, command: &Command) -> String {
        self.setup.keys.key_for(command).unwrap_or_else(|| format!(":{}", command.name()))
    }

    /// What lies over everything.
    fn boxes(&self, look: &Look, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut boxes = Vec::new();
        match &self.page {
            Some(Page::Help) => boxes.push(self.help(look, cx).into_any_element()),
            Some(Page::Card(card)) => boxes.push(self.card(card, look, cx).into_any_element()),
            Some(Page::SignIn(state)) => boxes.push(self.sign_in_box(state, look, cx).into_any_element()),
            Some(Page::Mentions) if !self.shows_chat => boxes.push(self.mentions_box(look, cx).into_any_element()),
            _ => {}
        }
        match self.mode {
            Mode::Picking if !self.tabs.is_empty() => boxes.push(self.picker(look, cx).into_any_element()),
            Mode::Commanding => boxes.push(self.command_list(look, cx).into_any_element()),
            Mode::Asking if !self.asks_in_place() => boxes.push(self.question(look).into_any_element()),
            _ => {}
        }
        boxes.extend(self.key_menu(look).map(IntoElement::into_any_element));
        boxes
    }

    /// A question that no page has a place for.
    fn question(&self, look: &Look) -> Div {
        let footer =
            tips([tip("Enter", "take it", look), tip("Escape", "leave", look)].map(Div::into_any_element), look);
        let question = raised(look).w(px(560.0)).child(field(look).m(px(16.0)).child(self.text())).child(footer);
        div().absolute().inset_0().pt(px(160.0)).flex().justify_center().items_start().child(question)
    }

    /// The messages that mention the viewer, where no chat shows.
    fn mentions_box(&self, look: &Look, cx: &mut Context<Self>) -> Div {
        let pane = self.mentions_pane(div().size_full().relative(), look, cx);
        let mentions = raised(look).w(px(620.0)).h(px(560.0)).overflow_hidden().child(pane);
        div().absolute().inset_0().flex().items_center().justify_center().child(mentions)
    }
}

impl Render for App {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.collect_pictures();
        self.areas.clickable.borrow_mut().clear();
        let look = cx.global::<Look>().clone();
        let frame = div()
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(Self::press_early))
            .on_key_down(cx.listener(Self::press))
            .on_mouse_move(cx.listener(Self::move_mouse))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::release_mouse))
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(look.void)
            .font(look.font.clone())
            .text_size(look.size)
            .line_height(look.line_height)
            .text_color(look.text);
        if self.tabs.is_empty() && !self.shows_page() {
            let first = self.first_page(&look, cx);
            return frame.child(first).children(self.boxes(&look, cx)).children(self.labels(&look));
        }
        let places = self.places(&look);
        let window_size = size(f32::from(self.size.width), f32::from(self.size.height));
        let mut placed = arrange(&places, window_size, &look.measures());
        // The line at the bottom stays readable under everything that lies over a picture.
        placed.sort_by_key(|placed| placed.is_over);
        let has_timeline = have(&places, |pane| *pane == Pane::Timeline);
        let is_bare = placed.iter().any(|placed| placed.is_over);
        let panes: Vec<_> = placed.iter().map(|placed| self.pane(placed, has_timeline, &look, cx)).collect();
        let labels = self.labels(&look);
        let frame = if is_bare { frame.bg(black()) } else { frame };
        frame.children(panes).children(self.boxes(&look, cx)).children(labels)
    }
}

/// A part that does something when it is clicked.
pub(super) fn button(id: &'static str, part: Div, does: Command, cx: &mut Context<App>) -> gpui::Stateful<Div> {
    part.id(id)
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |app, _, window, cx| app.do_now(does.clone(), window, cx)))
}
