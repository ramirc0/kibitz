//! Boxes with a list: channels to go to, commands, the keys that can follow, and all keys.

use gpui::{
    Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString, Stateful,
    StatefulInteractiveElement, Styled, black, div, px, relative,
};

use super::App;
use super::command_line::matching_commands;
use super::elements::{capitalized, face, heading, key, name, over_window, raised, tip, tips, typed_text};
use super::panes::screen;
use crate::icons::{Icon, icon};
use crate::info::{Info, duration, short};
use crate::keys::{Command, GROUPS};
use crate::layout::arrangement::ASPECT;
use crate::look::Look;
use crate::settings;

/// How many rows a list to choose from has.
const MOST: usize = 10;

/// The width below which the picker has no preview.
const NARROW: f32 = 800.0;

impl App {
    pub(super) fn picker(&self, look: &Look, cx: &mut Context<Self>) -> Div {
        let found = self.matching_channels(cx);
        let picked = self.picked.min(found.len().saturating_sub(1));
        let known = self.tabs.len() + self.followed.len();
        let count =
            div().flex_none().text_size(look.size).text_color(look.dim).child(format!("{} of {known}", found.len()));
        let field = div()
            .flex()
            .items_center()
            .px(px(18.0))
            .py(px(11.0))
            .text_size(look.size + px(5.0))
            .line_height(px(26.0))
            .border_b_1()
            .border_color(look.edge)
            .gap(px(12.0))
            .child(div().text_color(look.dim).child(icon(Icon::Search, px(18.0))))
            .child(typed_text(self.input(), look.size + px(5.0), px(26.0)))
            .child(count);
        let first = picked.saturating_sub(MOST - 1);
        let rows: Vec<_> = found
            .iter()
            .enumerate()
            .skip(first)
            .take(MOST)
            .map(|(place, channel)| self.picker_row(place, channel, place == picked, look, cx))
            .collect();
        let list = div().flex_1().min_w_0().p(px(6.0)).min_h(px(240.0)).children(rows);
        let is_narrow = f32::from(self.size.width) < NARROW;
        let preview = found.get(picked).filter(|_| !is_narrow).map(|channel| self.preview(channel, look, cx));
        let keys = [("Enter", "Go"), ("Ctrl-s", "Beside"), ("Ctrl-t", "In the background"), ("Ctrl-x", "Close")];
        let footer = tips(keys.map(|(name, does)| tip(name, does, look).into_any_element()), look);
        let picker = raised(look)
            .w(relative(0.94))
            .max_w(px(940.0))
            .child(field)
            .child(div().flex().child(list).children(preview))
            .child(footer);
        let picker =
            picker.on_mouse_down_out(cx.listener(|app, _, window, cx| app.enter(super::Mode::Normal, window, cx)));
        over_window()
            .pt(self.size.height * if is_narrow { 0.04 } else { 0.13 })
            .flex()
            .justify_center()
            .items_start()
            .child(picker)
    }

    fn picker_row(
        &self,
        place: usize,
        channel: &SharedString,
        is_picked: bool,
        look: &Look,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let index = self.tabs.iter().position(|tab| tab.name == *channel);
        let info = self.info_of(channel);
        let is_live = info.is_some_and(|info| info.since.is_some());
        let what = match info {
            Some(info) if is_live => info.category.clone(),
            Some(_) => "Offline".into(),
            None => SharedString::default(),
        };
        let title: SharedString = match (info, index) {
            (Some(info), _) => info.name.clone(),
            (None, Some(_)) => channel.clone(),
            (None, None) => format!("Open twitch.tv/{channel}").into(),
        };
        let viewers = info.filter(|_| is_live).map(|info| short(info.viewers));
        let chosen = channel.clone();
        let row = div()
            .id(("picker", place))
            .flex()
            .items_center()
            .gap(px(10.0))
            .h(px(36.0))
            .px(px(12.0))
            .rounded(look.radius)
            .cursor_pointer()
            .hover(|row| row.bg(look.picked))
            .children(info.map(|info| face(Some(info), channel, px(24.0), look, cx)))
            .child(
                div()
                    .flex_none()
                    .min_w(px(10.0))
                    .text_color(look.faint)
                    .children(index.map(|index| (index + 1).to_string())),
            )
            .child(name(title, look).flex_none())
            .children(index.map(|index| self.marks(index, look)).unwrap_or_default())
            .child(div().flex_1().min_w_0().truncate().text_right().text_color(look.dim).child(what))
            .child(div().flex_none().min_w(px(46.0)).text_right().text_color(look.dim).children(viewers))
            .on_click(cx.listener(move |app, _, window, cx| {
                app.enter(super::Mode::Normal, window, cx);
                app.go_to(&chosen, window, cx);
            }));
        if is_picked { row.bg(look.picked) } else { row }
    }

    /// The picture of a channel before the viewer goes there, and what is on.
    fn preview(&self, channel: &SharedString, look: &Look, cx: &gpui::App) -> Div {
        let tab = self.tabs.iter().find(|tab| tab.name == *channel);
        let info = self.info_of(channel);
        let picture = div().relative().w_full().aspect_ratio(ASPECT).bg(black()).overflow_hidden();
        let picture = match tab.and_then(|tab| tab.picture.clone()) {
            Some(shown) => picture.child(screen(Some(shown)).size_full()),
            None => picture
                .flex()
                .items_center()
                .justify_center()
                .bg(look.void)
                .children(info.map(|info| face(Some(info), channel, px(96.0), look, cx))),
        };
        let about = info.filter(|info| info.since.is_some()).map(|info: &Info| {
            let live = info.since.map(|since| (chrono::Utc::now() - since).num_seconds() as f64);
            let facts = div()
                .flex()
                .gap(px(16.0))
                .overflow_hidden()
                .text_color(look.dim)
                .child(div().flex_none().child(info.category.clone()))
                .child(div().flex_none().child(format!("{} watching", short(info.viewers))))
                .children(live.map(|live| div().flex_none().child(format!("Live for {}", duration(live)))));
            div().child(self.stream_title(&info.title, cx).mt(px(8.0)).mb(px(4.0))).child(facts)
        });
        div().flex_none().w(px(420.0)).p(px(12.0)).pl(px(6.0)).child(picture).children(about)
    }

