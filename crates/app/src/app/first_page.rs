//! The page of the first launch: which layout, which look, which keys, and whether chat has a past.

use gpui::{
    Context, Div, InteractiveElement, ParentElement, SharedString, Stateful, StatefulInteractiveElement, Styled,
    Window, div, px,
};

use super::App;
use crate::look::Look;
use crate::settings::{HISTORY, KEY_SET, LOOK, Value};

impl App {
    /// Reads a key that only the first page has. Returns whether it was one.
    pub(super) fn press_on_first_page(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (setting, value) = match key {
            "v" => (&KEY_SET, Value::Text("vim".into())),
            "f" => (&KEY_SET, Value::Text("familiar".into())),
            "r" => (&HISTORY, Value::Switch(!self.setup.settings.is_on(&HISTORY))),
            _ => return false,
        };
        self.choose(setting, Some(value), window, cx);
        true
    }

    /// Asks what suits the viewer, for as long as nobody chose a layout.
    pub(super) fn first_page(&self, look: &Look, cx: &mut Context<Self>) -> Div {
        let heading = |text: &'static str| div().pt_3().pb_1().text_color(look.dim).child(text);
        let choice = |id: SharedString, key: String, is_chosen: bool| {
            let row = div().id(id).px_2().py_1().flex().gap_3().cursor_pointer().hover(|row| row.bg(look.picked));
            let row = if is_chosen { row.bg(look.picked) } else { row };
            row.child(div().w(px(28.0)).flex_none().text_color(look.dim).child(key))
        };
        let name = |name: &str| div().flex_none().w(px(72.0)).font(look.name_font.clone()).child(name.to_owned());
        let settings = &self.setup.settings;

        let looks = self.setup.looks.iter().map(|(known, shown)| {
            let chosen = known.clone();
            let swatch = |color| div().size(px(12.0)).bg(color);
            let swatches = div().flex().border_1().border_color(look.line);
            let swatches = swatches.children([shown.panel, shown.text, shown.current].map(swatch));
            choice(format!("look-{known}").into(), String::new(), settings.text(&LOOK) == *known)
                .items_center()
                .child(swatches)
                .child(known.clone())
                .on_click(cx.listener(move |app, _, window, cx| {
                    app.choose(&LOOK, Some(Value::Text(chosen.clone())), window, cx);
                }))
        });
        let key_sets = [
            ("v", "vim", "Modes, counts and motions, as in Vim."),
            ("f", "familiar", "The keys of Twitch and Chatterino."),
        ];
        let key_sets = key_sets.map(|(key, set, about)| {
            choice(set.into(), key.into(), settings.text(&KEY_SET) == set).child(name(set)).child(about).on_click(
                cx.listener(move |app, _, window, cx| {
                    app.press_on_first_page(key, window, cx);
                }),
            )
        });
        let past = choice("past".into(), "r".into(), settings.is_on(&HISTORY))
            .child(name(if settings.is_on(&HISTORY) { "yes" } else { "no" }))
            .child(div().flex_1().min_w_0().child(HISTORY.about))
            .on_click(cx.listener(|app, _, window, cx| {
                app.press_on_first_page("r", window, cx);
            }));

        let title = div().text_size(look.size * 1.4).font(look.name_font.clone()).child("How do you want to watch?");
        let page = self
            .page(look)
            .id("first-page")
            .overflow_y_scroll()
            .max_w(px(720.0))
            .child(title)
            .child(div().text_color(look.dim).child("Everything here can change at any time."))
            .child(heading("Look. F8 goes through them"))
            .child(div().flex().flex_wrap().children(looks.collect::<Vec<Stateful<Div>>>()))
            .child(heading("Keys"))
            .children(key_sets)
            .child(heading("Messages from before you came"))
            .child(past)
            .child(heading("Layout. This one starts the app"))
            .children(self.layout_choices(look, cx));
        div().max_h_full().flex().flex_col().child(page)
    }

    /// One row for each layout that has a key.
    fn layout_choices(&self, look: &Look, cx: &mut Context<Self>) -> Vec<Stateful<Div>> {
        let mut layouts: Vec<_> = self
            .setup
            .layouts
            .iter()
            .filter_map(|(name, layout)| {
                let command = format!("layout {name}");
                let (key, _) = self.setup.keys.all().find(|(_, does)| *does == command)?;
                Some((key, name, layout))
            })
            .collect();
        layouts.sort_by(|one, other| one.0.cmp(&other.0));
        let rows = layouts.into_iter().enumerate().map(|(index, (key, name, layout))| {
            let chosen = name.clone();
            div()
                .id(("layout", index))
                .px_2()
                .py_1()
                .flex()
                .gap_3()
                .cursor_pointer()
                .hover(|row| row.bg(look.picked))
                .child(div().w(px(28.0)).flex_none().text_color(look.dim).child(key))
                .child(div().w(px(72.0)).flex_none().font(look.name_font.clone()).child(name.clone()))
                .child(div().flex_1().min_w_0().child(layout.about.clone()))
                .on_click(cx.listener(move |app, _, window, cx| app.change_layout(&chosen, window, cx)))
        });
        rows.collect()
    }
}
