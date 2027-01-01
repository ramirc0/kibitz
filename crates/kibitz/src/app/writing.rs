//! Writing messages: completing emotes and names, answering somebody, and sending.

use gpui::{
    Context, Div, InteractiveElement, ParentElement, Pixels, SharedString, StatefulInteractiveElement, Styled, Window,
    div, point, px,
};
use gpui_component::input::Paste;

use super::elements::raised;
use super::panes::keeping_focus;
use super::player::remember;
use super::{App, Mode};
use crate::chat::image_of;
use crate::keys::Command;
use crate::moving::Moving;
use crate::room::Images;
use crate::theme::Theme;

/// Completions that show at once.
const MOST: usize = 9;

/// Twitch takes no message with more characters.
const LONGEST: usize = 500;

/// The most characters in a line after a paste. Each change lays all of them out, and video waits for that.
const MOST_PASTED: usize = 2000;

/// Something that the last word can become.
pub struct Completion {
    /// What is written.
    pub text: SharedString,
    /// The image that stands for it.
    url: Option<SharedString>,
    /// Where it comes from.
    from: SharedString,
}

/// Messages that can be written again. Vim keeps as many lines.
const KEPT: usize = 50;

/// What the viewer sent in any channel since the start, the oldest first.
#[derive(Default)]
pub struct History {
    messages: Vec<SharedString>,
    recalled: Option<Recalled>,
}

/// The message that the viewer went back to.
struct Recalled {
    place: usize,
    /// What the line held before.
    typed: SharedString,
}

impl History {
    fn keep(&mut self, message: SharedString) {
        self.messages.retain(|kept| *kept != message);
        self.messages.push(message);
        self.messages.drain(..self.messages.len().saturating_sub(KEPT));
        self.recalled = None;
    }

    /// Whether the line still shows the message that was recalled.
    fn shows_in(&self, line: &str) -> bool {
        self.recalled.as_ref().is_some_and(|recalled| self.messages[recalled.place] == line)
    }

    /// Forgets where the viewer was.
    pub(super) fn leave(&mut self) {
        self.recalled = None;
    }

    /// The message before the one in `line`. With `same_start`, it begins with what was typed.
    fn older(&mut self, line: &SharedString, same_start: bool) -> Option<SharedString> {
        let recalled = self.recalled.take().filter(|recalled| self.messages[recalled.place] == *line);
        let (end, typed) =
            recalled.map_or((self.messages.len(), line.clone()), |recalled| (recalled.place, recalled.typed));
        let fits = |message: &SharedString| message != line && (!same_start || message.starts_with(typed.as_ref()));
        let found = self.messages[..end].iter().rposition(fits);
        let place = found.or_else(|| (end < self.messages.len()).then_some(end))?;
        self.recalled = Some(Recalled { place, typed });
        Some(self.messages[place].clone())
    }

    /// The message after the one in `line`, and at last what was typed.
    fn newer(&mut self, line: &SharedString, same_start: bool) -> Option<SharedString> {
        let Recalled { place, typed } =
            self.recalled.take().filter(|recalled| self.messages[recalled.place] == *line)?;
        let fits = |message: &SharedString| !same_start || message.starts_with(typed.as_ref());
        let Some(steps) = self.messages[place + 1..].iter().position(fits) else { return Some(typed) };
        let place = place + 1 + steps;
        self.recalled = Some(Recalled { place, typed });
        Some(self.messages[place].clone())
    }
}

/// The sign at the start of the last word, and what follows it. `:` asks for emotes and `@` for names.
fn asked_for(text: &str) -> Option<(char, &str)> {
    let word = text.rsplit(char::is_whitespace).next()?;
    let sign = word.chars().next().filter(|sign| matches!(sign, ':' | '@'))?;
    let rest = &word[1..];
    (!rest.is_empty()).then_some((sign, rest))
}

