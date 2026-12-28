//! The page with all options.

use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    ParentElement, Pixels, SharedString, StatefulInteractiveElement, Styled, Window, black, div, px, relative, size,
};

use super::elements::{bar, capitalized, choice, face, field, heading, key, name, search_field, switch};
use super::player::{Area, remember, share_along};
use super::{App, Ask, Page};
use crate::icons::{Icon, icon};
use crate::keys::{Command, GROUPS};
use crate::layout::arrangement::arrange;
use crate::layout::{Layout, Pane};
use crate::look::Look;
use crate::settings::{
    ALERT_GAME, ALERT_LIVE, ALWAYS, BADGE_SIZE, CHAT_OPACITY, CHAT_WIDTH, EMOTE_SIZE, Kind, LOOK, NIGHT_LOOK, PAGES,
    ROW_GAP, SMALL_LAYOUT, Setting, TALL_LAYOUT, TEXT_SIZE, VERY_WIDE_LAYOUT, Value, WIDE_LAYOUT,
};
use crate::setup::log_path;

/// The width below which the names of the pages go above the options.
const NARROW: f32 = 560.0;

/// The width from which the file shows beside all options.
const WIDE: f32 = 1100.0;

/// The height from which the picture shows below the names of the pages.
const HIGH: f32 = 640.0;

/// Chat on the cards of looks.
const SAMPLE: [(&str, &str); 4] = [
    ("copper_finch", "that jump was clean"),
    ("papertiger", "one more run"),
    ("midnight_comet", "chat is this real"),
    ("foggygecko", "LETS GO"),
];

/// The shapes of windows that layouts are chosen for.
const SHAPES: [(&Setting, (f32, f32)); 4] = [
    (&WIDE_LAYOUT, (1920.0, 1169.0)),
    (&TALL_LAYOUT, (1440.0, 2529.0)),
    (&VERY_WIDE_LAYOUT, (4096.0, 1121.0)),
    (&SMALL_LAYOUT, (640.0, 480.0)),
];

/// The height of a drawing of a layout.
const PLAN: f32 = 66.0;

/// Where the viewer is on the page with all options.
#[derive(Default)]
pub struct Options {
    /// The page, by its place in the list.
    page: usize,
    /// The row with the cursor.
    row: usize,
    /// Whether options show that most people never need.
    shows_all: bool,
    /// What the names of options have to contain, on all pages.
    wanted: String,
    scroll: gpui::ScrollHandle,
}

