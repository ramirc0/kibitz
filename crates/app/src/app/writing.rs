//! Writing messages: completing emotes and names, answering somebody, and sending.

use gpui::{
    Context, Div, InteractiveElement, MouseButton, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    Window, div, img, px,
};

use super::elements::raised;
use super::player::remember;
use super::{App, Mode};
use crate::room::Images;
use crate::theme::Theme;

/// Completions that show at once.
const MOST: usize = 9;

/// Something that the last word can become.
pub struct Completion {
    /// What is written.
    pub text: SharedString,
    /// The image that stands for it.
    url: Option<SharedString>,
    /// Where it comes from.
    from: SharedString,
}

/// The sign at the start of the last word, and what follows it. `:` asks for emotes and `@` for names.
fn asked_for(text: &str) -> Option<(char, &str)> {
    let word = text.rsplit(char::is_whitespace).next()?;
    let sign = word.chars().next().filter(|sign| matches!(sign, ':' | '@'))?;
    let rest = &word[1..];
    (!rest.is_empty()).then_some((sign, rest))
}

/// Orders names by where `wanted` stands in them, and leaves out those without it.
fn fitting<'a>(names: impl Iterator<Item = &'a str>, wanted: &str) -> Vec<&'a str> {
    let wanted = wanted.to_lowercase();
    let mut found: Vec<(usize, usize, &str)> =
        names.filter_map(|name| Some((name.to_lowercase().find(&wanted)?, name.len(), name))).collect();
    found.sort_by_key(|(place, length, _)| (*place, *length));
    found.dedup_by_key(|(_, _, name)| *name);
    found.into_iter().map(|(_, _, name)| name).take(MOST).collect()
}

impl App {
    /// What the last word of the message can become.
    pub(super) fn completions(&self, cx: &gpui::App) -> Vec<Completion> {
        let text = self.input().read(cx).value();
        let Some(tab) = self.tabs.get(self.current).filter(|_| self.mode == Mode::Writing) else { return Vec::new() };
        match asked_for(&text) {
            Some((':', wanted)) => {
                let sources = [Some(tab.name.clone()), None];
                let emotes: Vec<_> = sources.iter().filter_map(|key| self.emotes.get(key)).flatten().collect();
                let names = fitting(emotes.iter().map(|emote| emote.name.as_str()), wanted);
                let found = names.iter().filter_map(|name| emotes.iter().find(|emote| emote.name == *name));
                let completions = found.map(|emote| Completion {
                    text: emote.name.clone().into(),
                    url: Some(emote.url.clone().into()),
                    from: emote.provider.label().into(),
                });
                completions.collect()
            }
            Some((_, wanted)) => {
                let chatters = tab.room.read(cx).chatters();
                let names = fitting(chatters.iter().map(AsRef::as_ref), wanted);
                let completions = names.into_iter().map(|name| Completion {
                    text: format!("@{name}").into(),
                    url: None,
                    from: "in chat".into(),
                });
                completions.collect()
            }
            None => Vec::new(),
        }
    }

    /// Puts the picked completion in place of the last word. Returns whether there was one.
    pub(super) fn complete(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let completions = self.completions(cx);
        let Some(completion) = completions.get(self.picked.min(completions.len().saturating_sub(1))) else {
            return false;
        };
        let text = self.input().read(cx).value();
        let start = text.rfind(char::is_whitespace).map_or(0, |place| place + 1);
        let text = format!("{}{} ", &text[..start], completion.text);
        self.picked = 0;
        self.input().clone().update(cx, |input, cx| input.set_value(text, window, cx));
        true
    }

    /// Fetches the images of the completions, which may be in no message yet.
    pub(super) fn fetch_completions(&self, cx: &gpui::App) {
        for url in self.completions(cx).iter().filter_map(|completion| completion.url.as_ref()) {
            self.chat.fetch(url);
        }
    }

    /// Sends what was written.
    pub(super) fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input().read(cx).value().trim().to_owned();
        let Some(tab) = self.tabs.get_mut(self.current).filter(|_| !text.is_empty()) else { return };
        if self.account.is_none() {
            return self.say("Sign in to write", cx);
        }
        match self.chat.send(&tab.name, &text, tab.answers.clone()) {
            Ok(()) => {
                tab.answers = None;
                tab.draft = SharedString::default();
                self.input().clone().update(cx, |input, cx| input.set_value("", window, cx));
                self.in_room(cx, crate::room::Room::follow);
            }
            Err(seconds) => self.say(format!("Too fast, wait {seconds} s"), cx),
        }
    }

    /// The message that is answered, above the line for text.
    pub(super) fn answered(&self, theme: &Theme) -> Option<Div> {
        let target = self.tabs.get(self.current)?.answers.as_ref()?;
        let line = div().flex().gap(px(5.0)).mb(px(4.0)).text_color(theme.dim);
        let who = div().flex_none().font(theme.name_font.clone()).child(SharedString::from(target.name.clone()));
        let what = div().min_w_0().truncate().child(SharedString::from(target.body.clone()));
        Some(line.child("Reply to").child(who).child(what))
    }

    /// What the last word can become.
    pub(super) fn completion_list(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let completions = self.completions(cx);
        if completions.is_empty() {
            return None;
        }
        let images = cx.global::<Images>();
        let picked = self.picked.min(completions.len() - 1);
        let rows = completions.into_iter().enumerate().map(|(place, completion)| {
            let image = completion.url.map(|url| {
                let image = images.0.get(&url).map(|image| img(image.clone()).max_h(theme.emote));
                div()
                    .flex_none()
                    .w(theme.emote * 1.2)
                    .h(theme.emote)
                    .flex()
                    .items_center()
                    .justify_center()
                    .children(image)
            });
            let row = div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .h(theme.emote + px(6.0))
                .px(px(9.0))
                .rounded(theme.radius)
                .children(image)
                .child(completion.text)
                .child(div().flex_1())
                .child(div().text_color(theme.dim).child(completion.from));
            let row = if place == picked { row.bg(theme.picked) } else { row.hover(|row| row.bg(theme.key)) };
            row.id(("completion", place))
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
                .on_click(cx.listener(move |app, _, window, cx| {
                    app.picked = place;
                    app.complete(window, cx);
                }))
        });
        let list = raised(theme).p(px(5.0)).children(rows.collect::<Vec<_>>());
        Some(list.child(remember(&self.areas.completions)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sign_at_the_last_word_asks_for_completions() {
        assert_eq!(asked_for("hello :pog"), Some((':', "pog")));
        assert_eq!(asked_for("@night"), Some(('@', "night")));
        for text in ["", "hello", "a:b", ":", "@night hello", "at 10:30"] {
            assert_eq!(asked_for(text), None, "{text:?}");
        }
    }

    #[test]
    fn what_starts_with_the_letters_comes_first() {
        let names = ["widePog", "PogChamp", "Pog", "Kappa", "Pog"];
        assert_eq!(fitting(names.into_iter(), "pog"), ["Pog", "PogChamp", "widePog"]);
    }
}
