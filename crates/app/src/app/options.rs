//! The page with all options.

use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, Window, div, px, relative,
};

use super::{App, Ask, Page};
use crate::look::Look;
use crate::settings::{
    ALERT_GAME, ALERT_LIVE, ALWAYS, CHAT_OPACITY, CHAT_WIDTH, EMOTE_SIZE, Kind, LOOK, NIGHT_LOOK, PAGES, ROW_GAP,
    SMALL_LAYOUT, Setting, TALL_LAYOUT, TEXT_SIZE, VERY_WIDE_LAYOUT, Value, WIDE_LAYOUT,
};
use crate::setup::log_path;

/// The width below which the names of the pages go above the options.
const NARROW: f32 = 800.0;

/// Where the viewer is on the page with all options.
#[derive(Default)]
pub struct Options {
    /// The page, by its place in the list.
    page: usize,
    /// The row with the cursor.
    row: usize,
    /// Whether options show that most people never need.
    shows_all: bool,
    scroll: gpui::ScrollHandle,
}

/// Something on the page.
#[derive(Clone, Copy)]
enum Row {
    Heading(&'static str),
    Setting(&'static Setting),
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

impl Options {
    fn title(&self) -> &'static str {
        PAGES[self.page].0
    }

    fn rows(&self, filters: usize) -> Vec<Row> {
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
                options.row = options.row.min(options.rows(filters).len() - 1);
            }
            "h" | "Left" | "l" | "Right" => {
                if let Some(Row::Setting(setting)) = row {
                    self.step_option(setting, matches!(key, "l" | "Right"), window, cx);
                }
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
                    Ok(()) => format!("They are in {}", self.setup.folder.display()),
                    Err(error) => format!("{error:#}"),
                };
                self.say(note, cx);
            }
            Some(Row::Filter(_) | Row::Heading(_)) | None => {}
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
            (&CHAT_WIDTH, 340.0),
            (&CHAT_OPACITY, look.over.a * 100.0),
        ];
        let found = from_look.iter().find(|(known, _)| known.path == setting.path);
        found.map_or(self.setup.settings.amount(setting), |(_, amount)| f64::from(*amount))
    }

    /// Adds a rule for messages, which then counts at once.
    pub(super) fn add_filter(&mut self, line: &str, cx: &mut Context<Self>) {
        match self.setup.add_filter(line) {
            Ok(()) => {
                let rule = self.setup.filters.0.last().map(crate::filter::Filter::in_words);
                self.say(rule.unwrap_or_default(), cx);
            }
            Err(error) => self.say(format!("{error:#}"), cx),
        }
        self.judge_again(cx);
    }

    pub(super) fn options(&self, options: &Options, look: &Look, cx: &mut Context<Self>) -> Div {
        let is_narrow = self.size.width < px(NARROW);
        let filters = self.setup.filters.0.len();
        let names = PAGES.iter().enumerate().map(|(place, (name, _))| {
            let row = div().id(*name).px_3().py_1().cursor_pointer().child(*name).on_click(cx.listener(
                move |app, _, _, cx| {
                    if let Some(Page::Options(options)) = &mut app.page {
                        options.turn_to(place, app.setup.filters.0.len());
                        cx.notify();
                    }
                },
            ));
            if place == options.page { row.bg(look.picked).font(look.name_font.clone()) } else { row }
        });
        let names = div().flex_none().children(names.collect::<Vec<_>>());
        let names = if is_narrow {
            names.flex().flex_wrap().border_b_1().border_color(look.line)
        } else {
            names.w(px(150.0)).py_2().border_r_1().border_color(look.line)
        };
        let rows = options.rows(filters);
        let drawn: Vec<AnyElement> =
            rows.iter().enumerate().map(|(place, row)| self.row(place, *row, options, look, cx)).collect();
        let list = div()
            .id("options")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&options.scroll)
            .px_3()
            .py_2()
            .children(drawn);
        let hint =
            "j k moves, h l changes, Enter writes, r is as usual again, a shows all options, Tab is the next page";
        let hint =
            div().flex_none().px_3().py_2().border_t_1().border_color(look.line).text_color(look.dim).child(hint);
        let body = div().flex_1().min_w_0().min_h_0().flex().flex_col().child(list).child(hint);
        let page = self.page(look).p_0().gap_0().w_full().h_full().max_w(px(980.0)).max_h(px(760.0)).child(names);
        if is_narrow { page.child(body) } else { page.flex_row().child(body) }
    }

    fn row(&self, place: usize, row: Row, options: &Options, look: &Look, cx: &mut Context<Self>) -> AnyElement {
        let (name, about, control): (SharedString, SharedString, Option<Div>) = match row {
            Row::Heading(name) => {
                let heading = div().pt_4().pb_1().px_2().font(look.name_font.clone()).text_color(look.dim).child(name);
                return heading.into_any_element();
            }
            Row::Setting(setting) => {
                (setting.name.into(), setting.about.into(), Some(self.control(setting, look, cx)))
            }
            Row::Filter(place) => {
                let rule = self.setup.filters.0[place].in_words();
                let filter = &self.setup.filters.0[place];
                let counts = self.tabs.iter().map(|tab| tab.room.read(cx).count_of(filter, &tab.name, self.own_name()));
                let found: usize = counts.sum();
                (rule.into(), format!("{found} messages on hand. d deletes the rule").into(), None)
            }
            Row::AddFilter => (
                "Add a rule".into(),
                "Such as hide word \"spoiler\", or mention pattern \"race \\\\d+\" in=\"nightferry\". K on a message opens the card of its chatter, and h or x there adds one.".into(),
                None,
            ),
            Row::Account => match &self.account {
                Some(account) => (
                    format!("Signed in as {}", account.login).into(),
                    "The app may read chat, write as you, and see who you follow and which emotes you own. Enter signs out.".into(),
                    None,
                ),
                None => (
                    "Sign in to Twitch".into(),
                    "To write, to see who you follow, and to use your own emotes. Everything else works without.".into(),
                    None,
                ),
            },
            Row::WebsiteToken => (
                if self.memory.now.has_website_token { "The keyring holds a website token" } else { "Website token" }.into(),
                "Adds 1440p, and no ads where you subscribe. It is the cookie auth-token of your browser and opens your whole Twitch account, so the app keeps it in the system keyring.".into(),
                None,
            ),
            Row::File(name, file) => (name.into(), self.setup.folder.join(file).display().to_string().into(), None),
            Row::Log => ("Log".into(), log_path().display().to_string().into(), None),
            Row::WriteExamples => (
                "Put the layouts, looks and rules that ship there".into(),
                "To change them. What is there already stays.".into(),
                None,
            ),
        };
        let is_picked = place == options.row;
        let mut texts = div().flex_1().min_w_0().child(name);
        if !about.is_empty() {
            texts = texts.child(div().text_size(look.size * 0.9).text_color(look.dim).child(about));
        }
        if let Row::Setting(setting) = row
            && options.shows_all
            && is_picked
        {
            let line = setting.line(&self.setup.settings.value(setting));
            texts = texts.child(div().text_size(look.size * 0.9).text_color(look.faint).child(line));
        }
        let mut frame = div()
            .id(("row", place))
            .w_full()
            .px_2()
            .py_2()
            .flex()
            .flex_wrap()
            .gap_3()
            .items_center()
            .child(texts.min_w(relative(0.4)))
            .children(control)
            .on_click(cx.listener(move |app, event: &gpui::ClickEvent, window, cx| {
                if let Some(Page::Options(options)) = &mut app.page {
                    options.row = place;
                }
                let writes = matches!(row, Row::Setting(setting) if matches!(setting.kind, Kind::Text(_)));
                if !matches!(row, Row::Setting(_) | Row::Filter(_)) || writes || event.click_count() == 2 {
                    app.use_row(Some(row), window, cx);
                }
                cx.notify();
            }));
        if is_picked {
            frame = frame.bg(look.picked);
        }
        frame.into_any_element()
    }

    /// What shows and changes the value of an option.
    fn control(&self, setting: &'static Setting, look: &Look, cx: &mut Context<Self>) -> Div {
        let button = |text: SharedString, is_chosen: bool, value: Value| {
            let id = SharedString::from(format!("{} {text}", setting.path));
            let button = div().id(id).px_2().cursor_pointer().border_1().border_color(look.line).child(text).on_click(
                cx.listener(move |app, _, window, cx| {
                    cx.stop_propagation();
                    app.choose(setting, Some(value.clone()), window, cx);
                }),
            );
            if is_chosen { button.bg(look.current).text_color(look.panel) } else { button }
        };
        let row = div().flex().flex_wrap().gap_1().justify_end().max_w(relative(0.6));
        let settings = &self.setup.settings;
        match setting.kind {
            Kind::Switch(_) => {
                let is_on = settings.is_on(setting);
                row.child(button("on".into(), is_on, Value::Switch(true))).child(button(
                    "off".into(),
                    !is_on,
                    Value::Switch(false),
                ))
            }
            Kind::Choice(..) => {
                let now = settings.text(setting);
                let choices = self.choices(setting).into_iter();
                row.children(choices.map(|choice| button(choice.clone(), choice == now, Value::Text(choice))))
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
                row.children(choices.collect::<Vec<_>>())
            }
            Kind::Amount(_, unit, [least, most, step]) => {
                let amount = self.shown_amount(setting, cx);
                let step_to = |by: f64| Value::Amount((amount + by).clamp(least, most));
                let shown = format!("{} {unit}", (amount * 10.0).round() / 10.0);
                row.items_center()
                    .child(button("−".into(), false, step_to(-step)))
                    .child(div().min_w(px(86.0)).text_center().child(shown))
                    .child(button("+".into(), false, step_to(step)))
            }
            Kind::Text(_) => {
                let text = Some(settings.text(setting)).filter(|text| !text.is_empty());
                let text = text.unwrap_or_else(|| "none yet".into());
                row.child(div().px_2().border_1().border_color(look.line).child(text))
            }
        }
    }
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