/// Something on the page.
#[derive(Clone, Copy)]
enum Row {
    Heading(&'static str),
    Setting(&'static Setting),
    /// A command and its keys.
    Key(&'static Command),
    /// A rule for messages, by its place.
    Filter(usize),
    AddFilter,
    Account,
    WebsiteToken,
    /// A file or folder of the viewer, with its name.
    File(&'static str, &'static str),
    Log,
    WriteExamples,
}

/// The icon beside the name of a page.
fn icon_of(page: &str) -> Option<Icon> {
    let icon = match page {
        "Keys" => Icon::Keys,
        "Look" => Icon::Look,
        "Layout" => Icon::Layout,
        "Chat" => Icon::Chat,
        "Badges" => Icon::Badges,
        "Filters" => Icon::Filters,
        "Video" => Icon::Video,
        "Recording" => Icon::Record,
        "Alerts" => Icon::Alerts,
        "Account" => Icon::Account,
        "Files" => Icon::Folder,
        _ => return None,
    };
    Some(icon)
}

impl Options {
    fn title(&self) -> &'static str {
        PAGES[self.page].0
    }

    /// Whether the page has a line for what is asked.
    pub fn has_place_for(&self, ask: &Ask) -> bool {
        match ask {
            Ask::Option | Ask::Setting(_) => true,
            Ask::Filter => self.title() == "Filters",
            Ask::WebsiteToken => self.title() == "Account",
            Ask::Note(_) | Ask::Recordings => false,
        }
    }

    /// Shows only options and commands with this in their names, from all pages.
    pub fn look_for(&mut self, wanted: &str, filters: usize) {
        self.wanted = wanted.trim().to_lowercase();
        self.go_to_first(filters);
    }

    fn found(&self) -> Vec<Row> {
        let is_wanted = |name: &str| name.to_lowercase().contains(&self.wanted);
        let mut found = Vec::new();
        for (page, headings) in PAGES {
            let settings = headings.iter().flat_map(|(_, settings)| *settings);
            let mut settings = settings.filter(|setting| is_wanted(setting.name) || is_wanted(page)).peekable();
            if settings.peek().is_some() {
                found.push(Row::Heading(page));
            }
            found.extend(settings.map(|setting| Row::Setting(setting)));
        }
        for (group, commands) in &GROUPS {
            let mut commands = commands.iter().filter(|command| is_wanted(&command.does())).peekable();
            if commands.peek().is_some() {
                found.push(Row::Heading(group));
            }
            found.extend(commands.map(Row::Key));
        }
        found
    }

    fn rows(&self, filters: usize) -> Vec<Row> {
        if !self.wanted.is_empty() {
            return self.found();
        }
        let mut own = match self.title() {
            "Filters" => (0..filters).map(Row::Filter).chain([Row::AddFilter]).collect(),
            "Account" => vec![Row::Account, Row::WebsiteToken],
            "Files" => vec![
                Row::File("Settings", "settings.kdl"),
                Row::File("Keys", "keys.kdl"),
                Row::File("Filters", "filters.kdl"),
                Row::File("Layouts", "layouts"),
                Row::File("Looks", "looks"),
                Row::Log,
                Row::WriteExamples,
            ],
            _ => Vec::new(),
        };
        for (heading, settings) in PAGES[self.page].1 {
            let shown = settings.iter().filter(|setting| self.shows_all || !setting.is_advanced);
            let mut shown = shown.map(|setting| Row::Setting(setting)).peekable();
            if shown.peek().is_some() && !heading.is_empty() {
                own.push(Row::Heading(heading));
            }
            own.extend(shown);
        }
        if self.title() == "Keys" {
            for (group, commands) in &GROUPS {
                own.push(Row::Heading(group));
                own.extend(commands.iter().map(Row::Key));
            }
        }
        own
    }

    /// Moves the cursor to the next row that is more than a heading.
    fn step(&mut self, down: bool, rows: &[Row]) {
        let is_option = |place: &usize| !matches!(rows[*place], Row::Heading(_));
        let next = if down {
            (self.row + 1..rows.len()).find(is_option)
        } else {
            (0..self.row.min(rows.len())).rev().find(is_option)
        };
        self.row = next.unwrap_or(self.row);
        self.scroll.scroll_to_item(self.row);
    }

    fn turn_to(&mut self, page: usize, filters: usize) {
        self.page = page % PAGES.len();
        self.wanted.clear();
        self.go_to_first(filters);
    }

    fn go_to_first(&mut self, filters: usize) {
        let rows = self.rows(filters);
        self.row = rows.iter().position(|row| !matches!(row, Row::Heading(_))).unwrap_or(0);
        self.scroll.set_offset(gpui::point(px(0.0), px(0.0)));
    }
}

impl App {
    /// Shows the page with all options, or closes it.
    pub(super) fn show_options(&mut self) {
        self.page = match self.page {
            Some(Page::Options(_)) => None,
            _ => {
                let mut options = Options::default();
                options.turn_to(0, 0);
                Some(Page::Options(options))
            }
        };
    }

    /// Reads a key while the options are open.
    pub(super) fn press_on_options(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let filters = self.setup.filters.0.len();
        let Some(Page::Options(options)) = &mut self.page else { return };
        let rows = options.rows(filters);
        let row = rows.get(options.row).copied();
        match key {
            "j" | "Down" => options.step(true, &rows),
            "k" | "Up" => options.step(false, &rows),
            "Tab" | "L" | "Ctrl-d" => options.turn_to(options.page + 1, filters),
            "Shift-Tab" | "H" | "Ctrl-u" => options.turn_to(options.page + PAGES.len() - 1, filters),
            "a" => {
                options.shows_all = !options.shows_all;
                options.row = options.row.min(options.rows(filters).len().saturating_sub(1));
            }
            "h" | "Left" | "l" | "Right" => {
                if let Some(Row::Setting(setting)) = row {
                    self.step_option(setting, matches!(key, "l" | "Right"), window, cx);
                }
            }
            "/" => {
                let wanted = options.wanted.clone();
                self.ask(Ask::Option, wanted, window, cx);
            }
            "Enter" | "Space" => self.use_row(row, window, cx),
            "r" => {
                if let Some(Row::Setting(setting)) = row {
                    self.choose(setting, None, window, cx);
                }
            }
            "d" | "x" | "Delete" => {
                if let Some(Row::Filter(place)) = row {
                    if let Err(error) = self.setup.remove_filter(place) {
                        self.say(format!("{error:#}"), cx);
                    }
                    self.follow_settings(window, cx);
                }
            }
            "o" if matches!(row, Some(Row::Filter(_) | Row::AddFilter)) => {
                self.use_row(Some(Row::AddFilter), window, cx);
            }
            _ => {}
        }
    }

    fn use_row(&mut self, row: Option<Row>, window: &mut Window, cx: &mut Context<Self>) {
        match row {
            Some(Row::Setting(setting)) => match setting.kind {
                Kind::Text(_) => {
                    let text = self.setup.settings.chosen(setting).map(|_| self.setup.settings.text(setting));
                    self.ask(Ask::Setting(setting), text.unwrap_or_default(), window, cx);
                }
                Kind::Words(_) => {
                    let words = self.setup.settings.words(setting).join(" ");
                    self.ask(Ask::Setting(setting), words, window, cx);
                }
                _ => self.step_option(setting, true, window, cx),
            },
            Some(Row::AddFilter) => self.ask(Ask::Filter, SharedString::default(), window, cx),
            Some(Row::Account) => self.sign_in_or_out(window, cx),
            Some(Row::WebsiteToken) => self.ask(Ask::WebsiteToken, "", window, cx),
            Some(Row::File(_, name)) => cx.reveal_path(&self.setup.folder.join(name)),
            Some(Row::Log) => cx.reveal_path(&log_path()),
            Some(Row::WriteExamples) => {
                let note = match self.setup.write_examples() {
                    Ok(()) => self.setup.folder.display().to_string(),
                    Err(error) => format!("{error:#}"),
                };
                self.say(note, cx);
            }
            Some(Row::Filter(_) | Row::Heading(_) | Row::Key(_)) | None => {}
        }
    }

    /// Goes to the next value of an option, or to the one before.
    fn step_option(&mut self, setting: &'static Setting, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let value = match setting.kind {
            Kind::Switch(_) => Value::Switch(!self.setup.settings.is_on(setting)),
            Kind::Amount(_, _, [least, most, step]) => {
                let amount = self.shown_amount(setting, cx) + if forward { step } else { -step };
                Value::Amount((amount / step).round().mul_add(step, 0.0).clamp(least, most))
            }
            Kind::Choice(..) => {
                let choices = self.choices(setting);
                let now = self.setup.settings.text(setting);
                let place = choices.iter().position(|choice| *choice == now);
                let next = match place {
                    None => 0,
                    Some(place) if forward => (place + 1) % choices.len(),
                    Some(place) => (place + choices.len() - 1) % choices.len(),
                };
                Value::Text(choices[next].clone())
            }
            Kind::Text(_) | Kind::Words(_) => return,
        };
        self.choose(setting, Some(value), window, cx);
    }

    /// The words that can be chosen for an option.
    fn choices(&self, setting: &'static Setting) -> Vec<SharedString> {
        let (is_look, is_layout) = (
            [&LOOK, &NIGHT_LOOK].iter().any(|look| look.path == setting.path),
            [&WIDE_LAYOUT, &TALL_LAYOUT, &VERY_WIDE_LAYOUT, &SMALL_LAYOUT].iter().any(|one| one.path == setting.path),
        );
        let is_channels = [&ALWAYS, &ALERT_LIVE, &ALERT_GAME].iter().any(|one| one.path == setting.path);
        let fixed: Vec<SharedString> = match setting.kind {
            Kind::Choice(_, words) | Kind::Words(words) => words.iter().map(|word| (*word).into()).collect(),
            _ => Vec::new(),
        };
        let mut choices = fixed;
        if is_look {
            choices.extend(self.setup.looks.iter().map(|(name, _)| name.clone()));
        } else if is_layout {
            choices.extend(self.setup.layouts.iter().map(|(name, _)| name.clone()));
        } else if is_channels {
            choices.extend(self.tabs.iter().map(|tab| tab.name.clone()));
            choices.extend(self.setup.settings.words(setting));
            let mut known = std::collections::HashSet::new();
            choices.retain(|choice| known.insert(choice.clone()));
        }
        choices
    }

    /// What counts for an option, as people write it.
    pub(super) fn value_in_words(&self, setting: &Setting, cx: &gpui::App) -> SharedString {
        match (self.setup.settings.value(setting), &setting.kind) {
            (Value::Switch(is_on), _) => if is_on { "On" } else { "Off" }.into(),
            (Value::Amount(_), Kind::Amount(_, unit, _)) => {
                format!("{} {unit}", (self.shown_amount(setting, cx) * 10.0).round() / 10.0).into()
            }
            (Value::Amount(amount), _) => amount.to_string().into(),
            (Value::Text(text), Kind::Choice(..)) => capitalized(&text),
            (Value::Text(text), _) => text,
            (Value::Words(words), _) => words.join(", ").into(),
        }
    }

    /// The number that counts for an option, which may come from the look.
    fn shown_amount(&self, setting: &Setting, cx: &gpui::App) -> f64 {
        if self.setup.settings.chosen(setting).is_some() {
            return self.setup.settings.amount(setting);
        }
        let look = cx.global::<Look>();
        let from_look = [
            (&TEXT_SIZE, f32::from(look.size)),
            (&EMOTE_SIZE, f32::from(look.emote)),
            (&ROW_GAP, f32::from(look.gap)),
            (&BADGE_SIZE, f32::from(look.badge)),
            (&CHAT_WIDTH, 340.0),
            (&CHAT_OPACITY, look.over.a * 100.0),
        ];
        let found = from_look.iter().find(|(known, _)| known.path == setting.path);
        found.map_or(self.setup.settings.amount(setting), |(_, amount)| f64::from(*amount))
    }

    /// Adds a rule for messages, which then counts at once.
    pub(super) fn add_filter(&mut self, line: &str, cx: &mut Context<Self>) {
        match self.setup.add_filter(line) {
            Ok(()) => self.say("Filter added", cx),
            Err(error) => self.say(format!("{error:#}"), cx),
        }
        self.judge_again(cx);
    }

    fn turn_options_to(&mut self, page: usize, cx: &mut Context<Self>) {
        if let Some(Page::Options(options)) = &mut self.page {
            options.turn_to(page, self.setup.filters.0.len());
            cx.notify();
        }
    }

    pub(super) fn options(&self, options: &Options, width: f32, look: &Look, cx: &mut Context<Self>) -> Div {
        let is_narrow = width < NARROW;
        let rows = options.rows(self.setup.filters.0.len());
        let drawn = rows.iter().enumerate().map(|(place, row)| self.row(place, *row, options, look, cx));
        let title = if options.wanted.is_empty() { options.title() } else { "Search" };
        let list = div()
            .id("options")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&options.scroll)
            .px(px(if is_narrow { 14.0 } else { 26.0 }))
            .pb(px(40.0))
            .children(drawn.collect::<Vec<_>>());
        let title = heading(title, 18.0, look).flex_none().px(px(if is_narrow { 26.0 } else { 38.0 }));
        let body = div().flex_1().min_w_0().min_h_0().flex().flex_col();
        let body = body.child(title.pt(px(24.0)).pb(px(8.0))).child(list);
        let file = (options.shows_all && width > WIDE).then(|| self.settings_file(options, &rows, look, cx));
        let page = div().size_full().flex();
        if is_narrow {
            return page.flex_col().child(self.page_names_above(options, look, cx)).child(body);
        }
        page.child(self.page_names(options, width, look, cx)).child(body).children(file)
    }

