//! Boxes with a list: channels to go to, commands, the keys that can follow, and all keys.

use std::ops::Range;

use gpui::{
    Context, Div, FontWeight, HighlightStyle, InteractiveElement, IntoElement, ParentElement, Pixels, SharedString,
    Size, Stateful, StatefulInteractiveElement, Styled, StyledText, black, div, px, relative,
};

use super::App;
use super::command_line::Offer;
use super::elements::{
    capitalized, category, face, fact, heading, key, name, over_window, raised, tip, tips, typed_text, viewers,
};
use super::panes::{keeping_focus, screen};
use crate::icons::{Icon, icon};
use crate::info::{Info, duration};
use crate::keys::{Command, GROUPS};
use crate::layout::arrangement::ASPECT;
use crate::scheme::Scheme;
use crate::settings::{self, PALETTE};
use crate::theme::Theme;

/// How many rows a list to choose from has at most.
const MOST: usize = 10;

/// The size of a window below which the picker has no preview.
const ROOMY: Size<f32> = Size { width: 800.0, height: 480.0 };

/// The width of a window below which the keys in the help leave more room for what they do.
const NARROW: f32 = 480.0;

impl App {
    /// How many rows fit into the window when everything else takes `rest` of its height.
    fn rows_that_fit(&self, row: Pixels, rest: Pixels) -> usize {
        ((self.size.height - rest) / row).max(1.0) as usize
    }

    pub(super) fn picker(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let found = self.matching_channels(cx);
        let picked = self.picked.min(found.len().saturating_sub(1));
        let is_open = |name: &str| self.tabs.iter().any(|tab| tab.name == name);
        let is_known = |name: &str| is_open(name) || self.info_of(name).is_some();
        let known = self.tabs.len() + self.followed.iter().filter(|(login, _)| !is_open(login)).count();
        let fitting = found.iter().filter(|name| is_known(name)).count();
        let count =
            div().flex_none().text_size(theme.size).text_color(theme.dim).child(format!("{fitting} of {known}"));
        let field = div()
            .flex()
            .items_center()
            .px(theme.scaled(18.0))
            .py(theme.scaled(11.0))
            .text_size(theme.size + theme.scaled(5.0))
            .line_height(theme.scaled(26.0))
            .border_b_1()
            .border_color(theme.edge)
            .gap(theme.scaled(12.0))
            .child(div().text_color(theme.dim).child(icon(Icon::Search, theme.scaled(18.0))))
            .child(typed_text(self.input(), theme.size + theme.scaled(5.0), theme.scaled(26.0)))
            .child(count);
        let is_small = self.size.width < theme.scaled(ROOMY.width) || self.size.height < theme.scaled(ROOMY.height);
        let (above, row) = (self.size.height * if is_small { 0.04 } else { 0.13 }, theme.scaled(36.0));
        let most = self.rows_that_fit(row, above + theme.scaled(150.0)).min(MOST);
        let first = (picked + 1).saturating_sub(most);
        let rows: Vec<_> = found
            .iter()
            .enumerate()
            .skip(first)
            .take(most)
            .map(|(place, channel)| self.picker_row(place, channel, place == picked, theme, cx).h(row))
            .collect();
        let list = div().flex_1().min_w_0().p(theme.scaled(6.0)).min_h(row * most.min(6) as f32).children(rows);
        let preview = found.get(picked).filter(|_| !is_small).map(|channel| self.preview(channel, theme, cx));
        let keys = [("Enter", "Go"), ("Ctrl-s", "Beside"), ("Ctrl-t", "In the background"), ("Ctrl-x", "Close")];
        let footer = tips(keys.map(|(name, does)| tip(name, does, theme).into_any_element()), theme);
        let picker = raised(theme)
            .w(relative(0.94))
            .max_w(theme.scaled(940.0))
            .child(field)
            .child(div().flex().child(list).children(preview))
            .child(footer);
        let picker =
            picker.on_mouse_down_out(cx.listener(|app, _, window, cx| app.enter(super::Mode::Normal, window, cx)));
        over_window().pt(above).flex().justify_center().items_start().child(picker)
    }

