//! Commands by their names, after `:`, and the answers to what pages ask for.

use gpui::{Context, SharedString, Window};

use super::{App, Ask, Mode, Page};
use crate::keys::Command;
use crate::settings::{self, Kind, PALETTE, Setting, Value};

/// Words of the command line that are no command of a key.
const WORDS: [&str; 5] = ["close-window", "open", "quit!", "reload", "website-token"];

/// Whether this can be the name of a channel on Twitch.
pub fn is_channel(name: &str) -> bool {
    let is_letter = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    (1..=25).contains(&name.len()) && name.bytes().all(is_letter)
}

/// The names of commands and options that contain what was typed. Those that start with it come first.
pub fn matching_commands(typed: &str) -> Vec<SharedString> {
    let typed = typed.trim_start().to_lowercase();
    let names = Command::names().chain(WORDS).chain(settings::all().map(|setting| setting.path));
    let mut found: Vec<&str> = names.filter(|name| name.contains(&typed) && *name != "nothing").collect();
    found.sort_by_key(|name| (!name.starts_with(&typed), *name));
    found.into_iter().map(Into::into).collect()
}

/// Those of `values` that contain what was typed. Those that start with it come first.
fn matching_values(typed: &str, values: Vec<SharedString>) -> Vec<SharedString> {
    let typed = typed.trim().trim_matches('"').to_lowercase();
    let mut found: Vec<_> = values.into_iter().filter(|value| value.to_lowercase().contains(&typed)).collect();
    found.sort_by_key(|value| !value.to_lowercase().starts_with(&typed));
    found
}

/// The option that a line begins with, and the rest of the line.
fn setting_in(line: &str) -> Option<(&'static Setting, &str)> {
    let (first, rest) = line.trim_start().split_once(' ')?;
    settings::all().find(|setting| setting.path == first).map(|setting| (setting, rest.trim()))
}

/// Something that the command line offers.
pub(super) struct Offer {
    /// What the viewer reads.
    pub label: SharedString,
    /// What the line says once this is picked.
    pub line: String,
}

impl App {
    /// The values of the option that was typed, or else the commands that fit.
    pub(super) fn offers(&self, typed: &str) -> Vec<Offer> {
        if let Some((setting, rest)) = setting_in(typed) {
            let values = match setting.kind {
                Kind::Switch(_) => vec!["on".into(), "off".into()],
                Kind::Choice(..) => self.choices(setting),
                _ if setting.path == PALETTE.path => self.choices(setting),
                _ => Vec::new(),
            };
            let values = matching_values(rest, values).into_iter();
            return values.map(|label| Offer { line: format!("{} {label}", setting.path), label }).collect();
        }
        matching_commands(typed).into_iter().map(|label| Offer { line: format!("{label} "), label }).collect()
    }

    /// Does what the line says, or what was picked at `place`. An option without a value asks for one.
    pub(super) fn use_command_line(&mut self, place: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.input().read(cx).value();
        // The first entry is highlighted from the start, but an empty line asks for nothing.
        let place = place.or((self.picked > 0 || !typed.trim().is_empty()).then_some(self.picked));
        let offers = self.offers(&typed);
        let picked = place.and_then(|place| offers.get(place.min(offers.len().saturating_sub(1))));
        let line = picked.map_or(typed.to_string(), |offer| offer.line.clone());
        if settings::all().any(|setting| setting.path == line.trim()) {
            self.picked = 0;
            let line = format!("{} ", line.trim());
            return self.input().clone().update(cx, |input, cx| input.set_value(line, window, cx));
        }
        self.obey(&line, window, cx);
    }

