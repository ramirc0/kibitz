//! The page with all options.

use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    ParentElement, Pixels, SharedString, StatefulInteractiveElement, Styled, Window, black, div, px, relative, size,
};

use gpui_component::scroll::ScrollableElement;

use super::elements::{
    capitalized, choice, face, field, heading, key, name, search_field, small_push, switch, typed_text,
};
use super::panes::keeping_focus;
use super::player::{Area, share_along, slider};
use super::{App, Ask, Mode, Page};
use crate::filter::{SUBJECTS, VERDICTS, rule};
use crate::hint;
use crate::icons::{Icon, icon};
use crate::keys::{Command, GROUPS};
use crate::layout::arrangement::arrange;
use crate::layout::{Layout, Pane};
use crate::scheme::Scheme;
use crate::settings::{
    ALERT_GAME, ALERT_LIVE, ALWAYS, BADGE_SIZE, CHAT_OPACITY, CHAT_WIDTH, EMOTE_SIZE, Kind, NIGHT_THEME, NONE, PAGES,
    PALETTE, ROW_GAP, SMALL_LAYOUT, Setting, TALL_LAYOUT, TEXT_SIZE, THEME, VERY_WIDE_LAYOUT, Value, WIDE_LAYOUT,
};
use crate::setup::log_path;
use crate::theme::Theme;

/// The width below which the names of the pages go above the options.
const NARROW: f32 = 560.0;

/// The largest number that can be chosen by dragging along a line.
const MOST_ON_A_LINE: f64 = 720.0;

/// The most width that the options take.
const COLUMN: f32 = 860.0;

/// The width from which the file shows beside all options.
const WIDE: f32 = 1100.0;

/// The height from which the picture shows below the names of the pages.
const HIGH: f32 = 640.0;

/// Chat on the cards of themes.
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
    new_keys: Option<NewKeys>,
    /// What the next filter does, and the place of what it is about.
    new_filter: (usize, usize),
}

/// Keys that the viewer presses for a command.
struct NewKeys {
    command: &'static Command,
    typed: Vec<String>,
    /// Whether the command keeps its other keys.
    is_added: bool,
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
        "Keybindings" => Icon::Keys,
        "Theme" => Icon::Theme,
        "Layout" => Icon::Layout,
        "Chat" => Icon::Chat,
        "Badges" => Icon::Badges,
        "Filters" => Icon::Filters,
        "Video" => Icon::Video,
        "Recording" => Icon::Record,
        "Notifications" => Icon::Alerts,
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

    /// Whether every key belongs to a command that gets new ones.
    pub fn takes_keys(&self) -> bool {
        self.new_keys.is_some()
    }

    /// The line for a filter about `text`, with what the viewer chose beside it.
    pub fn filter_about(&self, text: &str) -> String {
        rule(VERDICTS[self.new_filter.0].1, SUBJECTS[self.new_filter.1].0, text)
    }