    fn picker_row(
        &self,
        place: usize,
        channel: &SharedString,
        is_picked: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let typed = self.input().read(cx).value().trim().to_lowercase();
        let with_typed = |name: SharedString| {
            let style = HighlightStyle { font_weight: Some(FontWeight::BOLD), ..theme.alert.into() };
            let letters = typed_letters(&name, &typed);
            StyledText::new(name).with_highlights(letters.into_iter().map(|place| (place, style)))
        };
        let index = self.tabs.iter().position(|tab| tab.name == *channel);
        let login = index.map_or(channel, |index| self.tabs[index].channel_name());
        let info = self.info_of(channel);
        let is_live = info.is_some_and(|info| info.since.is_some());
        let what = match info {
            Some(info) if is_live => info.category.clone(),
            Some(_) => "Offline".into(),
            None => SharedString::default(),
        };
        let title = match (info, index) {
            (Some(info), _) => with_typed(info.name.clone()),
            (None, Some(index)) => with_typed(self.tabs[index].title()),
            (None, None) => StyledText::new(format!("Open twitch.tv/{channel}")),
        };
        let viewers = info.filter(|_| is_live).map(|info| viewers(info.viewers, theme));
        let sign = if info.is_none() && index.is_none() {
            let sign = icon(Icon::Add, theme.scaled(16.0));
            div()
                .flex_none()
                .size(theme.scaled(24.0))
                .flex()
                .items_center()
                .justify_center()
                .child(sign)
                .into_any_element()
        } else {
            face(self.info_of(login), login, theme.scaled(24.0), theme, cx).into_any_element()
        };
        let digits = self.tabs.len().to_string().len();
        let number = div().flex_none().w(theme.scaled(2.0 + 8.0 * digits as f32)).text_color(theme.faint);
        let number = number.children(index.map(|index| (index + 1).to_string()));
        let chosen = channel.clone();
        let row = div()
            .id(("picker", place))
            .flex()
            .items_center()
            .gap(theme.scaled(10.0))
            .px(theme.scaled(12.0))
            .rounded(theme.radius)
            .cursor_pointer()
            .hover(|row| row.bg(theme.picked))
            .child(sign)
            .child(number)
            .child(name(title, theme).min_w_0().truncate())
            .children(index.map(|index| self.marks(index, theme)).unwrap_or_default())
            .child(div().flex_1().min_w_0().truncate().text_right().text_color(theme.dim).child(what))
            .child(
                div()
                    .flex_none()
                    .min_w(theme.scaled(58.0))
                    .flex()
                    .justify_end()
                    .children(viewers)
                    .debug_selector(|| "end of a row".to_owned()),
            )
            .on_click(cx.listener(move |app, _, window, cx| {
                app.enter(super::Mode::Normal, window, cx);
                app.go_to(&chosen, window, cx);
            }));
        if is_picked { row.bg(theme.picked) } else { row }
    }

    /// The picture of a channel before the viewer goes there, and what is on.
    fn preview(&self, channel: &SharedString, theme: &Theme, cx: &gpui::App) -> Div {
        let tab = self.tabs.iter().find(|tab| tab.name == *channel);
        let info = self.info_of(channel);
        let picture = div().relative().w_full().aspect_ratio(ASPECT).bg(black()).overflow_hidden();
        let picture = match tab.and_then(|tab| tab.picture.clone()) {
            Some(shown) => picture.child(screen(Some(shown)).size_full()),
            None => picture
                .flex()
                .items_center()
                .justify_center()
                .bg(theme.void)
                .children(info.map(|info| face(Some(info), channel, theme.scaled(96.0), theme, cx))),
        };
        let about = info.filter(|info| info.since.is_some()).map(|info: &Info| {
            let uptime = info.uptime().map(|uptime| fact(Icon::Uptime, duration(uptime), theme));
            let category = (!info.category.is_empty()).then(|| category(info.category.clone(), theme));
            let facts = div().flex().gap(theme.scaled(16.0)).overflow_hidden().text_color(theme.dim);
            let facts = facts
                .children(category)
                .child(viewers(info.viewers, theme).debug_selector(|| "viewers".to_owned()))
                .children(uptime);
            div().child(self.stream_title(&info.title, cx).mt(theme.scaled(8.0)).mb(theme.scaled(4.0))).child(facts)
        });
        div()
            .flex_none()
            .w(theme.scaled(420.0))
            .p(theme.scaled(12.0))
            .pl(theme.scaled(6.0))
            .child(picture)
            .children(about)
    }