    /// The value for an option that this text means.
    fn value_for(&self, setting: &'static Setting, text: &str) -> Result<Value, String> {
        let text = text.trim_matches('"');
        let words = text.to_lowercase();
        match setting.kind {
            Kind::Switch(_) => match words.as_str() {
                "on" | "true" | "#true" => Ok(Value::Switch(true)),
                "off" | "false" | "#false" => Ok(Value::Switch(false)),
                _ => Err("is on or off".to_owned()),
            },
            Kind::Choice(..) => {
                let choice = self.choices(setting).into_iter().find(|choice| choice.to_lowercase() == words);
                choice.map(Value::Text).ok_or_else(|| format!("cannot be {words}"))
            }
            Kind::Amount(..) => setting.typed_amount(&words),
            Kind::Text(_) => Ok(Value::Text(text.to_owned().into())),
            Kind::Words(known) => {
                let words = words.split([' ', ',', '"']).filter(|word| !word.is_empty());
                let words = words.map(|word| match known.iter().find(|one| one.eq_ignore_ascii_case(word)) {
                    Some(one) => Ok((*one).into()),
                    None if known.is_empty() && is_channel(word) => Ok(word.to_owned().into()),
                    None => Err(format!("cannot be {word}")),
                });
                words.collect::<Result<_, _>>().map(Value::Words)
            }
        }
    }

    /// Does what the command line says.
    pub(super) fn obey(&mut self, line: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.enter(Mode::Normal, window, cx);
        self.follow_line(line, window, cx);
    }

    /// Does what a line says, whatever the viewer is typing.
    pub(super) fn follow_line(&mut self, line: &str, window: &mut Window, cx: &mut Context<Self>) {
        let line = line.trim().trim_start_matches(':').to_owned();
        let (first, rest) = line.split_once(' ').map_or((line.as_str(), ""), |(first, rest)| (first, rest.trim()));
        match first {
            "" => {}
            "q!" | "qa!" | "quit!" => cx.quit(),
            "q" | "qa" => self.quit(window, cx),
            "close-window" => {
                self.detach(cx);
                window.remove_window();
            }
            "reload" => {
                self.setup.reload();
                self.follow_settings(window, cx);
            }
            "open" | "o" | "e" if is_channel(rest) => self.go_to(&rest.to_lowercase(), window, cx),
            "highlight" | "hide" | "mention" => self.add_filter(&line, cx),
            "website-token" if rest.is_empty() => self.ask(Ask::WebsiteToken, "", window, cx),
            "website-token" => self.use_website_token(rest, cx),
            _ if let Some((setting, text)) = setting_in(&line) => match self.value_for(setting, text) {
                Ok(value) => self.choose(setting, Some(value), window, cx),
                Err(problem) => self.refuse(format!("{first} {problem}"), cx),
            },
            _ => match Command::named(&line) {
                Some(command) => self.do_now(command, window, cx),
                None if matching_commands(first).first().is_some_and(|name| name.starts_with(first)) => {
                    let name = matching_commands(first)[0].clone();
                    match Command::named(&name) {
                        Some(command) => self.do_now(command, window, cx),
                        None => self.refuse(format!("{name} needs a value"), cx),
                    }
                }
                None => self.refuse(format!("There is no command {first}"), cx),
            },
        }
    }

