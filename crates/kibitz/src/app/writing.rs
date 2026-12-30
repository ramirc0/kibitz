//! Writing messages: completing emotes and names, answering somebody, and sending.

use gpui::{
    Context, Div, InteractiveElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
};

use super::elements::raised;
use super::panes::keeping_focus;
use super::player::remember;
use super::{App, Mode};
use crate::chat::image_of;
use crate::moving::Moving;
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

/// The text with `word` in place of its last word.
fn with_last_word(text: &str, word: &str) -> String {
    let last = text.rsplit(char::is_whitespace).next().unwrap_or_default();
    format!("{}{word} ", text.strip_suffix(last).unwrap_or(text))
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
                    url: Some(image_of(emote)),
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
        let text = with_last_word(&self.input().read(cx).value(), &completion.text);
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
            return self.refuse("Sign in to write", cx);
        }
        match self.chat.send(&tab.name, &text, tab.answers.clone()) {
            Ok(()) => {
                tab.answers = None;
                tab.draft = SharedString::default();
                self.input().clone().update(cx, |input, cx| input.set_value("", window, cx));
                self.in_room(cx, crate::room::Room::follow);
            }
            Err(seconds) => self.refuse(format!("Too fast, wait {seconds} s"), cx),
        }
    }

    /// The message that is answered, above the line for text.
    pub(super) fn answered(&self, theme: &Theme) -> Option<Div> {
        let target = self.tabs.get(self.current)?.answers.as_ref()?;
        let line = div().flex().gap(theme.scaled(5.0)).mb(theme.scaled(4.0)).text_color(theme.dim);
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
                let width = theme.emote * 2.0;
                let image = images.0.get(&url).map(|image| Moving {
                    image: image.clone(),
                    height: theme.emote,
                    most_width: Some(width),
                });
                div().flex_none().w(width).h(theme.emote).flex().items_center().justify_center().children(image)
            });
            let row = div()
                .flex()
                .items_center()
                .gap(theme.scaled(10.0))
                .h(theme.emote + theme.scaled(6.0))
                .px(theme.scaled(9.0))
                .rounded(theme.radius)
                .children(image)
                .child(div().debug_selector(|| "name of an emote".to_owned()).child(completion.text))
                .child(div().flex_1())
                .child(div().text_color(theme.dim).child(completion.from));
            let row = if place == picked { row.bg(theme.picked) } else { row.hover(|row| row.bg(theme.key)) };
            keeping_focus(row.id(("completion", place))).on_click(cx.listener(move |app, _, window, cx| {
                app.picked = place;
                app.complete(window, cx);
            }))
        });
        let list = raised(theme).p(theme.scaled(5.0)).children(rows.collect::<Vec<_>>());
        Some(list.child(remember(&self.areas.completions)))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use gpui::{Image, ImageFormat, TestAppContext, px};
    use twitch::emotes::{Emote, EmoteScope, Provider};

    use super::*;
    use crate::app::trial::Trial;

    /// Two pictures of 40 by 10 points.
    const WIDE_GIF: &[u8] = b"GIF89a\x28\0\x0a\0\x80\0\0\0\0\0\xff\xff\xff\
        \x21\xf9\x04\0\x05\0\0\0\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0\
        \x21\xf9\x04\0\x05\0\0\0\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02\x4c\x01\0\x3b";

    #[gpui::test]
    fn wide_emotes_stay_beside_their_names(cx: &mut TestAppContext) {
        let wide = br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="10"/>"#;
        let square = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#;
        let mut trial = Trial::start("", &["ferry"], cx);
        for (format, bytes, shape) in [
            (ImageFormat::Svg, &wide[..], 4.0),
            (ImageFormat::Gif, WIDE_GIF, 4.0),
            (ImageFormat::Svg, &square[..], 1.0),
        ] {
            trial.app(|app, window, cx| {
                let emote = Emote {
                    id: "1".to_owned(),
                    name: "Ferry".to_owned(),
                    provider: Provider::Ffz,
                    scope: EmoteScope::Global,
                    url: "emote".to_owned(),
                    url_large: "emote".to_owned(),
                    url_static: "emote".to_owned(),
                    animated: false,
                    zero_width: false,
                    aspect: None,
                    owner: None,
                    unlisted: false,
                };
                app.emotes.insert(None, vec![emote]);
                let image = Arc::new(Image::from_bytes(format, bytes.to_vec()));
                cx.global_mut::<Images>().0.insert("emote".into(), image);
                app.mode = Mode::Writing;
                app.input().clone().update(cx, |input, cx| input.set_value(":ferry", window, cx));
                cx.notify();
            });
            trial.pass(Duration::from_millis(50));
            let list = trial.app(|app, _, _| app.areas.completions.get());
            let emote = trial.cx.debug_bounds("emote").expect("an emote");
            let name = trial.cx.debug_bounds("name of an emote").expect("its name");
            assert!(emote.left() >= list.left() && emote.right() < name.left(), "{emote:?} in {list:?}, {name:?}");
            assert!(emote.top() >= list.top() && emote.bottom() <= list.bottom(), "{emote:?} in {list:?}");
            assert!(emote.size.height > px(5.0));
            let drawn = emote.size.width / emote.size.height;
            assert!((drawn - shape).abs() < 0.1, "{drawn} instead of {shape}");
        }
    }

    #[test]
    fn a_sign_at_the_last_word_asks_for_completions() {
        assert_eq!(asked_for("hello :pog"), Some((':', "pog")));
        assert_eq!(asked_for("@night"), Some(('@', "night")));
        for text in ["", "hello", "a:b", ":", "@night hello", "at 10:30"] {
            assert_eq!(asked_for(text), None, "{text:?}");
        }
    }

    #[test]
    fn a_completion_replaces_the_last_word() {
        let wide_space = "hello\u{3000}";
        assert_eq!(with_last_word(&format!("{wide_space}:pog"), "PogChamp"), format!("{wide_space}PogChamp "));
        assert_eq!(with_last_word("@night", "@NightFerry"), "@NightFerry ");
    }

    #[test]
    fn what_starts_with_the_letters_comes_first() {
        let names = ["widePog", "PogChamp", "Pog", "Kappa", "Pog"];
        assert_eq!(fitting(names.into_iter(), "pog"), ["Pog", "PogChamp", "widePog"]);
    }
}