    /// What Twitch says about a channel, if the app has asked about it.
    pub(super) fn info_of(&self, name: &str) -> Option<&Info> {
        let followed = || self.followed.iter().find(|(login, _)| login == name).map(|(_, info)| info);
        self.known.get(name).or_else(followed)
    }

    /// The name of a channel as it writes it.
    pub(super) fn display_name(&self, name: &str) -> SharedString {
        self.info_of(name).map_or_else(|| name.to_owned().into(), |info| info.name.clone())
    }

    /// The line for a command, below the commands and options that fit it.
    pub(super) fn command_box(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let offers = self.offers(&self.input().read(cx).value());
        let picked = self.picked.min(offers.len().saturating_sub(1));
        let (below, row) = (theme.status_height + theme.scaled(8.0), theme.scaled(24.0));
        let most = self.rows_that_fit(row, below + theme.scaled(46.0)).min(MOST);
        let first = (picked + 1).saturating_sub(most);
        let line = || div().flex().items_center().h(row).px(theme.scaled(6.0)).font(theme.code_font.clone());
        let sign = || div().flex_none().child(":");
        let rows =
            offers.into_iter().enumerate().skip(first).take(most).map(|(place, Offer { label, line: whole })| {
                // Values have the name of their option before them.
                let is_name = whole.trim_end() == label.as_ref();
                let setting = settings::all().find(|setting| is_name && label.as_ref() == setting.path);
                let value = setting.map(|setting| {
                    let value = div()
                        .ml(theme.scaled(16.0))
                        .max_w(relative(0.5))
                        .truncate()
                        .text_color(theme.dim)
                        .font(theme.font.clone());
                    value.child(self.value_in_words(setting, cx))
                });
                let scheme =
                    whole.strip_prefix(PALETTE.path).filter(|_| !is_name).and_then(|_| Scheme::open(&label).ok());
                let swatches = scheme.map(|Scheme(colors)| {
                    let shown = [0, 5, 8, 10, 11, 13, 14]
                        .map(|place| div().w(theme.scaled(16.0)).h(theme.scaled(14.0)).bg(colors[place]));
                    div().flex_none().flex().border_1().border_color(theme.edge).children(shown)
                });
                let does = Command::named(&label).filter(|_| is_name);
                let keys = does.and_then(|command| self.setup.keys.key_for(&command));
                let label = div().flex_1().min_w_0().truncate().child(label);
                let row = line()
                    .rounded(theme.radius)
                    .child(sign().invisible())
                    .child(label)
                    .children(value)
                    .children(swatches);
                let row = row.children(keys.map(|keys| key(keys, theme)));
                let row = if place == picked { row.bg(theme.picked) } else { row.hover(|row| row.bg(theme.key)) };
                keeping_focus(row.id(("command", place)))
                    .on_click(cx.listener(move |app, _, window, cx| app.use_command_line(Some(place), window, cx)))
            });
        let rows = div().p(px(3.0)).children(rows.collect::<Vec<_>>());
        let typed = typed_text(self.input(), theme.size, theme.line_height);
        let typed = line().h(theme.scaled(28.0)).mx(px(3.0)).child(sign().text_color(theme.dim)).child(typed);
        let command = raised(theme).w(theme.scaled(520.0)).max_w(self.size.width - theme.scaled(16.0)).child(rows);
        let command = command.child(div().border_t_1().border_color(theme.edge).child(typed));
        let command = command.on_mouse_down_out(cx.listener(|app, _, window, cx| app.leave_text(window, cx)));
        div().absolute().left(theme.scaled(8.0)).bottom(below).child(command)
    }