/// How long a message is, if Twitch would not take it.
pub(super) fn excess(message: &str) -> Option<String> {
    let length = message.trim().chars().count();
    (length > LONGEST).then(|| format!("{length} of {LONGEST}"))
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
        // A message that was sent before is complete, and the arrows go on through the history.
        let is_open = self.mode == Mode::Writing && !self.history.shows_in(&text);
        let Some(tab) = self.tabs.get(self.current).filter(|_| is_open) else { return Vec::new() };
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
        self.fill_line(text, window, cx);
        true
    }

    /// Takes the picked completion, or sends the message if there is nothing to complete.
    pub(super) fn complete_or_send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input().read(cx).value();
        let is_done = |word: &str| {
            let is_face = word.starts_with(':') && word.chars().count() == 2;
            is_face || self.completions(cx).get(self.picked).is_some_and(|picked| picked.text == word)
        };
        if text.rsplit(char::is_whitespace).next().is_some_and(is_done) || !self.complete(window, cx) {
            self.send(window, cx);
        }
    }

    /// Whether the keys for a list go through the messages that were sent.
    pub(super) fn is_recalling(&self, cx: &gpui::App) -> bool {
        self.mode == Mode::Writing && self.completions(cx).is_empty()
    }

    /// Writes a message again that was sent before or after the one in the line. Like in Vim, the arrows keep to
    /// those that begin with what was typed.
    pub(super) fn recall(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let line = self.input().read(cx).value();
        let found = match key {
            "Up" => self.history.older(&line, true),
            "Ctrl-p" => self.history.older(&line, false),
            "Down" => self.history.newer(&line, true),
            _ => self.history.newer(&line, false),
        };
        if let Some(message) = found {
            self.fill_line(message, window, cx);
        }
    }

    /// Fetches the images of the completions, which may be in no message yet.
    pub(super) fn fetch_completions(&self, cx: &gpui::App) {
        for url in self.completions(cx).iter().filter_map(|completion| completion.url.as_ref()) {
            self.chat.fetch(url);
        }
    }

    /// Puts a text into the line, in the place of what is there.
    pub(super) fn fill_line(&self, text: impl Into<SharedString>, window: &mut Window, cx: &mut Context<Self>) {
        self.input().clone().update(cx, |input, cx| {
            input.set_value(text.into(), window, cx);
            // The line would show the start of a long text, but the cursor is at its end.
            input.set_scroll_offset(point(Pixels::MIN, px(0.0)), cx);
        });
    }

    /// Starts to write with what the clipboard has, after what is there already.
    pub(super) fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.do_now(Command::Write, window, cx);
        if self.mode == Mode::Writing {
            self.paste_into_line(&Paste, window, cx);
        }
    }

    /// Puts what the clipboard has into the line for text, in the place of what is picked there.
    pub(super) fn paste_into_line(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let copied = cx.read_from_clipboard().and_then(|copied| copied.text());
        let Some(text) = copied.filter(|text| !text.trim().is_empty()) else {
            return self.refuse("Nothing to paste", cx);
        };
        let input = self.input().clone();
        let length = |text: &str| text.chars().count();
        let stays = length(&input.read(cx).value()) - length(&input.read(cx).selected_value());
        if stays + length(&text) > MOST_PASTED {
            return self.refuse("Too long to paste", cx);
        }
        // The line would drop tabs, which joins the words around them.
        let text = text.replace("\r\n", " ").replace(['\r', '\n', '\t'], " ");
        input.update(cx, |input, cx| input.replace(text, window, cx));
    }

    /// Sends what was written.
    pub(super) fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input().read(cx).value().trim().to_owned();
        let Some(tab) = self.tabs.get_mut(self.current).filter(|_| !text.is_empty()) else { return };
        if self.account.is_none() {
            return self.refuse("Sign in to write", cx);
        }
        if let Some(length) = excess(&text) {
            return self.refuse(format!("Too long, {length} characters"), cx);
        }
        match self.chat.send(&tab.name, &text, tab.answers.clone()) {
            Ok(()) => {
                tab.answers = None;
                tab.draft = SharedString::default();
                self.history.keep(text.into());
                self.fill_line("", window, cx);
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
            let name = div().debug_selector(|| "name of an emote".to_owned()).flex_1().min_w_0().truncate();
            let row = div()
                .flex()
                .items_center()
                .gap(theme.scaled(10.0))
                .h(theme.emote + theme.scaled(6.0))
                .px(theme.scaled(9.0))
                .rounded(theme.radius)
                .children(image)
                .child(name.child(completion.text))
                .child(
                    div()
                        .debug_selector(|| "source of an emote".to_owned())
                        .flex_none()
                        .text_color(theme.dim)
                        .child(completion.from),
                );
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

    use gpui::{Image, ImageFormat, TestAppContext, px, size};
    use twitch::emotes::{Emote, EmoteScope, Provider};

    use super::*;
    use crate::app::sign_in::Account;
    use crate::app::trial::Trial;
    use crate::chat::Line;

    /// Two pictures of 40 by 10 points.
    const WIDE_GIF: &[u8] = b"GIF89a\x28\0\x0a\0\x80\0\0\0\0\0\xff\xff\xff\
        \x21\xf9\x04\0\x05\0\0\0\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0\
        \x21\xf9\x04\0\x05\0\0\0\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02\x4c\x01\0\x3b";

    fn emote(name: &str) -> Emote {
        Emote {
            id: "1".to_owned(),
            name: name.to_owned(),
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
        }
    }

    #[gpui::test]
    fn a_long_name_leaves_room_for_where_an_emote_is_from(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry"], cx);
        trial.app(|app, window, cx| {
            app.emotes.insert(None, vec![emote("ReadingButShakingMyHeadDisapprovinglyWhileNobodyLooks")]);
            app.enter(Mode::Writing, window, cx);
            app.input().clone().update(cx, |input, cx| input.set_value(":reading", window, cx));
        });
        trial.pass(Duration::from_millis(20));
        let list = trial.app(|app, _, _| app.areas.completions.get());
        let from = trial.cx.debug_bounds("source of an emote").expect("where it is from");
        assert!(from.right() < list.right(), "{from:?} in {list:?}");
    }

    #[gpui::test]
    fn enter_takes_what_is_picked_before_it_sends(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry"], cx);
        trial.app(|app, window, cx| {
            app.emotes.insert(None, vec![emote("Ferry"), emote("FerryDance")]);
            app.history.keep("look :ferry".into());
            let line = Line { name: "nightferry".into(), ..Line::default() };
            app.tabs[0].room.update(cx, |room, _| room.add(line, 10));
            app.enter(Mode::Writing, window, cx);
        });
        // Nobody is signed in here, so what is sent stays in the line, and the app says why.
        let mut after = |typed: &'static str, keys: &str| {
            trial.app(|app, window, cx| {
                app.refusal = None;
                app.input().clone().update(cx, |input, cx| input.set_value(typed, window, cx));
            });
            trial.press(keys);
            trial.app(|app, _, cx| (app.input().read(cx).value().to_string(), app.refusal.is_some()))
        };
        let taken = |text: &str| (text.to_owned(), false);
        let sent = |text: &str| (text.to_owned(), true);
        assert_eq!(after("hey :ferry", "Enter"), taken("hey Ferry "));
        assert_eq!(after("hey :ferry", "Down Enter"), taken("hey FerryDance "));
        assert_eq!(after("hey :ferry", "Enter Enter"), sent("hey Ferry "));
        assert_eq!(after("hey @night", "Enter"), taken("hey @nightferry "));
        assert_eq!(after("hey @nightferry", "Enter"), sent("hey @nightferry"), "nothing is left to complete");
        assert_eq!(after("hey :nothing", "Enter"), sent("hey :nothing"));
        assert_eq!(after("ha :D", "Enter"), sent("ha :D"), "that is a face");
        assert_eq!(after("", "Up Enter"), sent("look :ferry"), "it was sent like that before");
    }

    #[gpui::test]
    fn what_twitch_would_not_take_stays_in_the_line(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry"], cx);
        trial.app(|app, window, cx| {
            app.account = Some(Account { login: "viewer".to_owned() });
            app.enter(Mode::Writing, window, cx);
        });
        for (typed, has_gone) in [
            ("\u{e9}".repeat(LONGEST + 1), false),
            ("hello ".repeat(200), false),
            (format!(" {} ", "\u{e9}".repeat(LONGEST)), true),
        ] {
            trial.app(|app, window, cx| {
                app.refusal = None;
                app.input().clone().update(cx, |input, cx| input.set_value(typed.clone(), window, cx));
            });
            for width in [1280.0, 640.0, 400.0] {
                trial.cx.simulate_resize(size(px(width), px(640.0)));
                trial.pass(Duration::from_millis(20));
                let count = trial.cx.debug_bounds("length of the message");
                assert_eq!(count.is_none(), has_gone, "{count:?}");
                let (field, count) = (trial.cx.debug_bounds("line for text"), count.unwrap_or_default());
                let field = field.expect("a line for text");
                assert!(has_gone || field.contains(&count.origin) && count.right() < field.right(), "{count:?}");
            }
            trial.press("Enter");
            let (left, refusal) = trial.app(|app, _, cx| (app.input().read(cx).value(), app.refusal.clone()));
            let length = typed.trim().chars().count();
            let expected = match has_gone {
                true => (SharedString::default(), None),
                false => (typed.into(), Some(format!("Too long, {length} of 500 characters").into())),
            };
            assert_eq!((left, refusal), expected);
        }
    }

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
                app.emotes.insert(None, vec![emote("Ferry")]);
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

    #[gpui::test]
    fn sent_messages_come_back_like_in_vim(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry"], cx);
        trial.app(|app, window, cx| {
            for message in ["hello", "first", "hey @night", "first"] {
                app.history.keep(message.into());
            }
            let line = Line { name: "nightferry".into(), ..Line::default() };
            app.tabs[0].room.update(cx, |room, _| room.add(line, 10));
            app.enter(Mode::Writing, window, cx);
        });
        let mut after = |typed: Option<&'static str>, keys: &str| {
            if let Some(typed) = typed {
                trial.app(|app, window, cx| {
                    app.input().clone().update(cx, |input, cx| input.set_value(typed, window, cx));
                });
            }
            trial.press(keys);
            trial.app(|app, _, cx| app.input().read(cx).value())
        };
        assert_eq!(after(None, "Up"), "first");
        assert_eq!(after(None, "Up"), "hey @night");
        assert_eq!(after(None, "Up"), "hello", "a name at the end asks for no list then, and nothing is there twice");
        assert_eq!(after(None, "Up"), "hello", "nothing is older");
        assert_eq!(after(None, "Down Down"), "first");
        assert_eq!(after(None, "Down"), "", "that was there before");

        assert_eq!(after(Some("he"), "Up"), "hey @night", "it begins the same");
        assert_eq!(after(None, "Up"), "hello");
        assert_eq!(after(None, "Down Down"), "he");
        assert_eq!(after(None, "Ctrl-p"), "first", "whatever it begins with");
        assert_eq!(after(None, "Ctrl-n"), "he");
        assert_eq!(after(Some("nothing like it"), "Up"), "nothing like it");
        assert_eq!(after(None, "Down"), "nothing like it");
    }

    #[test]
    fn a_long_history_forgets_its_beginning() {
        let mut history = History::default();
        (0..KEPT + 2).for_each(|number| history.keep(number.to_string().into()));
        assert_eq!((history.messages.len(), history.messages[0].as_ref()), (KEPT, "2"));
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