    /// The names of the pages in a few lines.
    fn page_names_above(&self, options: &Options, look: &Look, cx: &mut Context<Self>) -> Div {
        let names = PAGES.iter().enumerate().map(|(place, (name, _))| {
            let is_current = place == options.page && options.wanted.is_empty();
            let entry = choice(*name, is_current, look).id(*name);
            entry.on_click(cx.listener(move |app, _, _, cx| app.turn_options_to(place, cx)))
        });
        div().flex_none().flex().flex_wrap().gap(px(4.0)).px(px(26.0)).pt(px(14.0)).children(names)
    }

    /// The names of the pages in a column, with the picture below.
    fn page_names(&self, options: &Options, width: f32, look: &Look, cx: &mut Context<Self>) -> Div {
        let shelf_width = if width < 1000.0 { 200.0 } else { 224.0 };
        let entry = |id: &'static str| {
            let entry = div().id(id).flex().items_center().gap(px(10.0)).h(px(32.0));
            let entry = entry.mx(px(6.0)).px(px(12.0)).rounded(look.radius);
            entry.cursor_pointer().hover(|entry| entry.bg(look.picked))
        };
        let names = PAGES.iter().enumerate().map(|(place, (page, _))| {
            let row = entry(page).on_click(cx.listener(move |app, _, _, cx| app.turn_options_to(place, cx)));
            let row = row.children(icon_of(page).map(|sign| icon(sign, px(16.0))));
            if place == options.page && options.wanted.is_empty() {
                row.bg(look.picked).child(name(*page, look))
            } else {
                row.child(*page)
            }
        });
        let input = matches!(self.ask, Some(Ask::Option)).then(|| self.input());
        let search = search_field(input, &options.wanted, look)
            .id("search-options")
            .w_auto()
            .mx(px(12.0))
            .mb(px(12.0))
            .on_click(cx.listener(|app, _, window, cx| app.press_on_options("/", window, cx)));
        let advanced = entry("advanced")
            .mt(px(14.0))
            .child(icon(Icon::Advanced, px(16.0)))
            .child("Advanced")
            .child(key("a", look))
            .child(div().flex_1())
            .child(switch(options.shows_all, look))
            .on_click(cx.listener(|app, _, window, cx| {
                app.press_on_options("a", window, cx);
                cx.notify();
            }));
        let names = div()
            .id("pages")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .pt(px(14.0))
            .child(search)
            .children(names)
            .child(advanced);
        let has_picture = self.size.height > px(HIGH) && !self.tabs.is_empty();
        let picture = has_picture.then(|| {
            let area = div().relative().flex_none().w_full().h(px(shelf_width * 9.0 / 16.0)).overflow_hidden();
            self.watched_picture(area.bg(black()), look, cx)
        });
        let shelf = div().flex_none().w(px(shelf_width)).h_full().flex().flex_col().bg(look.shelf);
        shelf.child(names).children(picture)
    }

    /// The file as the choices make it, with the line of the option under the cursor.
    fn settings_file(&self, options: &Options, rows: &[Row], look: &Look, cx: &gpui::App) -> Div {
        let picked = match rows.get(options.row) {
            Some(Row::Setting(setting)) => Some(*setting),
            _ => None,
        };
        let is_picked = |setting: &Setting| picked.is_some_and(|picked| picked.path == setting.path);
        let settings = &self.setup.settings;
        let lines = crate::settings::all().filter(|setting| settings.chosen(setting).is_some() || is_picked(setting));
        let lines = lines.map(|setting| {
            let line = div().px(px(18.0)).py(px(1.0)).child(setting.line(&match setting.kind {
                Kind::Amount(..) => Value::Amount(self.shown_amount(setting, cx)),
                _ => settings.value(setting),
            }));
            let line = if settings.chosen(setting).is_some() { line } else { line.text_color(look.faint) };
            if is_picked(setting) { line.bg(look.picked) } else { line }
        });
        let file = div().flex_none().w(px(340.0)).h_full().overflow_hidden().bg(look.shelf).pt(px(26.0));
        let title = div().px(px(18.0)).pb(px(12.0)).text_color(look.dim).child("settings.kdl");
        let file = file.font(look.code_font.clone()).text_size(px(12.0)).line_height(px(19.0));
        file.child(title).children(lines.collect::<Vec<_>>())
    }

    fn row(&self, place: usize, row: Row, options: &Options, look: &Look, cx: &mut Context<Self>) -> AnyElement {
        let is_picked = place == options.row;
        let text = |text: &str| div().child(SharedString::from(text.to_owned()));
        let push = |text: &'static str, is_main: bool| choice(text, is_main, look);
        let path = |path: String| div().min_w_0().truncate().text_color(look.dim).child(path);
        let (title, control) = match row {
            Row::Heading(title) => {
                let heading = heading(title, 12.0, look).px(px(12.0)).pt(px(18.0)).pb(px(5.0)).text_color(look.dim);
                return heading.into_any_element();
            }
            Row::Setting(setting) => (text(setting.name), self.control(setting, look, cx)),
            Row::Key(command) => {
                let keys = self.setup.keys.keys_for(command).map(|typed| key(typed.to_string(), look));
                let keys = div().flex().gap(px(6.0)).children(keys.collect::<Vec<_>>());
                (div().child(command.does()), keys)
            }
            Row::Filter(place) => {
                let filter = &self.setup.filters.0[place];
                let counts = self.tabs.iter().map(|tab| tab.room.read(cx).count_of(filter, &tab.name, self.own_name()));
                let count: usize = counts.sum();
                let verdict = div().w(px(76.0)).flex_none().text_color(look.dim).child(capitalized(filter.verdict()));
                let title = div().flex().child(verdict).child(div().min_w_0().child(filter.in_words()));
                let delete = choice("", false, look)
                    .py(px(5.0))
                    .child(icon(Icon::Delete, px(14.0)))
                    .id(("delete-filter", place));
                let delete = delete.on_click(cx.listener(move |app, _, window, cx| {
                    cx.stop_propagation();
                    app.delete_filter(place, window, cx);
                }));
                let count = div().text_color(look.dim).child(count.to_string());
                (title, div().flex().items_center().gap(px(14.0)).child(count).child(delete))
            }
            Row::AddFilter if matches!(self.ask, Some(Ask::Filter)) => (field(look).child(self.text(look)), div()),
            Row::AddFilter => {
                let title = div().flex().items_center().gap(px(8.0)).text_color(look.dim);
                (title.child(icon(Icon::Add, px(15.0))).child("Add filter"), key("o", look))
            }
            Row::Account => match &self.account {
                Some(account) => {
                    let info = self.info_of(&account.login);
                    let title = div().flex().items_center().gap(px(12.0));
                    let title = title.child(face(info, &account.login, px(32.0), look, cx));
                    (title.child(name(account.login.clone(), look)), push("Sign out", false))
                }
                None => (text("Twitch"), push("Sign in", true)),
            },
            Row::WebsiteToken => {
                let is_asked = matches!(self.ask, Some(Ask::WebsiteToken));
                let state = if self.memory.now.has_website_token { "Saved" } else { "None" };
                let line = field(look).child(if is_asked { self.text(look).w(px(220.0)) } else { text(state) });
                (text("Website token"), line)
            }
            Row::File(title, file) => (text(title), path(self.setup.folder.join(file).display().to_string())),
            Row::Log => (text("Log"), path(log_path().display().to_string())),
            Row::WriteExamples => (text("Layouts, looks and filters"), push("Write examples", false)),
        };
        let is_large = matches!(row, Row::Setting(setting) if is_drawn(setting));
        let mut frame = div()
            .id(("row", place))
            .w_full()
            .max_w(px(920.0))
            .min_h(px(38.0))
            .px(px(12.0))
            .py(px(7.0))
            .rounded(look.radius)
            .flex()
            .gap_x(px(24.0))
            .gap_y(px(8.0))
            .on_click(cx.listener(move |app, _, window, cx| {
                if let Some(Page::Options(options)) = &mut app.page {
                    options.row = place;
                }
                let has_controls =
                    matches!(row, Row::Setting(Setting { kind: Kind::Choice(..) | Kind::Amount(..), .. }));
                if !has_controls && app.ask.is_none() {
                    app.use_row(Some(row), window, cx);
                }
                cx.notify();
            }));
        frame = if is_large {
            // The page about looks starts with them, under the same name.
            let is_named = !matches!(row, Row::Setting(setting) if setting.path == LOOK.path);
            frame.flex_col().children(is_named.then_some(title)).child(control)
        } else {
            let title = title.flex_1().min_w(px(120.0));
            frame.items_center().child(title).child(control.max_w(relative(0.66)))
        };
        if is_picked {
            frame = frame.bg(look.picked);
        }
        if !matches!(row, Row::Setting(Setting { kind: Kind::Choice(..) | Kind::Amount(..), .. }) | Row::Key(_)) {
            frame = frame.cursor_pointer();
        }
        frame.into_any_element()
    }

    /// What shows and changes the value of an option.
    fn control(&self, setting: &'static Setting, look: &Look, cx: &mut Context<Self>) -> Div {
        let button = |text: SharedString, is_chosen: bool, value: Value| {
            let id = SharedString::from(format!("{} {text}", setting.path));
            choice(text, is_chosen, look).id(id).on_click(cx.listener(move |app, _, window, cx| {
                cx.stop_propagation();
                app.choose(setting, Some(value.clone()), window, cx);
            }))
        };
        let row = div().flex().flex_wrap().items_center().gap(px(4.0)).justify_end();
        let settings = &self.setup.settings;
        match setting.kind {
            Kind::Switch(_) => row.child(switch(settings.is_on(setting), look)),
            Kind::Choice(..) if setting.path == LOOK.path => self.look_cards(look, cx),
            Kind::Choice(..) if is_drawn(setting) => self.plans(setting, look, cx),
            Kind::Choice(..) => {
                let now = settings.text(setting);
                let choices = self.choices(setting).into_iter();
                row.children(choices.map(|choice| button(capitalized(&choice), choice == now, Value::Text(choice))))
            }
            Kind::Words(_) => {
                let now = settings.words(setting);
                let choices = self.choices(setting).into_iter().map(|choice| {
                    let is_chosen = now.contains(&choice);
                    let mut words = now.clone();
                    if is_chosen {
                        words.retain(|word| *word != choice)
                    } else {
                        words.push(choice.clone())
                    }
                    button(choice, is_chosen, Value::Words(words))
                });
                let row = row.children(choices.collect::<Vec<_>>());
                if self.asks_for(setting) { row.child(field(look).child(self.text(look).w(px(220.0)))) } else { row }
            }
            Kind::Amount(_, _, range) => {
                let amount = self.shown_amount(setting, cx);
                let share = (amount - range[0]) / (range[1] - range[0]);
                let area = Area::default();
                let slide = move |position: Pixels, area: &Area| {
                    let [least, most, step] = range;
                    let wanted = least + f64::from(share_along(position, area)) * (most - least);
                    ((wanted / step).round() * step).clamp(least, most)
                };
                let (pressed, moved) = (area.clone(), area.clone());
                let line = div()
                    .id(setting.path)
                    .relative()
                    .w(px(130.0))
                    .h(px(24.0))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .child(bar(share as f32, look).w_full())
                    .child(remember(&area))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |app, event: &MouseDownEvent, window, cx| {
                            let wanted = slide(event.position.x, &pressed);
                            app.choose(setting, Some(Value::Amount(wanted)), window, cx);
                        }),
                    )
                    .on_mouse_move(cx.listener(move |app, event: &MouseMoveEvent, window, cx| {
                        let wanted = slide(event.position.x, &moved);
                        if event.pressed_button == Some(MouseButton::Left) && wanted != app.shown_amount(setting, cx) {
                            app.choose(setting, Some(Value::Amount(wanted)), window, cx);
                        }
                    }));
                let shown = self.value_in_words(setting, cx);
                row.flex_none().flex_nowrap().child(line).child(div().w(px(88.0)).text_right().child(shown))
            }
            Kind::Text(_) if self.asks_for(setting) => row.child(field(look).child(self.text(look).w(px(220.0)))),
            Kind::Text(_) => {
                let text = Some(settings.text(setting)).filter(|text| !text.is_empty());
                row.min_w_0().child(field(look).truncate().child(text.unwrap_or_else(|| "None".into())))
            }
        }
    }

    fn asks_for(&self, setting: &Setting) -> bool {
        matches!(&self.ask, Some(Ask::Setting(asked)) if asked.path == setting.path)
    }

    /// The looks, each one drawn as itself.
    fn look_cards(&self, look: &Look, cx: &mut Context<Self>) -> Div {
        let now = self.setup.settings.text(&LOOK);
        let cards = self.setup.looks.iter().map(|(title, card)| {
            let lines = SAMPLE.iter().map(|(chatter, text)| {
                let chatter = div().flex_none().font(card.name_font.clone()).text_color(card.current).child(*chatter);
                let line = div().flex().gap(px(4.0)).overflow_hidden().child(chatter);
                line.child(div().min_w_0().truncate().child(*text))
            });
            let colors = [card.text, card.dim, card.current, card.alert, card.recording];
            let colors = colors.map(|color| div().size(px(18.0)).rounded(card.radius).bg(color));
            let chosen = title.clone();
            let title = heading(capitalized(title), 17.0, card);
            div()
                .id(title_of(&chosen))
                .flex_1()
                .min_w(px(170.0))
                .p(px(3.0))
                .rounded(look.radius)
                .bg(if now == chosen { look.current } else { look.edge.opacity(0.0) })
                .cursor_pointer()
                .child(
                    div()
                        .h_full()
                        .px(px(14.0))
                        .py(px(12.0))
                        .bg(card.panel)
                        .text_color(card.text)
                        .font(card.font.clone())
                        .text_size(card.size)
                        .line_height(card.line_height)
                        .border_1()
                        .border_color(look.faint)
                        .rounded(card.radius)
                        .child(title.mb(px(5.0)))
                        .children(lines)
                        .child(div().flex().gap(px(5.0)).mt(px(8.0)).children(colors)),
                )
                .on_click(cx.listener(move |app, _, window, cx| {
                    cx.stop_propagation();
                    app.choose(&LOOK, Some(Value::Text(chosen.clone())), window, cx);
                }))
        });
        div().flex().flex_wrap().gap(px(5.0)).children(cards.collect::<Vec<_>>())
    }

    /// The layouts, drawn for a window of the shape that the option is about.
    fn plans(&self, setting: &'static Setting, look: &Look, cx: &mut Context<Self>) -> Div {
        let shape =
            SHAPES.iter().find(|(known, _)| known.path == setting.path).map_or((16.0, 9.0), |(_, shape)| *shape);
        let now = self.setup.settings.text(setting);
        let plans = self.choices(setting).into_iter().map(|chosen| {
            // Windows of other shapes can have the layout of wide ones.
            let named = if chosen == "the same" { self.setup.settings.text(&WIDE_LAYOUT) } else { chosen.clone() };
            let layout = self.setup.layouts.iter().find(|(name, _)| *name == named).map(|(_, layout)| layout);
            let is_chosen = now == chosen;
            let drawing = match layout {
                Some(layout) => plan(layout, shape, look),
                None => div().w(px(84.0)).h(px(PLAN)).bg(look.void),
            };
            let frame = div().p(px(2.0)).bg(if is_chosen { look.current } else { look.edge }).child(drawing);
            let title = capitalized(&chosen);
            let title = if is_chosen { name(title, look) } else { div().text_color(look.dim).child(title) };
            div()
                .id(SharedString::from(format!("{} {chosen}", setting.path)))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(3.0))
                .cursor_pointer()
                .child(frame)
                .child(title)
                .on_click(cx.listener(move |app, _, window, cx| {
                    cx.stop_propagation();
                    app.choose(setting, Some(Value::Text(chosen.clone())), window, cx);
                }))
        });
        div().flex().flex_wrap().gap(px(14.0)).children(plans.collect::<Vec<_>>())
    }

    fn delete_filter(&mut self, place: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = self.setup.remove_filter(place) {
            self.say(format!("{error:#}"), cx);
        }
        self.follow_settings(window, cx);
    }
}