    /// Goes to the next thing that the new filter can do, or can be about.
    pub fn turn_filter(&mut self, is_about: bool) {
        let (verdict, subject) = &mut self.new_filter;
        if is_about {
            *subject = (*subject + 1) % SUBJECTS.len();
        } else {
            *verdict = (*verdict + 1) % VERDICTS.len();
        }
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
                Row::File("Keybindings", "keys.kdl"),
                Row::File("Filters", "filters.kdl"),
                Row::File("Layouts", "layouts"),
                Row::File("Themes", "themes"),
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
        if self.title() == "Keybindings" {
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

    /// Goes to another page if this key does that. The pages are one below another.
    fn turn(&mut self, key: &str, filters: usize) -> bool {
        match key {
            "J" | "Shift-Down" | "Tab" | "Ctrl-d" => self.turn_to(self.page + 1, filters),
            "K" | "Shift-Up" | "Shift-Tab" | "Ctrl-u" => self.turn_to(self.page + PAGES.len() - 1, filters),
            _ => return false,
        }
        true
    }

    fn turn_to(&mut self, page: usize, filters: usize) {
        self.page = page % PAGES.len();
        self.wanted.clear();
        self.new_keys = None;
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
            _ if options.turn(key, filters) => {}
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
            "r" => match row {
                Some(Row::Setting(setting)) => self.choose(setting, None, window, cx),
                Some(Row::Key(command)) => {
                    let usual: Vec<String> = self.setup.usual_keys.keys_for(command).collect();
                    self.give_keys(command, &usual, window, cx);
                }
                _ => {}
            },
            "o" if let Some(Row::Key(command)) = row => self.take_new_keys(command, true),
            "d" | "x" | "Delete" => {
                if let Some(Row::Key(command)) = row {
                    self.give_keys(command, &[], window, cx);
                }
                if let Some(Row::Filter(place)) = row {
                    if let Err(error) = self.setup.remove_filter(place) {
                        self.refuse(format!("{error:#}"), cx);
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
                // Its names are too many for this page.
                Kind::Text(_) if setting.path == PALETTE.path => {
                    self.enter(Mode::Commanding, window, cx);
                    let line = format!("{} ", setting.path);
                    self.input().clone().update(cx, |input, cx| input.set_value(line, window, cx));
                }
                Kind::Text(_) => {
                    let text = self.setup.settings.chosen(setting).map(|_| self.setup.settings.text(setting));
                    self.ask(Ask::Setting(setting), text.unwrap_or_default(), window, cx);
                }
                Kind::Words(_) => {
                    let words = self.setup.settings.words(setting).join(" ");
                    self.ask(Ask::Setting(setting), words, window, cx);
                }
                Kind::Amount(..) => {
                    let amount = self.shown_number(setting, cx);
                    self.ask(Ask::Setting(setting), amount, window, cx);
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
            Some(Row::Key(command)) => self.take_new_keys(command, false),
            Some(Row::Filter(_) | Row::Heading(_)) | None => {}
        }
    }

    /// Waits for the keys that shall lead to a command.
    fn take_new_keys(&mut self, command: &'static Command, is_added: bool) {
        if let Some(Page::Options(options)) = &mut self.page {
            options.new_keys = Some(NewKeys { command, typed: Vec::new(), is_added });
        }
    }

    /// Reads a key for the command that gets new ones.
    pub(super) fn press_new_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Page::Options(options)) = &mut self.page else { return };
        let Some(mut new) = options.new_keys.take() else { return };
        match key {
            "Escape" => {}
            "Enter" if !new.typed.is_empty() => {
                let mut wanted = vec![new.typed.join(" ")];
                if new.is_added {
                    // Those that collide with the new ones have to go.
                    let others = self.setup.keys.keys_for(new.command).filter(|other| {
                        let other: Vec<String> = other.split(' ').map(str::to_owned).collect();
                        !other.starts_with(&new.typed) && !new.typed.starts_with(&other)
                    });
                    wanted.extend(others);
                }
                self.give_keys(new.command, &wanted, window, cx);
            }
            _ => {
                if key != "Backspace" || new.typed.pop().is_none() {
                    new.typed.push(key.to_owned());
                }
                options.new_keys = Some(new);
            }
        }
    }

    fn give_keys(&mut self, command: &Command, wanted: &[String], window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = self.setup.give_keys(command, wanted) {
            self.say(format!("Not saved: {error:#}"), cx);
        }
        self.follow_settings(window, cx);
    }

    /// The new filter: what it does, what it is about, and the text.
    fn filter_line(&self, options: &Options, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let (verdict, subject) = options.new_filter;
        let choices = |names: Vec<SharedString>, chosen: usize, choose: fn(&mut Options, usize)| {
            let choices = names.into_iter().enumerate().map(|(place, name)| {
                let choice = choice(name.clone(), place == chosen, theme).id(name);
                keeping_focus(choice).on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(Page::Options(options)) = &mut app.page {
                        choose(options, place);
                    }
                    cx.notify();
                }))
            });
            div().flex().flex_none().gap(px(4.0)).children(choices.collect::<Vec<_>>())
        };
        let verdicts = VERDICTS.iter().map(|(name, _)| capitalized(name)).collect();
        let subjects = SUBJECTS.iter().map(|(_, name)| (*name).into()).collect();
        let verdicts = choices(verdicts, verdict, |options, place| options.new_filter.0 = place);
        let subjects = choices(subjects, subject, |options, place| options.new_filter.1 = place);
        let text = field(theme).flex_1().min_w(px(160.0)).border_color(theme.current);
        let text = text.child(typed_text(self.input(), theme.size, theme.line_height));
        let line = div().flex().flex_wrap().items_center().gap(px(14.0)).child(verdicts).child(subjects).child(text);
        self.left_by_a_click(line, cx)
    }