    /// What Twitch says about a channel, if it is open or the viewer follows it.
    pub(super) fn info_of(&self, name: &str) -> Option<&Info> {
        let open = self.tabs.iter().find(|tab| tab.name == name).and_then(|tab| tab.info.as_ref());
        open.or_else(|| self.followed.iter().find(|(login, _)| login == name).map(|(_, info)| info))
    }

    /// The line for a command, below the commands and options that fit it.
    pub(super) fn command_box(&self, look: &Look, cx: &mut Context<Self>) -> Div {
        let names = matching_commands(&self.input().read(cx).value());
        let picked = self.picked.min(names.len().saturating_sub(1));
        let first = picked.saturating_sub(MOST - 1);
        let line = |sign: &'static str| {
            let sign = div().flex_none().w(px(12.0)).text_color(look.dim).child(sign);
            div().flex().items_center().h(px(28.0)).px(px(12.0)).child(sign)
        };
        let rows = names.into_iter().enumerate().skip(first).take(MOST).map(|(place, name)| {
            let setting = settings::all().find(|setting| name == setting.path);
            let value = setting.map(|setting| {
                let value = div().ml(px(16.0)).max_w(relative(0.5)).truncate().text_color(look.dim);
                value.child(self.value_in_words(setting, cx))
            });
            let keys = Command::named(&name).and_then(|command| self.setup.keys.key_for(&command));
            let name = div().flex_1().min_w_0().truncate().font(look.code_font.clone()).child(name);
            let row = line("").rounded(look.radius).child(name).children(value);
            let row = row.children(keys.map(|keys| key(keys, look)));
            if place == picked { row.bg(look.picked) } else { row }
        });
        let rows = div().p(px(6.0)).children(rows.collect::<Vec<_>>());
        let typed = typed_text(self.input(), look.size, look.line_height);
        let typed = line(":").h(px(36.0)).mx(px(6.0)).font(look.code_font.clone()).child(typed);
        let command = raised(look).w(px(520.0)).max_w(self.size.width - px(16.0)).child(rows);
        let command = command.child(div().border_t_1().border_color(look.edge).child(typed));
        div().absolute().left(px(8.0)).bottom(look.status_height + px(8.0)).child(command)
    }

    /// The keys that can follow the ones that were typed.
    pub(super) fn key_menu(&self, look: &Look) -> Option<Div> {
        let keys = self.menu();
        if keys.is_empty() {
            return None;
        }
        let rows = keys.into_iter().map(|(typed, command)| {
            let does = command.does();
            let typed = div().w(px(64.0)).flex_none().flex().justify_end().child(key(typed, look));
            div().flex().items_center().gap(px(14.0)).child(typed).child(does)
        });
        let title = div()
            .mb(px(6.0))
            .font(look.code_font.clone())
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(look.alert)
            .child(self.typed.join(" "));
        let rows = div().flex().flex_col().gap(px(3.0)).children(rows.collect::<Vec<_>>());
        let menu = raised(look).pt(px(14.0)).pb(px(16.0)).pl(px(18.0)).pr(px(22.0)).child(title).child(rows);
        Some(menu.absolute().right(px(14.0)).bottom(look.status_height + px(14.0)))
    }

    /// All keys, in groups.
    pub(super) fn help(&self, look: &Look, cx: &mut Context<Self>) -> Div {
        let group = |title: &'static str, commands: &'static [Command]| {
            let rows = commands.iter().filter_map(|command| {
                let keys: Vec<String> = self.setup.keys.keys_for(command).take(2).collect();
                if keys.is_empty() {
                    return None;
                }
                let keys = keys.into_iter().map(|name| key(name, look));
                let keys = div().flex_none().w(px(184.0)).flex().gap(px(4.0)).children(keys.collect::<Vec<_>>());
                Some(div().flex().items_center().gap(px(12.0)).h(px(24.0)).child(keys).child(command.does()))
            });
            let title = div().text_color(look.dim).font_weight(FontWeight::SEMIBOLD).pb(px(4.0)).child(title);
            div().w(px(400.0)).flex_none().pb(px(14.0)).child(title).children(rows.collect::<Vec<_>>())
        };
        // Two columns of about the same height.
        let (left, right) = GROUPS.split_at(2);
        let column = |groups: &'static [(&'static str, &'static [Command])]| {
            div().children(groups.iter().map(|(title, commands)| group(title, commands)))
        };
        let body = div()
            .id("help")
            .flex()
            .flex_wrap()
            .gap_x(px(28.0))
            .px(px(28.0))
            .max_h(self.size.height - px(170.0))
            .overflow_y_scroll()
            .child(column(left))
            .child(column(right));
        let set = self.setup.settings.text(&settings::KEY_SET);
        let title = heading(format!("Keys, {}", capitalized(&set)), 22.0, look).px(px(28.0)).pt(px(22.0)).pb(px(12.0));
        let help = raised(look).max_w(relative(0.96)).pb(px(14.0)).child(title).child(body);
        let close = cx.listener(|app, _: &gpui::MouseDownEvent, _, cx| app.close_page(cx));
        let help = help.on_mouse_down_out(close);
        over_window().flex().items_center().justify_center().child(help)
    }
}