/// Whether the choices for an option are pictures.
fn is_drawn(setting: &Setting) -> bool {
    setting.path == LOOK.path || SHAPES.iter().any(|(shape, _)| shape.path == setting.path)
}

fn title_of(look: &str) -> SharedString {
    format!("look {look}").into()
}

/// A small drawing of a layout in a window of this shape.
fn plan(layout: &Layout, (width, height): (f32, f32), look: &Look) -> Div {
    let scale = PLAN / height;
    let placed = arrange(layout.panes(height > width, false), size(width, height), &look.measures());
    let panes = placed.iter().filter(|placed| !placed.place.is_brief).filter_map(|placed| {
        let color = match placed.place.pane {
            Pane::Picture | Pane::Wall | Pane::Second => look.plan_picture,
            Pane::Chat(_) | Pane::Mentions => look.plan_chat,
            Pane::Tabs | Pane::Channels | Pane::Stills => look.plan_channels,
            _ => return None,
        };
        let area = placed.area;
        let pane = div().absolute().left(px(area.origin.x * scale)).top(px(area.origin.y * scale)).bg(color);
        let gap = 1.0;
        let pane =
            pane.w(px((area.size.width * scale - gap).max(1.0))).h(px((area.size.height * scale - gap).max(1.0)));
        Some(pane)
    });
    let drawing = div().relative().w(px(width * scale)).h(px(PLAN)).overflow_hidden().bg(look.void);
    drawing.children(panes.collect::<Vec<_>>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cursor_stays_on_options() {
        let mut options = Options::default();
        for page in 0..PAGES.len() {
            options.turn_to(page, 2);
            let rows = options.rows(2);
            assert!(!rows.is_empty(), "{}", options.title());
            for _ in 0..rows.len() {
                options.step(true, &rows);
                assert!(!matches!(rows[options.row], Row::Heading(_)));
            }
            let last = options.row;
            options.step(true, &rows);
            assert_eq!(options.row, last);
        }
    }

    #[test]
    fn rare_options_show_only_on_demand() {
        let mut options = Options::default();
        options.turn_to(PAGES.iter().position(|(name, _)| *name == "Keys").expect("a page"), 0);
        let few = options.rows(0).len();
        options.shows_all = true;
        assert!(options.rows(0).len() > few);
    }
}