    /// The keys of a command, or those that the viewer presses for it.
    fn key_control(
        &self,
        command: &'static Command,
        options: &Options,
        is_picked: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let row = div().flex().flex_wrap().items_center().justify_end().gap(px(6.0));
        let push = |sign: Icon, typed: &'static str, hint: &'static str, cx: &mut Context<Self>| {
            let push = small_push(sign, theme).hover(|push| push.text_color(theme.text));
            let push = push.id(SharedString::from(format!("{hint} {}", command.name())));
            let push = push.tooltip(hint::with_key(hint.into(), typed.to_owned()));
            push.on_click(cx.listener(move |app, _, window, cx| {
                cx.stop_propagation();
                match typed {
                    "Enter" | "Escape" => app.press_new_key(typed, window, cx),
                    _ => app.press_on_options(typed, window, cx),
                }
                cx.notify();
            }))
        };
        if let Some(new) = options.new_keys.as_ref().filter(|new| is_picked && new.command == command) {
            let losing = self.setup.keys.losing_to(&new.typed, command);
            let losing: Vec<String> = losing.iter().map(|command| command.does().to_string()).collect();
            let losing = (!new.typed.is_empty() && !losing.is_empty())
                .then(|| div().min_w_0().truncate().text_color(theme.alert).child(losing.join(", ")));
            let typed = field(theme).flex().items_center().gap(px(6.0)).min_w(px(96.0)).border_color(theme.current);
            let typed = if new.typed.is_empty() {
                typed.text_color(theme.faint).child("Press keys")
            } else {
                typed.children(new.typed.iter().map(|typed| key(typed.clone(), theme)))
            };
            let row = row.flex_nowrap().children(losing).child(typed);
            let save = (!new.typed.is_empty()).then(|| push(Icon::Save, "Enter", "Save", cx));
            return row.children(save).child(push(Icon::Close, "Escape", "Cancel", cx));
        }
        let keys: Vec<String> = self.setup.keys.keys_for(command).collect();
        let is_changed = keys != self.setup.usual_keys.keys_for(command).collect::<Vec<_>>();
        let has_keys = !keys.is_empty();
        let row = row.children(keys.into_iter().map(|typed| key(typed, theme)));
        if !is_picked {
            return row;
        }
        let reset = is_changed.then(|| push(Icon::Restore, "r", "Reset", cx));
        let remove = has_keys.then(|| push(Icon::Delete, "d", "Remove", cx));
        row.children(reset).children(remove).child(push(Icon::Add, "o", "Add", cx))
    }

    /// Goes to the next value of an option, or to the one before.
    fn step_option(&mut self, setting: &'static Setting, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let value = match setting.kind {
            Kind::Switch(_) => Value::Switch(!self.setup.settings.is_on(setting)),
            Kind::Amount(_, _, [least, most, step]) => {
                let amount = self.shown_amount(setting, cx) + if forward { step } else { -step };
                Value::Amount((amount / step).round().mul_add(step, 0.0).clamp(least, most))
            }
            _ if matches!(setting.kind, Kind::Choice(..)) || setting.path == PALETTE.path => {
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
            _ => return,
        };
        self.choose(setting, Some(value), window, cx);
    }

