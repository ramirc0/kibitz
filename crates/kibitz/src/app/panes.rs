//! Puts the panes of a layout on screen, and everything that opens over them.

use gpui::{
    AnyElement, Bounds, Context, Div, ElementId, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, Pixels, Render, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, black, bounds,
    canvas, div, point, px, relative, size,
};

use super::elements::{field, heading, over_window, raised, tip, tips, typed_text, watch_mouse};
use super::labels::{Target, clickable};
use super::player::CONTROLS_HEIGHT;
use super::{App, ChatPane, Mode, Page};
use crate::hint;
use crate::icons::{Icon, icon};
use crate::keys::Command;
use crate::layout::arrangement::{Placed, arrange, fitted, is_main, make_room_for_controls};
use crate::layout::{Chatters, Edges, Length, Pane, Place, Shape};
use crate::picture::Picture;
use crate::settings::{CHAT_SIDE, CHAT_WIDTH, LIST_WIDTH, STATUS_LINE};
use crate::theme::Theme;

/// The height of the bar above a page.
const PAGE_BAR: f32 = 46.0;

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

/// Whether these panes, or some inside them, are what `is_wanted` looks for.
pub(super) fn have(places: &[Place], is_wanted: impl Fn(&Pane) -> bool) -> bool {
    places.iter().any(|place| place.contains(&is_wanted))
}

/// The width of a window from which the list of channels has names.
const LIST: f32 = 800.0;

/// The width of that list with faces only.
const FACES: f32 = 52.0;

/// Gives the keys to a chat once the viewer clicks on it, and before the click does anything else.
fn taking_keys(area: Div, pane: ChatPane, cx: &mut Context<App>) -> Div {
    area.capture_any_mouse_down(cx.listener(move |app, _, _, cx| {
        app.focused = pane;
        cx.notify();
    }))
}

impl App {
    /// Whether the layout shows one chat for all channels.
    pub(super) fn shares_chat(&self) -> bool {
        have(self.layout().panes(self.shape(), self.second.is_some()), |pane| *pane == Pane::Chat(Chatters::All))
    }

    /// Whether a page has the window to itself.
    pub(super) fn shows_page(&self) -> bool {
        matches!(self.page, Some(Page::Options(_) | Page::Recordings(_)))
    }

    /// The panes that show now.
    pub(super) fn places(&self, theme: &Theme) -> Vec<Place> {
        if self.shows_page() {
            let status = self.shows_status(false).then(|| Place::of(Pane::Status));
            return [Place::of(Pane::Page)].into_iter().chain(status).collect();
        }
        let layout = self.layout().panes(self.shape(), self.second.is_some());
        layout.iter().filter_map(|place| self.shown(place, theme)).collect()
    }

