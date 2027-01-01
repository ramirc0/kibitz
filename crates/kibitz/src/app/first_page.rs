//! What shows while no channel is open: a line for a name, signing in, and the choice of keys.

use gpui::{
    Context, Div, InteractiveElement, ParentElement, Stateful, StatefulInteractiveElement, Styled, div, relative,
};

use super::elements::{face, field, heading, key, name, switch, typed_text, viewers};
use super::{App, Mode};
use crate::icons::{Icon, icon};
use crate::keys::Command;
use crate::settings::{HISTORY, KEY_SET, Value};
use crate::theme::Theme;

/// Live channels that the page offers.
const OFFERED: usize = 8;

/// Keys, and what they do.
type KeyTip = (&'static str, &'static str);

/// Keys that show how the sets differ: `twitch`, then `vim`.
const SETS: [(&str, &str, [KeyTip; 4]); 2] = [
    ("twitch", "Twitch", [("Ctrl-Tab", "Next channel"), ("f", "Fullscreen"), ("Enter", "Write"), ("Ctrl-f", "Search")]),
    ("vim", "Vim", [("J", "Next channel"), ("f", "Fullscreen"), ("i", "Write"), ("/", "Search")]),
];

impl App {
    pub(super) fn first_page(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let address = field(theme)
            .flex()
            .items_center()
            .px(theme.scaled(16.0))
            .py(theme.scaled(10.0))
            .text_size(theme.scaled(20.0))
            .line_height(theme.scaled(28.0))
            .child(div().flex_none().text_color(theme.dim).child("twitch.tv/"));
        // The picker lies over the page and has the line then.
        let address = if self.mode == Mode::Picking {
            address.child(typed_text(self.input(), theme.scaled(20.0), theme.scaled(28.0)))
        } else {
            address
        };
        let address =
            address.id("address").on_click(cx.listener(|app, _, window, cx| app.enter(Mode::Picking, window, cx)));
        let part = |text: &'static str| {
            heading(text, 13.0, theme).mt(theme.scaled(16.0)).mb(theme.scaled(8.0)).text_color(theme.dim)
        };
        let chosen = self.setup.settings.text(&KEY_SET);
        let sets = SETS.map(|(set, title, keys)| {
            let rows = keys.map(|(typed, does)| {
                let typed = div().w(theme.scaled(84.0)).flex_none().flex().child(key(typed, theme));
                div().flex().items_center().gap(theme.scaled(12.0)).h(theme.scaled(22.0)).child(typed).child(does)
            });
            let edge = if chosen == set { theme.current } else { theme.edge };
            div()
                .id(set)
                .flex_1()
                .px(theme.scaled(16.0))
                .py(theme.scaled(12.0))
                .bg(theme.shelf)
                .border_2()
                .border_color(edge)
                .rounded(theme.radius)
                .cursor_pointer()
                .child(name(title, theme).mb(theme.scaled(6.0)))
                .children(rows)
                .on_click(cx.listener(move |app, _, window, cx| {
                    app.choose(&KEY_SET, Some(Value::Text(set.into())), window, cx);
                    app.ask_for_channel(window, cx);
                }))
        });
        let has_past = self.setup.settings.is_on(&HISTORY);
        let past = div()
            .id("past")
            .mt(theme.scaled(16.0))
            .flex()
            .items_center()
            .justify_between()
            .cursor_pointer()
            .child(HISTORY.name)
            .child(switch(has_past, theme))
            .on_click(cx.listener(move |app, _, window, cx| {
                app.choose(&HISTORY, Some(Value::Switch(!has_past)), window, cx);
                app.ask_for_channel(window, cx);
            }));
        let entry = |id, sign: Icon, text: &'static str, does: Command, cx: &mut Context<Self>| {
            let entry = div()
                .flex()
                .items_center()
                .gap(theme.scaled(8.0))
                .px(theme.scaled(14.0))
                .py(theme.scaled(6.0))
                .rounded(theme.radius);
            self.button(id, entry.child(icon(sign, theme.scaled(16.0))).child(text), does, cx)
        };
        let quiet = |entry: Stateful<Div>| entry.bg(theme.key).hover(|entry| entry.bg(theme.edge));
        let sign_in = self.account.is_none().then(|| {
            let sign_in = entry("first-sign-in", Icon::SignIn, "Sign in", Command::SignIn, cx);
            sign_in.bg(theme.current).text_color(theme.on_current).hover(|entry| entry.opacity(0.85))
        });
        let entries = div()
            .flex()
            .gap(theme.scaled(8.0))
            .mt(theme.scaled(10.0))
            .children(sign_in)
            .child(quiet(entry("first-settings", Icon::Settings, "Settings", Command::Settings, cx)))
            .child(quiet(entry("first-recordings", Icon::Recordings, "Recordings", Command::Recordings, cx)));
        let page = div()
            .w(theme.scaled(640.0))
            .max_w(relative(0.94))
            .flex()
            .flex_col()
            .children(self.update_card(theme, cx).map(|card| div().mb(theme.scaled(24.0)).child(card)))
            .child(heading("Which channel?", 34.0, theme).mb(theme.scaled(10.0)))
            .child(address)
            .children(self.offered(theme, cx))
            .child(entries)
            .child(part("Keybindings"))
            .child(div().flex().gap(theme.scaled(12.0)).children(sets))
            .child(past);
        div().absolute().inset_0().bg(theme.panel).flex().items_center().justify_center().child(page)
    }

    /// The channels that fit what is typed, or that the viewer follows and that are live.
    fn offered(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let found = self.matching_channels(cx);
        if found.is_empty() {
            return None;
        }
        let picked = self.picked.min(found.len() - 1);
        let first = picked.saturating_sub(OFFERED - 1);
        let rows = found.into_iter().enumerate().skip(first).take(OFFERED).map(|(place, channel)| {
            let info = self.info_of(&channel).cloned();
            let title = info.as_ref().map_or(channel.clone(), |info| info.name.clone());
            let row = div()
                .id(("offered", place))
                .flex()
                .items_center()
                .gap(theme.scaled(10.0))
                .h(theme.scaled(36.0))
                .px(theme.scaled(12.0))
                .rounded(theme.radius)
                .cursor_pointer()
                .hover(|row| row.bg(theme.picked))
                .child(face(info.as_ref(), &channel, theme.scaled(24.0), theme, cx))
                .child(name(title, theme).flex_1().min_w_0().truncate())
                .children(info.map(|info| {
                    let count =
                        div().min_w(theme.scaled(58.0)).flex().justify_end().child(viewers(info.viewers, theme));
                    let category = div().min_w_0().truncate().child(info.category);
                    let about = div().min_w_0().max_w(relative(0.5)).flex().gap(theme.scaled(16.0));
                    about.text_color(theme.dim).child(category).child(count.flex_none())
                }))
                .on_click(cx.listener(move |app, _, window, cx| {
                    app.enter(Mode::Normal, window, cx);
                    app.go_to(&channel, window, cx);
                }));
            if place == picked { row.bg(theme.picked).debug_selector(|| "picked".to_owned()) } else { row }
        });
        Some(div().mt(theme.scaled(6.0)).children(rows.collect::<Vec<_>>()))
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use gpui::TestAppContext;

    use super::*;
    use crate::app::trial::Trial;
    use crate::info::Info;

    #[gpui::test]
    fn the_cursor_stays_in_view(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &[], cx);
        trial.app(|app, _, cx| {
            let live = |number| (format!("live_{number}"), Info { since: Some(Utc::now()), ..Info::default() });
            app.followed = (0..OFFERED + 3).map(live).collect();
            cx.notify();
        });
        assert!(trial.cx.debug_bounds("picked").is_some());
        trial.press(&["Down"; OFFERED + 1].join(" "));
        assert!(trial.cx.debug_bounds("picked").is_some());
    }
}
