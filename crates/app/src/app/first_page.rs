//! What shows while no channel is open: a line for a name, signing in, and the choice of keys.

use gpui::{Context, Div, InteractiveElement, ParentElement, StatefulInteractiveElement, Styled, div, relative};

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
            let entry = entry.bg(theme.key).child(icon(sign, theme.scaled(16.0))).child(text);
            self.button(id, entry, does, cx).hover(|entry| entry.bg(theme.edge))
        };
        let is_signed_in = self.account.is_some();
        let sign_in = (!is_signed_in).then(|| {
            entry("first-sign-in", Icon::SignIn, "Sign in", Command::SignIn, cx)
                .bg(theme.current)
                .text_color(theme.on_current)
        });
        let entries = div()
            .flex()
            .gap(theme.scaled(8.0))
            .mt(theme.scaled(10.0))
            .children(sign_in.map(|sign_in| sign_in.hover(|entry| entry.opacity(0.85))))
            .child(entry("first-settings", Icon::Settings, "Settings", Command::Settings, cx))
            .child(entry("first-recordings", Icon::Recordings, "Recordings", Command::Recordings, cx));
        let page = div()
            .w(theme.scaled(640.0))
            .max_w(relative(0.94))
            .flex()
            .flex_col()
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
        let rows = found.into_iter().take(OFFERED).enumerate().map(|(place, channel)| {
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
                .child(name(title, theme))
                .child(div().flex_1())
                .children(info.map(|info| {
                    let count =
                        div().min_w(theme.scaled(58.0)).flex().justify_end().child(viewers(info.viewers, theme));
                    div().flex().gap(theme.scaled(16.0)).text_color(theme.dim).child(info.category).child(count)
                }))
                .on_click(cx.listener(move |app, _, window, cx| {
                    app.enter(Mode::Normal, window, cx);
                    app.go_to(&channel, window, cx);
                }));
            if place == picked { row.bg(theme.picked) } else { row }
        });
        Some(div().mt(theme.scaled(6.0)).children(rows.collect::<Vec<_>>()))
    }
}