    /// Where each pane goes, and how far the controls are above the lower side of the picture.
    fn arranged<'a>(&self, places: &'a [Place], theme: &Theme) -> (Vec<Placed<'a>>, f32) {
        let window_size = size(f32::from(self.size.width), f32::from(self.size.height));
        let mut measures = theme.measures();
        if self.collapses_list(theme) {
            measures.channels = theme.scaled(FACES).into();
        } else if let Some(chosen) = self.setup.settings.chosen_amount(&LIST_WIDTH) {
            measures.channels = chosen;
        }
        let mut placed = arrange(places, window_size, &measures);
        // The line at the bottom stays readable under everything that lies over a picture.
        placed.sort_by_key(|placed| placed.is_over);
        if let Some(chosen) = self.floating.chat {
            let status = placed.iter().find(|placed| placed.place.pane == Pane::Status);
            let lowest = status.map_or(window_size.height, |status| status.area.top());
            for chat in placed.iter_mut().filter(|placed| placed.is_over && matches!(placed.place.pane, Pane::Chat(_)))
            {
                let origin = point(chosen.origin.x * window_size.width, chosen.origin.y * window_size.height);
                let height = (chosen.size.height * window_size.height).min(lowest - origin.y).max(0.0);
                chat.area = bounds(origin, size(chosen.size.width * window_size.width, height));
            }
        }
        let controls_above = match self.shows_controls() {
            true => make_room_for_controls(&mut placed, theme.scaled(CONTROLS_HEIGHT).into()),
            false => 0.0,
        };
        (placed, controls_above)
    }

    /// Whether the window is too narrow for the names in the list of channels.
    pub(super) fn collapses_list(&self, theme: &Theme) -> bool {
        self.size.width < theme.scaled(LIST)
    }

    /// Whether the viewer has just done something, or picks a channel.
    pub(super) fn is_busy(&self) -> bool {
        self.brief_until.is_some() || self.mode == Mode::Picking
    }

    fn shows_status(&self, is_brief: bool) -> bool {
        let has_news = self.shows_page()
            || !self.typed.is_empty()
            || self.note.is_some()
            || self.trouble.is_some()
            || !self.setup.mistakes.is_empty();
        match &*self.setup.settings.text(&STATUS_LINE) {
            // What is typed there has to show.
            "never" => self.mode == Mode::Searching,
            "always" => true,
            "on key press" => has_news || self.is_busy() || self.mode != Mode::Normal,
            // Every other mode has a line of its own, which this one could cover.
            _ => has_news || !is_brief || self.mode == Mode::Searching,
        }
    }

    /// The place as it is now, with what is inside it. Nothing if it does not show.
    fn shown(&self, place: &Place, theme: &Theme) -> Option<Place> {
        let shows = match &place.pane {
            Pane::Status => self.shows_status(place.is_brief),
            Pane::Channels => self.shows_list,
            Pane::Chat(_) | Pane::Mentions => self.shows_chat,
            Pane::Second => self.second.is_some(),
            Pane::Caption { is_line: true } => self.shows_chat,
            Pane::Names => self.names_until.is_some() || self.mode == Mode::Picking,
            _ => true,
        };
        if !shows {
            return None;
        }
        let inside = |inner: &[Place]| inner.iter().filter_map(|place| self.shown(place, theme)).collect::<Vec<_>>();
        let pane = match &place.pane {
            Pane::Row(inner) => Pane::Row(self.on_chosen_side(self.as_wide_as_chosen(inside(inner)))),
            Pane::Column(inner) => Pane::Column(inside(inner)),
            Pane::Layers(inner) => Pane::Layers(self.over_each_other(inside(inner), theme)),
            // Without chat, the names of the channels are enough.
            Pane::Stills if !self.shows_chat => Pane::Tabs,
            pane => pane.clone(),
        };
        if matches!(&pane, Pane::Row(inner) | Pane::Column(inner) | Pane::Layers(inner) if inner.is_empty()) {
            return None;
        }
        let chosen = self.setup.settings.chosen_amount(&CHAT_WIDTH).map(Length::Pixels);
        let is_chat = matches!(pane, Pane::Chat(_)) && place.width.is_some();
        let width = place.width.map(|width| chosen.filter(|_| is_chat).unwrap_or(width));
        Some(Place { pane, width, ..place.clone() })
    }

    /// Gives a chat beside the picture the width that the viewer chose, if they did.
    fn as_wide_as_chosen(&self, mut row: Vec<Place>) -> Vec<Place> {
        if let Some(chosen) = self.setup.settings.chosen_amount(&CHAT_WIDTH)
            && row.iter().any(is_main)
        {
            for chat in row.iter_mut().filter(|place| matches!(place.pane, Pane::Chat(_))) {
                chat.width = Some(Length::Pixels(chosen));
            }
        }
        row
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

    /// Arranges what lies over a picture.
    fn over_each_other(&self, mut layers: Vec<Place>, theme: &Theme) -> Vec<Place> {
        let status = f32::from(theme.status_height);
        if self.is_fullscreen {
            self.change_switcher(&mut layers);
        }
        // Chat takes most of a small window, so the names would lie over it.
        if self.shape() == Shape::Small && have(&layers, |pane| matches!(pane, Pane::Chat(_))) {
            layers.retain(|place| place.pane != Pane::Names);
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
        layers
    }

    /// Shows in fullscreen what the layout has to change channels with, in place of the names.
    fn change_switcher(&self, layers: &mut [Place]) {
        let Some(names) = layers.iter_mut().find(|place| place.pane == Pane::Names) else { return };
        let usual = self.windowed_layout().panes(self.shape(), false);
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

    /// What the app says over the pane of the picture.
    fn cards(&self, placed: &Placed, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let height = placed.area.size.height;
        // A wall has this card over its large picture.
        let ended = (placed.place.pane == Pane::Picture).then(|| self.ended_card(height, theme, cx)).flatten();
        place(placed.area).child(self.reports(height, theme)).children(ended).children(self.corner(height, theme, cx))
    }

    fn pane(&self, placed: &Placed, controls_above: f32, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let room = placed.area;
        let size = room.size;
        let area = place(room);
        let is_over = placed.is_over;
        match &placed.place.pane {
            Pane::Row(_) | Pane::Column(_) | Pane::Layers(_) => area.into_any_element(),
            Pane::Tabs => {
                let tabs = area.occlude().bg(theme.bar).border_b_1().border_color(theme.line);
                tabs.child(self.tabs(theme, cx)).into_any_element()
            }
            Pane::Channels => {
                let list = area.occlude().bg(theme.panel).border_r_1().border_color(theme.line);
                let list = match self.collapses_list(theme) {
                    true => list.child(self.channel_faces(theme, cx)),
                    false => list.child(self.channels(theme, cx)),
                };
                list.into_any_element()
            }
            Pane::Stills => {
                area.occlude().bg(theme.panel).child(self.stills(size.width, size.height, theme, cx)).into_any_element()
            }
            Pane::Picture => {
                let picture = self.watched_picture(place(fitted(room)).bg(black()), theme, cx);
                let controls = self.shows_controls().then(|| self.controls(theme, cx).bottom(px(controls_above)));
                picture.children(self.pinned_label(theme)).children(controls).into_any_element()
            }
            Pane::Wall => area.child(self.wall(size, theme, cx)).into_any_element(),
            Pane::Second => self.second_pane(place(room), theme, cx).into_any_element(),
            Pane::Caption { is_line: true } => {
                area.bg(theme.panel).child(self.caption_line(theme, cx)).into_any_element()
            }
            Pane::Caption { .. } => area.child(self.captions(size, theme, cx)).into_any_element(),
            Pane::Page => area.occlude().bg(theme.panel).children(self.page(size.width, theme, cx)).into_any_element(),
            Pane::Names => {
                area.flex().flex_col().justify_end().items_start().child(self.names(theme, cx)).into_any_element()
            }
            Pane::Chat(chatters) => {
                let pane = if *chatters == Chatters::Last { ChatPane::Last } else { ChatPane::Current };
                self.chat(taking_keys(area, pane, cx), *chatters, is_over, theme, cx).into_any_element()
            }
            Pane::Mentions => {
                self.mentions_pane(taking_keys(area, ChatPane::Mentions, cx), theme, cx).into_any_element()
            }
            Pane::Status => self.status(area, size.width, theme, cx).into_any_element(),
        }
    }

    /// Whether the layout itself says which channels are open.
    pub(super) fn shows_switcher(&self) -> bool {
        let panes = self.layout().panes(self.shape(), self.second.is_some());
        have(panes, |pane| matches!(pane, Pane::Tabs | Pane::Channels | Pane::Stills | Pane::Wall))
    }

    /// Closes a page or box.
    pub(super) fn close_page_button(theme: &Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("close-page")
            .flex_none()
            .p(theme.scaled(6.0))
            .rounded(theme.radius)
            .text_color(theme.dim)
            .cursor_pointer()
            .hover(|close| close.bg(theme.picked).text_color(theme.text))
            .child(icon(Icon::Close, theme.scaled(18.0)))
            .tooltip(hint::with_key("Close".into(), "Escape".to_owned()))
            .on_click(cx.listener(|app, _, _, cx| app.close_page(cx)))
    }

    /// The page that has the window to itself, below a bar with its name.
    fn page(&self, width: f32, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let (sign, title, body) = match &self.page {
            Some(Page::Options(options)) => (Icon::Settings, "Settings", self.options(options, width, theme, cx)),
            Some(Page::Recordings(page)) => (Icon::Recordings, "Recordings", self.library_page(page, width, theme, cx)),
            _ => return None,
        };
        let close = Self::close_page_button(theme, cx);
        let bar = div()
            .flex_none()
            .h(theme.scaled(PAGE_BAR))
            .pl(theme.scaled(18.0))
            .pr(theme.scaled(12.0))
            .flex()
            .items_center()
            .gap(theme.scaled(10.0))
            .bg(theme.bar)
            .border_b_1()
            .border_color(theme.line)
            .child(icon(sign, theme.scaled(18.0)))
            .child(heading(title, 16.0, theme))
            .child(div().flex_1())
            .child(close);
        let page = div().size_full().flex().flex_col().child(bar);
        Some(page.child(div().flex_1().min_h_0().child(body)))
    }

    /// The line in which something is typed.
    pub(super) fn text(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        self.left_by_a_click(typed_text(self.input(), theme.size, theme.line_height), cx)
    }

    /// Lets a click beside `field` leave the line for text in it.
    pub(super) fn left_by_a_click(&self, field: Div, cx: &mut Context<Self>) -> Div {
        field.on_mouse_down_out(cx.listener(|app, event: &MouseDownEvent, window, cx| {
            let is_on_list = !app.completions(cx).is_empty() && app.areas.completions.get().contains(&event.position);
            if app.mode != Mode::Normal && !is_on_list {
                app.leave_text(window, cx);
            }
        }))
    }

    /// A part that does something when it is clicked, or when its label is typed.
    pub(super) fn button(
        &self,
        id: impl Into<ElementId>,
        part: Div,
        does: Command,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let named = does.clone();
        part.relative()
            .child(clickable(&self.areas.clickable, Target::Command(does.clone())))
            .id(id)
            .debug_selector(move || named.name())
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |app, _, window, cx| app.do_now(does.clone(), window, cx)))
    }

    /// An icon that does something when it is clicked. What that is shows when the mouse rests on it.
    pub(super) fn icon_button(
        &self,
        sign: Icon,
        size: Pixels,
        does: Command,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let part = div().flex().flex_none().items_center().justify_center().rounded(theme.radius);
        let part = part.child(icon(sign, size));
        let hint = hint::with_key(does.does(), self.key_of(&does));
        self.button(SharedString::from(does.name()), part, does, cx).tooltip(hint)
    }

    /// The keys for a command, or its name if it has none.
    pub(super) fn key_of(&self, command: &Command) -> String {
        self.setup.keys.key_for(command).unwrap_or_else(|| format!(":{}", command.name()))
    }

    /// What lies over everything.
    fn boxes(&self, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut boxes = Vec::new();
        match &self.page {
            Some(Page::Help) => boxes.push(self.help(theme, cx).into_any_element()),
            Some(Page::Card(card)) => boxes.push(self.card(card, theme, cx).into_any_element()),
            Some(Page::SignIn(state)) => boxes.push(self.sign_in_box(state, theme, cx).into_any_element()),
            Some(Page::Mentions) if !self.shows_chat => boxes.push(self.mentions_box(theme, cx).into_any_element()),
            _ => {}
        }
        match self.mode {
            Mode::Picking if !self.tabs.is_empty() => boxes.push(self.picker(theme, cx).into_any_element()),
            Mode::Commanding => boxes.push(self.command_box(theme, cx).into_any_element()),
            Mode::Asking if !self.asks_in_place() => boxes.push(self.question(theme, cx).into_any_element()),
            _ => {}
        }
        boxes.extend(self.key_menu(theme).map(IntoElement::into_any_element));
        boxes
    }

    /// A question that no page has a place for.
    fn question(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let footer =
            tips([tip("Enter", "OK", theme), tip("Escape", "Cancel", theme)].map(Div::into_any_element), theme);
        let question = raised(theme)
            .w(theme.scaled(560.0))
            .max_w(relative(0.94))
            .child(field(theme).m(theme.scaled(16.0)).child(self.text(theme, cx)))
            .child(footer);
        over_window()
            .pt(theme.scaled(160.0).min(self.size.height * 0.2))
            .flex()
            .justify_center()
            .items_start()
            .child(question)
    }

    /// The messages that mention the viewer, where no chat shows.
    fn mentions_box(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let pane = self.mentions_pane(div().size_full().relative(), theme, cx);
        let mentions = raised(theme).w(theme.scaled(620.0)).max_w(relative(0.94));
        let mentions = mentions.h(theme.scaled(560.0)).max_h(relative(0.94)).overflow_hidden().child(pane);
        let mentions = mentions.on_mouse_down_out(cx.listener(|app, _, _, cx| app.close_page(cx)));
        over_window().flex().items_center().justify_center().child(mentions)
    }
}