    /// Asks for a text on behalf of a page. `text` is what is there to change.
    pub(super) fn ask(&mut self, ask: Ask, text: impl Into<SharedString>, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = match &ask {
            Ask::Setting(setting) => setting.name,
            Ask::Option => "Search",
            Ask::Filter => "",
            Ask::Note(_) => "Note",
            Ask::Recordings => "Search",
            Ask::WebsiteToken => "Website token",
        };
        let text = text.into();
        self.text_before = text.clone();
        let is_secret = matches!(ask, Ask::WebsiteToken);
        self.enter(Mode::Asking, window, cx);
        self.ask = Some(ask);
        self.input().clone().update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
            input.set_value(text, window, cx);
            input.set_masked(is_secret, window, cx);
        });
    }

    /// Leaves the line for text because the viewer clicked beside it. A value that was typed counts, as in any form.
    pub(super) fn leave_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input().read(cx).value();
        let is_value = matches!(self.ask, Some(Ask::Setting(_) | Ask::Note(_) | Ask::Recordings | Ask::WebsiteToken));
        if self.mode == Mode::Asking && is_value && text != self.text_before {
            return self.answer(&text, window, cx);
        }
        self.ask = None;
        self.enter(Mode::Normal, window, cx);
    }

    /// Takes the answer to what a page asked for.
    pub(super) fn answer(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = text.trim();
        let ask = self.ask.take();
        self.enter(Mode::Normal, window, cx);
        match ask {
            Some(Ask::Setting(setting)) => {
                let value = (!text.is_empty()).then(|| self.value_for(setting, text)).transpose();
                match value {
                    Ok(value) => self.choose(setting, value, window, cx),
                    Err(problem) => self.refuse(format!("{} {problem}", setting.name), cx),
                }
            }
            Some(Ask::WebsiteToken) => self.use_website_token(text, cx),
            Some(Ask::Recordings) => self.search_library(text, cx),
            Some(Ask::Filter) if !text.is_empty() => {
                if let Some(Page::Options(options)) = &self.page {
                    let line = options.filter_about(text);
                    self.add_filter(&line, cx);
                }
            }
            Some(Ask::Note(chatter)) => {
                let notes = &mut self.memory.now.notes;
                if text.is_empty() {
                    notes.remove(&chatter)
                } else {
                    notes.insert(chatter, text.to_owned())
                };
            }
            _ => {}
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::app::trial::Trial;

    #[gpui::test]
    fn enter_takes_what_is_highlighted(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry"], cx);
        trial.press(": g . l i m i t Enter");
        let after = trial.app(|app, _, cx| (app.mode, app.input().read(cx).value()));
        assert_eq!(after, (Mode::Commanding, "recording.limit ".into()));
    }

    #[gpui::test]
    fn words_can_be_typed_as_people_write_them(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &[], cx);
        for (setting, text, words) in [
            (&settings::ALWAYS, "Ferry, harbor lighthouse ,", &["ferry", "harbor", "lighthouse"][..]),
            (&settings::ALWAYS, "\"ferry\" \"harbor\"", &["ferry", "harbor"]),
            (&settings::ALWAYS, "ferry twitch.tv/harbor", &["ferry", "harbor"]),
            (&settings::EMOTES_FROM, "bttv 7TV", &["BTTV", "7TV"]),
            (&settings::EMOTES_FROM, "bttv 8tv", &["BTTV", "7TV"]),
        ] {
            for is_command in [true, false] {
                let chosen = trial.app(|app, window, cx| {
                    if is_command {
                        app.obey(&format!("{} {text}", setting.path), window, cx);
                    } else {
                        app.ask(Ask::Setting(setting), "", window, cx);
                        app.answer(text, window, cx);
                    }
                    app.setup.settings.words(setting)
                });
                assert_eq!(chosen, words, "{text}");
            }
        }
    }

    #[test]
    fn commands_are_found_by_their_start_first() {
        let found = matching_commands("rec");
        assert_eq!(found[0], "record");
        assert!(found.iter().any(|name| name == "auto-record"));
        assert!(matching_commands("video.d").iter().any(|name| name == "video.delay"));
    }

    #[test]
    fn values_are_found_in_any_case() {
        let themes = || ["paper", "quiet", "roomy", "terminal"].map(SharedString::from).to_vec();
        assert_eq!(matching_values("Qu", themes()), ["quiet"]);
        assert_eq!(matching_values("r", themes()), ["roomy", "paper", "terminal"]);
        assert_eq!(matching_values("", themes()).len(), 4);
        assert_eq!(
            setting_in("theme.name  Quiet").map(|(setting, rest)| (setting.path, rest)),
            Some(("theme.name", "Quiet"))
        );
        assert!(setting_in("theme.name").is_none() && setting_in("record now").is_none());
    }

    #[test]
    fn a_channel_has_few_kinds_of_letters() {
        assert!(is_channel("night_ferry42"));
        assert!(!is_channel("") && !is_channel("a b") && !is_channel("ä") && !is_channel(&"a".repeat(26)));
    }
}