    /// The words that can be chosen for an option.
    pub(super) fn choices(&self, setting: &'static Setting) -> Vec<SharedString> {
        let (is_theme, is_layout) = (
            [&THEME, &NIGHT_THEME].iter().any(|theme| theme.path == setting.path),
            [&WIDE_LAYOUT, &TALL_LAYOUT, &VERY_WIDE_LAYOUT, &SMALL_LAYOUT].iter().any(|one| one.path == setting.path),
        );
        if setting.path == PALETTE.path {
            return [NONE].into_iter().chain(Scheme::names()).map(SharedString::from).collect();
        }
        let is_channels = [&ALWAYS, &ALERT_LIVE, &ALERT_GAME].iter().any(|one| one.path == setting.path);
        let fixed: Vec<SharedString> = match setting.kind {
            Kind::Choice(_, words) | Kind::Words(words) => words.iter().map(|word| (*word).into()).collect(),
            _ => Vec::new(),
        };
        let mut choices = fixed;
        if is_theme {
            choices.extend(self.setup.themes.iter().map(|(name, _)| name.clone()));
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
                format!("{} {unit}", self.shown_number(setting, cx)).trim_end().to_owned().into()
            }
            (Value::Amount(amount), _) => amount.to_string().into(),
            (Value::Text(text), Kind::Choice(..)) => capitalized(&text),
            (Value::Text(text), _) => text,
            (Value::Words(words), _) => words.join(", ").into(),
        }
    }

    /// The number that counts for an option as people write it, without its unit.
    fn shown_number(&self, setting: &Setting, cx: &gpui::App) -> String {
        ((self.shown_amount(setting, cx) * 10.0).round() / 10.0).to_string()
    }

    /// The number that counts for an option, which may come from the theme.
    fn shown_amount(&self, setting: &Setting, cx: &gpui::App) -> f64 {
        if self.setup.settings.chosen(setting).is_some() {
            return self.setup.settings.amount(setting);
        }
        let theme = cx.global::<Theme>();
        let from_theme = [
            (&TEXT_SIZE, f32::from(theme.size)),
            (&EMOTE_SIZE, f32::from(theme.emote)),
            (&ROW_GAP, f32::from(theme.gap)),
            (&BADGE_SIZE, f32::from(theme.badge)),
            (&CHAT_WIDTH, 340.0),
            (&CHAT_OPACITY, theme.over.a * 100.0),
        ];
        let found = from_theme.iter().find(|(known, _)| known.path == setting.path);
        found.map_or(self.setup.settings.amount(setting), |(_, amount)| f64::from(*amount))
    }

    /// Adds a rule for messages, which then counts at once.
    pub(super) fn add_filter(&mut self, line: &str, cx: &mut Context<Self>) {
        match self.setup.add_filter(line) {
            Ok(()) => self.say("Filter added", cx),
            Err(error) => self.refuse(format!("{error:#}"), cx),
        }
        self.judge_again(cx);
    }

    fn turn_options_to(&mut self, page: usize, cx: &mut Context<Self>) {
        if let Some(Page::Options(options)) = &mut self.page {
            options.turn_to(page, self.setup.filters.0.len());
            cx.notify();
        }
    }

    pub(super) fn options(&self, options: &Options, width: f32, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let is_narrow = width < NARROW;
        let rows = options.rows(self.setup.filters.0.len());
        let is_heading = |place: usize| rows.get(place).is_none_or(|row| matches!(row, Row::Heading(_)));
        let drawn = rows.iter().enumerate().map(|(place, row)| {
            let line = self.row(place, *row, options, theme, cx);
            if is_heading(place) {
                return line;
            }
            // One card for the rows between two headings.
            let (is_first, is_last) = (place == 0 || is_heading(place - 1), is_heading(place + 1));
            let part = div().w_full().max_w(px(COLUMN)).mx_auto().px(px(4.0)).py(px(3.0)).bg(theme.raised);
            let part = part.border_x_1().border_b_1().border_color(theme.edge);
            let part = if is_first { part.border_t_1().rounded_t(theme.radius) } else { part };
            let part = if is_last { part.rounded_b(theme.radius) } else { part };
            part.child(line).into_any_element()
        });
        let title = if options.wanted.is_empty() { options.title() } else { "Search" };
        let list = div()
            .id("options")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&options.scroll)
            .px(px(if is_narrow { 14.0 } else { 26.0 }))
            .pb(px(40.0))
            .children(drawn.collect::<Vec<_>>());
        let title = heading(title, 22.0, theme).w_full().max_w(px(COLUMN)).mx_auto();
        let title = div().flex_none().px(px(if is_narrow { 14.0 } else { 26.0 })).child(title);
        let body = div().flex_1().min_w_0().min_h_0().flex().flex_col();
        let body = body.child(title.pt(px(24.0)).pb(px(12.0)));
        let list = div().relative().flex_1().min_h_0().child(list).vertical_scrollbar(&options.scroll);
        let body = body.child(list);
        let file = (options.shows_all && width > WIDE).then(|| self.settings_file(options, &rows, theme, cx));
        let page = div().size_full().flex();
        if is_narrow {
            return page.flex_col().child(self.page_names_above(options, theme, cx)).child(body);
        }
        page.child(self.page_names(options, width, theme, cx)).child(body).children(file)
    }

    /// The names of the pages in a few lines.
    fn page_names_above(&self, options: &Options, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let names = PAGES.iter().enumerate().map(|(place, (name, _))| {
            let is_current = place == options.page && options.wanted.is_empty();
            let entry = choice(*name, is_current, theme).id(*name);
            entry.on_click(cx.listener(move |app, _, _, cx| app.turn_options_to(place, cx)))
        });
        div().flex_none().flex().flex_wrap().gap(px(4.0)).px(px(26.0)).pt(px(14.0)).children(names)
    }

    /// The names of the pages in a column, with the picture below.
    fn page_names(&self, options: &Options, width: f32, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let shelf_width = if width < 1000.0 { 200.0 } else { 224.0 };
        let entry = |id: &'static str| {
            let entry = div().id(id).flex().items_center().gap(px(10.0)).h(px(32.0));
            let entry = entry.mx(px(6.0)).px(px(12.0)).rounded(theme.radius);
            entry.cursor_pointer().hover(|entry| entry.bg(theme.picked))
        };
        let input = matches!(self.ask, Some(Ask::Option)).then(|| self.input());
        let is_asked = input.is_some();
        let search = search_field(input, &options.wanted, theme);
        let search = if is_asked { self.left_by_a_click(search, cx) } else { search };
        let names = PAGES.iter().enumerate().map(|(place, (page, _))| {
            let row = entry(page).on_click(cx.listener(move |app, _, _, cx| app.turn_options_to(place, cx)));
            let row = row.children(icon_of(page).map(|sign| icon(sign, px(16.0))));
            if place == options.page && options.wanted.is_empty() {
                row.bg(theme.picked).child(name(*page, theme))
            } else {
                row.child(*page)
            }
        });
        let search = search
            .id("search-options")
            .w_auto()
            .mx(px(12.0))
            .mb(px(12.0))
            .on_click(cx.listener(|app, _, window, cx| app.press_on_options("/", window, cx)));
        let advanced = entry("advanced")
            .mt(px(14.0))
            .child(icon(Icon::Advanced, px(16.0)))
            .child("Advanced")
            .child(key("a", theme))
            .child(div().flex_1())
            .child(switch(options.shows_all, theme))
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
            self.watched_picture(area.bg(black()), theme, cx)
        });
        let shelf = div().flex_none().w(px(shelf_width)).h_full().flex().flex_col().bg(theme.shelf);
        shelf.child(names).children(picture)
    }

    /// The file as the choices make it, with the line of the option under the cursor.
    fn settings_file(&self, options: &Options, rows: &[Row], theme: &Theme, cx: &gpui::App) -> Div {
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
            let line = if settings.chosen(setting).is_some() { line } else { line.text_color(theme.faint) };
            if is_picked(setting) { line.bg(theme.picked) } else { line }
        });
        let file = div().flex_none().w(px(340.0)).h_full().overflow_hidden().bg(theme.shelf).pt(px(26.0));
        let title = div().px(px(18.0)).pb(px(12.0)).text_color(theme.dim).child("settings.kdl");
        let file = file.font(theme.code_font.clone()).text_size(px(12.0)).line_height(px(19.0));
        file.child(title).children(lines.collect::<Vec<_>>())
    }

    fn row(&self, place: usize, row: Row, options: &Options, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let is_picked = place == options.row;
        let text = |text: &str| div().child(SharedString::from(text.to_owned()));
        let push = |text: &'static str, is_main: bool| choice(text, is_main, theme);
        let path = |path: String| div().min_w_0().truncate().text_color(theme.dim).child(path);
        let (title, control) = match row {
            Row::Heading(title) => {
                let heading = heading(title, 13.0, theme).w_full().max_w(px(COLUMN)).mx_auto().pt(px(22.0)).pb(px(8.0));
                return heading.text_color(theme.dim).into_any_element();
            }
            Row::Setting(setting) => (text(setting.name), self.control(setting, theme, cx)),
            Row::Key(command) => {
                (div().child(command.does()), self.key_control(command, options, is_picked, theme, cx))
            }
            Row::Filter(place) => {
                let filter = &self.setup.filters.0[place];
                let counts = self.tabs.iter().map(|tab| tab.room.read(cx).count_of(filter, &tab.name, self.own_name()));
                let count: usize = counts.sum();
                let verdict = div().w(px(76.0)).flex_none().text_color(theme.dim).child(capitalized(filter.verdict()));
                let title = div().flex().child(verdict).child(div().min_w_0().child(filter.in_words()));
                let delete = small_push(Icon::Delete, theme).hover(|push| push.text_color(theme.text));
                let delete = delete.id(("delete-filter", place));
                let delete = delete.on_click(cx.listener(move |app, _, window, cx| {
                    cx.stop_propagation();
                    app.delete_filter(place, window, cx);
                }));
                let count = format!("{count} {}", if count == 1 { "match" } else { "matches" });
                let count = div().text_color(theme.dim).child(count);
                (title, div().flex().items_center().gap(px(14.0)).child(count).child(delete))
            }
            Row::AddFilter if matches!(self.ask, Some(Ask::Filter)) => (self.filter_line(options, theme, cx), div()),
            Row::AddFilter => {
                let title = div().flex().items_center().gap(px(8.0)).text_color(theme.dim);
                (title.child(icon(Icon::Add, px(15.0))).child("Add filter"), key("o", theme))
            }
            Row::Account => match &self.account {
                Some(account) => {
                    let info = self.info_of(&account.login);
                    let title = div().flex().items_center().gap(px(12.0));
                    let title = title.child(face(info, &account.login, px(32.0), theme, cx));
                    (title.child(name(account.login.clone(), theme)), push("Sign out", false))
                }
                None => (text("Twitch"), push("Sign in", true)),
            },
            Row::WebsiteToken => {
                let is_asked = matches!(self.ask, Some(Ask::WebsiteToken));
                let state = if self.memory.now.has_website_token { "Saved" } else { "None" };
                let line = field(theme).child(if is_asked { self.text(theme, cx).w(px(220.0)) } else { text(state) });
                (text("Website token"), line)
            }
            Row::File(title, file) => (text(title), path(self.setup.folder.join(file).display().to_string())),
            Row::Log => (text("Log"), path(log_path().display().to_string())),
            Row::WriteExamples => (text("Layouts, themes and filters"), push("Write examples", false)),
        };
        let is_large = matches!(row, Row::Setting(setting) if is_drawn(setting));
        let mut frame = div()
            .id(("row", place))
            .w_full()
            .min_h(px(38.0))
            .px(px(12.0))
            .py(px(7.0))
            .rounded(theme.radius)
            .flex()
            .gap_x(px(24.0))
            .gap_y(px(8.0))
            .on_click(cx.listener(move |app, _, window, cx| {
                if let Some(Page::Options(options)) = &mut app.page {
                    options.row = place;
                    options.new_keys = None;
                }
                let has_controls =
                    matches!(row, Row::Setting(Setting { kind: Kind::Choice(..) | Kind::Amount(..), .. }));
                if !has_controls && app.ask.is_none() {
                    app.use_row(Some(row), window, cx);
                }
                cx.notify();
            }));
        frame = if is_large {
            // The page about themes starts with them, under the same name.
            let is_named = !matches!(row, Row::Setting(setting) if setting.path == THEME.path);
            frame.flex_col().children(is_named.then_some(title)).child(control)
        } else {
            let title = title.flex_1().min_w(px(120.0));
            frame.items_center().child(title).child(control.max_w(relative(0.66)))
        };
        if is_picked {
            frame = frame.bg(theme.picked);
        }
        if !matches!(row, Row::Setting(Setting { kind: Kind::Choice(..) | Kind::Amount(..), .. })) {
            frame = frame.cursor_pointer();
        }
        frame.into_any_element()
    }

    /// What shows and changes the value of an option.
    fn control(&self, setting: &'static Setting, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let button = |text: SharedString, is_chosen: bool, value: Value| {
            let id = SharedString::from(format!("{} {text}", setting.path));
            choice(text, is_chosen, theme).id(id).on_click(cx.listener(move |app, _, window, cx| {
                cx.stop_propagation();
                app.choose(setting, Some(value.clone()), window, cx);
            }))
        };
        let row = div().flex().flex_wrap().items_center().gap(px(4.0)).justify_end();
        let settings = &self.setup.settings;
        match setting.kind {
            Kind::Switch(_) => row.child(switch(settings.is_on(setting), theme)),
            Kind::Choice(..) if setting.path == THEME.path => self.theme_cards(theme, cx),
            Kind::Choice(..) if is_drawn(setting) => self.plans(setting, theme, cx),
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
                    let is_channel = !matches!(setting.kind, Kind::Words(known) if known.contains(&choice.as_ref()));
                    let shown = if is_channel { self.display_name(&choice) } else { choice };
                    button(shown, is_chosen, Value::Words(words))
                });
                let row = row.children(choices.collect::<Vec<_>>());
                if self.asks_for(setting) {
                    row.child(field(theme).child(self.text(theme, cx).w(px(220.0))))
                } else {
                    row
                }
            }
            Kind::Amount(_, unit, range) => {
                let amount = self.shown_amount(setting, cx);
                let share = (amount - range[0]) / (range[1] - range[0]);
                let area = Area::default();
                let slide = move |position: Pixels, area: &Area| {
                    let [least, most, step] = range;
                    let wanted = least + f64::from(share_along(position, area)) * (most - least);
                    ((wanted / step).round() * step).clamp(least, most)
                };
                let (pressed, moved) = (area.clone(), area.clone());
                let line = slider(share as f32, theme.current, theme.faint, &area)
                    .id(setting.path)
                    .w(px(130.0))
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
                // Along a longer range, a pixel would be too much.
                let line = (range[1] <= MOST_ON_A_LINE).then_some(line);
                let number = field(theme).w(px(76.0)).flex().justify_end().cursor_text();
                let number = match self.asks_for(setting) {
                    true => number.border_color(theme.current).child(self.text(theme, cx)),
                    false => number.child(self.shown_number(setting, cx)),
                };
                let number = number.id(SharedString::from(format!("{} number", setting.path)));
                let number = number.on_click(cx.listener(move |app, _, window, cx| {
                    cx.stop_propagation();
                    app.use_row(Some(Row::Setting(setting)), window, cx);
                }));
                let unit = div().w(px(26.0)).text_color(theme.dim).child(unit);
                row.flex_none().flex_nowrap().gap(px(12.0)).children(line).child(number).child(unit)
            }
            Kind::Text(_) if self.asks_for(setting) => row.child(field(theme).child(self.text(theme, cx).w(px(220.0)))),
            Kind::Text(_) => {
                let text = Some(settings.text(setting)).filter(|text| !text.is_empty());
                let is_word =
                    settings.chosen(setting).is_none() && !text.as_ref().is_some_and(|text| text.contains('/'));
                let text = if is_word { text.map(|text| capitalized(&text)) } else { text };
                row.min_w_0().child(field(theme).truncate().child(text.unwrap_or_else(|| "None".into())))
            }
        }
    }

    fn asks_for(&self, setting: &Setting) -> bool {
        matches!(&self.ask, Some(Ask::Setting(asked)) if asked.path == setting.path)
    }

    /// The themes, each one drawn as itself.
    fn theme_cards(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let now = self.setup.settings.text(&THEME);
        let cards = self.setup.themes.iter().map(|(title, card)| {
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
                .rounded(theme.radius)
                .bg(if now == chosen { theme.current } else { theme.edge.opacity(0.0) })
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
                        .border_color(theme.faint)
                        .rounded(card.radius)
                        .child(title.mb(px(5.0)))
                        .children(lines)
                        .child(div().flex().gap(px(5.0)).mt(px(8.0)).children(colors)),
                )
                .on_click(cx.listener(move |app, _, window, cx| {
                    cx.stop_propagation();
                    app.choose(&THEME, Some(Value::Text(chosen.clone())), window, cx);
                }))
        });
        div().flex().flex_wrap().gap(px(5.0)).children(cards.collect::<Vec<_>>())
    }

    /// The layouts, drawn for a window of the shape that the option is about.
    fn plans(&self, setting: &'static Setting, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let shape =
            SHAPES.iter().find(|(known, _)| known.path == setting.path).map_or((16.0, 9.0), |(_, shape)| *shape);
        let now = self.setup.settings.text(setting);
        let plans = self.choices(setting).into_iter().map(|chosen| {
            // Windows of other shapes can have the layout of wide ones.
            let named = if chosen == "the same" { self.setup.settings.text(&WIDE_LAYOUT) } else { chosen.clone() };
            let layout = self.setup.layouts.iter().find(|(name, _)| *name == named).map(|(_, layout)| layout);
            let is_chosen = now == chosen;
            let drawing = match layout {
                Some(layout) => plan(layout, shape, theme),
                None => div().w(px(84.0)).h(px(PLAN)).bg(theme.void),
            };
            let frame = div().p(px(2.0)).bg(if is_chosen { theme.current } else { theme.edge }).child(drawing);
            let title = capitalized(&chosen);
            let title = if is_chosen { name(title, theme) } else { div().text_color(theme.dim).child(title) };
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

    pub(super) fn delete_filter(&mut self, place: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = self.setup.remove_filter(place) {
            self.refuse(format!("{error:#}"), cx);
        }
        self.follow_settings(window, cx);
    }
}

/// Whether the choices for an option are pictures.
fn is_drawn(setting: &Setting) -> bool {
    setting.path == THEME.path || SHAPES.iter().any(|(shape, _)| shape.path == setting.path)
}

fn title_of(theme: &str) -> SharedString {
    format!("theme {theme}").into()
}

/// A small drawing of a layout in a window of this shape.
fn plan(layout: &Layout, (width, height): (f32, f32), theme: &Theme) -> Div {
    let scale = PLAN / height;
    let placed = arrange(layout.panes(height > width, false), size(width, height), &theme.measures());
    let panes = placed.iter().filter(|placed| !placed.place.is_brief).filter_map(|placed| {
        let color = match placed.place.pane {
            Pane::Picture | Pane::Wall | Pane::Second => theme.plan_picture,
            Pane::Chat(_) | Pane::Mentions => theme.plan_chat,
            Pane::Tabs | Pane::Channels | Pane::Stills => theme.plan_channels,
            _ => return None,
        };
        let area = placed.area;
        let pane = div().absolute().left(px(area.origin.x * scale)).top(px(area.origin.y * scale)).bg(color);
        let gap = 1.0;
        let pane =
            pane.w(px((area.size.width * scale - gap).max(1.0))).h(px((area.size.height * scale - gap).max(1.0)));
        Some(pane)
    });
    let drawing = div().relative().w(px(width * scale)).h(px(PLAN)).overflow_hidden().bg(theme.void);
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
    fn the_pages_turn_as_they_are_listed() {
        let mut options = Options::default();
        assert!(options.turn("J", 0));
        assert_eq!(options.page, 1);
        assert!(options.turn("K", 0) && options.turn("K", 0));
        assert_eq!(options.page, PAGES.len() - 1);
        assert!(!options.turn("L", 0) && !options.turn("H", 0));
    }

    #[test]
    fn rare_options_show_only_on_demand() {
        let mut options = Options::default();
        options.turn_to(PAGES.iter().position(|(name, _)| *name == "Keybindings").expect("a page"), 0);
        let few = options.rows(0).len();
        options.shows_all = true;
        assert!(options.rows(0).len() > few);
    }
}