impl Render for App {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.collect_pictures();
        self.areas.clickable.borrow_mut().clear();
        self.areas.chats.borrow_mut().clear();
        let theme = cx.global::<Theme>().clone();
        let frame = div()
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(Self::press_early))
            .capture_action(cx.listener(Self::paste_into_line))
            .on_key_down(cx.listener(Self::press))
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(theme.void)
            .font(theme.font.clone())
            .text_size(theme.size)
            .line_height(theme.line_height)
            .text_color(theme.text);
        let frame = frame.child(watch_mouse(cx.listener(Self::move_mouse), cx.listener(Self::release_mouse)));
        if self.tabs.is_empty() && !self.shows_page() {
            let first = self.first_page(&theme, cx);
            let has_news = self.note.is_some() || !self.setup.mistakes.is_empty();
            let news = has_news.then(|| {
                let area = div().absolute().left_0().bottom_0().w_full().h(theme.status_height);
                self.status(area, self.size.width.into(), &theme, cx)
            });
            return frame
                .child(first)
                .children(news)
                .children(self.boxes(&theme, cx))
                .children(self.labels(&theme, cx));
        }
        let places = self.places(&theme);
        let (placed, controls_above) = self.arranged(&places, &theme);
        let is_bare = placed.iter().any(|placed| placed.is_over);
        let mut panes: Vec<_> = placed.iter().map(|placed| self.pane(placed, controls_above, &theme, cx)).collect();
        if let Some(picture) = placed.iter().find(|placed| matches!(placed.place.pane, Pane::Picture | Pane::Wall)) {
            // Above the chat, and below what comes and goes.
            let is_below = |placed: &Placed| {
                !placed.is_over || matches!(placed.place.pane, Pane::Second | Pane::Chat(_) | Pane::Mentions)
            };
            let above = placed.iter().take_while(|placed| is_below(placed)).count();
            panes.insert(above, self.cards(picture, &theme, cx).into_any_element());
        }
        let beside = placed.iter().filter(|placed| placed.is_beside);
        let edges: Vec<_> = beside.filter_map(|placed| self.edge(placed, &theme, cx)).collect();
        let labels = self.labels(&theme, cx);
        let frame = if is_bare { frame.bg(black()) } else { frame };
        frame.children(panes).children(edges).children(self.boxes(&theme, cx)).children(labels)
    }
}