    /// The keys that can follow the ones that were typed.
    pub(super) fn key_menu(&self, theme: &Theme) -> Option<Div> {
        let keys = self.menu();
        if keys.is_empty() {
            return None;
        }
        let longest = keys.iter().map(|(typed, _)| typed.chars().count()).max().unwrap_or(1);
        let row = |(typed, command): &(String, Command)| {
            let typed = div().w(theme.scaled(8.0 * longest as f32 + 12.0)).flex_none().flex().child(key(typed, theme));
            let row = div().flex().items_center().gap(theme.scaled(14.0)).h(theme.scaled(24.0));
            row.child(typed).child(command.does())
        };
        let below = theme.status_height + theme.scaled(14.0);
        let most = self.rows_that_fit(theme.scaled(24.0), below + theme.scaled(76.0));
        let columns = keys.chunks(most).map(|keys| div().children(keys.iter().map(row)));
        let title = div()
            .mb(theme.scaled(6.0))
            .font(theme.code_font.clone())
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.alert)
            .child(self.typed.join(" "));
        let columns = div().flex().gap(theme.scaled(28.0)).children(columns);
        let menu = raised(theme)
            .pt(theme.scaled(14.0))
            .pb(theme.scaled(16.0))
            .pl(theme.scaled(18.0))
            .pr(theme.scaled(22.0))
            .child(title)
            .child(columns);
        Some(menu.absolute().right(theme.scaled(14.0)).bottom(below))
    }

    /// All keys, in groups.
    pub(super) fn help(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let is_narrow = self.size.width < theme.scaled(NARROW);
        let group = |title: &'static str, commands: &'static [Command]| {
            let rows = commands.iter().filter_map(|command| {
                let keys: Vec<String> = self.setup.keys.keys_for(command).take(2).collect();
                if keys.is_empty() {
                    return None;
                }
                let keys = keys.into_iter().map(|name| key(name, theme));
                let keys = div()
                    .flex_none()
                    .w(theme.scaled(if is_narrow { 146.0 } else { 206.0 }))
                    .flex()
                    .gap(theme.scaled(4.0))
                    .children(keys.collect::<Vec<_>>());
                Some(div().flex().items_center().gap(theme.scaled(12.0)).min_h(theme.scaled(24.0)).child(keys).child(
                    div().flex_1().min_w_0().child(command.does()).debug_selector(|| "what a key does".to_owned()),
                ))
            });
            let title =
                div().text_color(theme.dim).font_weight(FontWeight::SEMIBOLD).pb(theme.scaled(4.0)).child(title);
            div()
                .w(theme.scaled(420.0))
                .max_w_full()
                .pb(theme.scaled(14.0))
                .child(title)
                .children(rows.collect::<Vec<_>>())
        };
        // Two columns of about the same height.
        let (left, right) = GROUPS.split_at(2);
        let column = |groups: &'static [(&'static str, &'static [Command])]| {
            div().max_w_full().children(groups.iter().map(|(title, commands)| group(title, commands)))
        };
        let body = div()
            .id("help")
            .flex()
            .flex_wrap()
            .gap_x(theme.scaled(28.0))
            .px(theme.scaled(28.0))
            .max_h(self.size.height - theme.scaled(170.0))
            .overflow_y_scroll()
            .child(column(left))
            .child(column(right));
        let set = self.setup.settings.text(&settings::KEY_SET);
        let title = heading(format!("Keys, {}", capitalized(&set)), 22.0, theme)
            .px(theme.scaled(28.0))
            .pt(theme.scaled(22.0))
            .pb(theme.scaled(12.0));
        let help = raised(theme).max_w(relative(0.96)).pb(theme.scaled(14.0)).child(title).child(body);
        let close = cx.listener(|app, _: &gpui::MouseDownEvent, _, cx| app.close_page(cx));
        let help = help.on_mouse_down_out(close);
        over_window().flex().items_center().justify_center().child(help)
    }
}

/// The places in a name where the typed letters are, either all together or one after the other.
fn typed_letters(name: &str, typed: &str) -> Vec<Range<usize>> {
    let name = name.to_ascii_lowercase();
    if typed.is_empty() {
        return Vec::new();
    }
    if name.contains(typed) {
        return name.match_indices(typed).map(|(start, typed)| start..start + typed.len()).collect();
    }
    let mut letters = name.char_indices();
    let places = typed.chars().filter_map(|typed| letters.find(|(_, letter)| *letter == typed));
    places.map(|(start, letter)| start..start + letter.len_utf8()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_letters_stand_out_in_a_name() {
        let letters = |name: &str, typed: &str| -> Vec<String> {
            typed_letters(name, typed).into_iter().map(|place| name[place].to_owned()).collect()
        };
        assert_eq!(letters("BobRoss", "ross"), ["Ross"]);
        assert_eq!(letters("sasatikk", "s"), ["s", "s"]);
        assert_eq!(letters("MarineMammalRescue", "mmr"), ["M", "M", "R"]);
        assert!(letters("sasatikk", "").is_empty());
        assert!(letters("葛葉", "kuzuha").is_empty());
    }
}