/// A part of the window with this area.
fn place(room: Bounds<f32>) -> Div {
    let area = div().absolute().left(px(room.origin.x)).top(px(room.origin.y));
    area.w(px(room.size.width)).h(px(room.size.height)).overflow_hidden()
}

/// A part that can be clicked while something is typed elsewhere.
pub(super) fn keeping_focus(part: Stateful<Div>) -> Stateful<Div> {
    part.cursor_pointer().on_mouse_down(MouseButton::Left, |_, window, cx| {
        window.prevent_default();
        cx.stop_propagation();
    })
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use gpui::TestAppContext;

    use super::*;
    use crate::app::trial::Trial;

    #[gpui::test]
    fn names_stay_away_from_the_chat_of_a_small_screen(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry"], cx);
        trial.press("f");
        let mut names_show = |shows_chat: bool, width: f32, height: f32| {
            trial.cx.simulate_resize(size(px(width), px(height)));
            trial.pass(Duration::from_millis(20));
            trial.app(|app, _, cx| {
                assert!(app.is_fullscreen);
                app.shows_chat = shows_chat;
                app.names_until = Some(Instant::now() + Duration::from_secs(60));
                have(&app.places(cx.global()), |pane| matches!(pane, Pane::Names | Pane::Channels))
            })
        };
        assert!(names_show(true, 1280.0, 800.0));
        assert!(names_show(false, 640.0, 480.0));
        assert!(!names_show(true, 640.0, 480.0));
    }

    #[gpui::test]
    fn only_another_channel_brings_the_names_back_in_fullscreen(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry", "harbor"], cx);
        trial.press("f");
        trial.pass(Duration::from_millis(20));
        let mut names_show = |change: fn(&mut App)| {
            trial.app(|app, _, cx| {
                assert!(app.is_fullscreen);
                (app.brief_until, app.names_until) = (None, None);
                change(app);
                have(&app.places(cx.global()), |pane| matches!(pane, Pane::Names | Pane::Channels))
            })
        };
        assert!(!names_show(|_| {}));
        assert!(!names_show(|app| app.on_screen(|_| {})));
        assert!(names_show(|app| app.arrive(false)));
    }

    #[gpui::test]
    fn the_status_line_shows_in_fullscreen_only_for_what_has_no_other_place(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry", "harbor"], cx);
        trial.press("f");
        trial.pass(Duration::from_millis(20));
        let mut line_shows = |change: fn(&mut App)| {
            trial.app(|app, _, cx| {
                (app.brief_until, app.names_until, app.note, app.trouble) = (None, None, None, None);
                (app.mode, app.typed) = (Mode::Normal, Vec::new());
                change(app);
                have(&app.places(cx.global()), |pane| *pane == Pane::Status)
            })
        };
        assert!(!line_shows(|_| {}));
        assert!(!line_shows(|app| app.mode = Mode::Writing), "it would cover the line of the chat");
        assert!(!line_shows(|app| app.on_screen(|_| {})), "the controls show");
        assert!(line_shows(|app| app.mode = Mode::Searching));
        assert!(line_shows(|app| app.typed = vec!["g".to_owned()]));
        assert!(line_shows(|app| app.note = Some(("Volume 50%".into(), Instant::now()))));
    }

    #[gpui::test]
    fn a_chat_that_was_moved_leaves_the_controls_and_the_status_line_free(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry"], cx);
        trial.press("f");
        trial.pass(Duration::from_millis(20));
        let mut bottom = |has_controls: bool, has_note: bool| {
            trial.app(|app, _, cx| {
                app.floating.chat = Some(bounds(point(0.0, 0.0), size(0.2, 1.0)));
                app.mouse_until = has_controls.then(|| Instant::now() + Duration::from_secs(60));
                app.note = has_note.then(|| ("Volume 50%".into(), Instant::now() + Duration::from_secs(60)));
                app.typed.clear();
                let places = app.places(cx.global());
                let (placed, _) = app.arranged(&places, cx.global());
                let area = |is_wanted: fn(&Pane) -> bool| {
                    placed.iter().find(|placed| is_wanted(&placed.place.pane)).map(|placed| placed.area)
                };
                let chat = area(|pane| matches!(pane, Pane::Chat(_))).expect("a chat");
                (chat.bottom(), area(|pane| *pane == Pane::Status).map(|line| line.top()))
            })
        };
        let (free, _) = bottom(false, false);
        let (above_controls, _) = bottom(true, false);
        assert_eq!(free, 800.0);
        assert!(above_controls < free - 40.0, "{above_controls}");
        let (above_line, line) = bottom(false, true);
        assert_eq!(Some(above_line), line);

        trial.cx.simulate_resize(size(px(640.0), px(480.0)));
        trial.pass(Duration::from_millis(20));
        trial.app(|app, _, cx| {
            app.floating.chat = Some(bounds(point(0.0, 0.85), size(0.5, 0.15)));
            app.note = None;
            app.show_controls();
            let places = app.places(cx.global());
            let (placed, _) = app.arranged(&places, cx.global());
            let chat = placed.iter().find(|placed| matches!(placed.place.pane, Pane::Chat(_))).expect("a chat");
            assert!(chat.area.size.height > 50.0 && chat.area.bottom() < 440.0, "{:?}", chat.area);
        });
    }
}
