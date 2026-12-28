//! What the viewer can choose: every option, the file with the choices, and changing one of them.

use std::collections::HashMap;
use std::path::Path;
use std::{fs, io};

use gpui::{Global, SharedString};
use kdl::{KdlDocument, KdlEntry, KdlNode, KdlValue};

use crate::file::{File, Mistake, number};

/// An option.
pub struct Setting {
    /// Its name in the file.
    pub path: &'static str,
    /// Its name on the page.
    pub name: &'static str,
    /// What can be chosen.
    pub kind: Kind,
    /// Whether it shows only among all options.
    pub is_advanced: bool,
}

/// What can be chosen, and what counts until somebody does.
#[derive(Clone, Copy)]
pub enum Kind {
    /// On or off.
    Switch(bool),
    /// One of several words.
    Choice(&'static str, &'static [&'static str]),
    /// A number with its unit, between the least and the most, in steps.
    Amount(f64, &'static str, [f64; 3]),
    /// Any text.
    Text(&'static str),
    /// Any number of words.
    Words(&'static [&'static str]),
}

/// A choice.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// On or off.
    Switch(bool),
    /// A number.
    Amount(f64),
    /// A word or text.
    Text(SharedString),
    /// Any number of words.
    Words(Vec<SharedString>),
}

const fn setting(path: &'static str, name: &'static str, kind: Kind) -> Setting {
    Setting { path, name, kind, is_advanced: false }
}

const fn advanced(path: &'static str, name: &'static str, kind: Kind) -> Setting {
    Setting { path, name, kind, is_advanced: true }
}

/// What a value is called that comes from the look until the viewer changes it.
pub const AS_THE_LOOK: &str = "as the look";

/// What a value is called that comes from the layout until the viewer changes it.
pub const AS_THE_LAYOUT: &str = "as the layout";

/// The word for a layout or look that nobody chose.
pub const NONE: &str = "none";

/// Declares options as constants, and the list of all pages with them.
macro_rules! pages {
    ($($page:literal { $($heading:literal { $($name:ident = $make:ident($($argument:expr),* $(,)?);)* })* })*) => {
        $($($(
            #[doc = concat!("The option on the page ", $page, ".")]
            pub static $name: Setting = $make($($argument),*);
        )*)*)*

        /// All options by page and heading.
        pub static PAGES: &[(&str, &[(&str, &[&Setting])])] =
            &[$(($page, &[$(($heading, &[$(&$name),*])),*])),*];
    };
}

pages! {
    "Keys" {
        "" {
            KEY_SET = setting("keys.set", "Key set", Kind::Choice("vim", &["familiar", "vim"]));
            KEY_MENU = setting("keys.menu", "Key menu", Kind::Switch(true));
            KEY_MENU_DELAY = advanced("keys.menu-delay", "Key menu after", Kind::Amount(400.0, "ms", [0.0, 2000.0, 100.0]));
            KEY_TIMEOUT = advanced("keys.timeout", "Forget half-typed keys after", Kind::Amount(0.0, "ms", [0.0, 10000.0, 200.0]));
            MEDIA_KEYS = setting("keys.media", "Media keys", Kind::Switch(true));
        }
    }
    "Look" {
        "" {
            LOOK = setting("look.name", "Look", Kind::Choice("quiet", &[]));
            NIGHT_LOOK = setting("look.at-night", "At night", Kind::Choice("the same", &["the same"]));
            FONT = setting("look.font", "Text font", Kind::Text(AS_THE_LOOK));
            NAMES_FONT = advanced("look.names-font", "Name font", Kind::Text(AS_THE_LOOK));
            TEXT_SIZE = setting("look.text-size", "Text size", Kind::Amount(0.0, "px", [9.0, 28.0, 0.5]));
            PALETTE = setting("look.palette", "Color scheme", Kind::Text(NONE));
        }
    }
    "Layout" {
        "" {
            WIDE_LAYOUT = setting("layout.wide", "Wide windows", Kind::Choice("strip", &[]));
            TALL_LAYOUT = setting("layout.tall", "Tall windows", Kind::Choice("the same", &["the same"]));
            VERY_WIDE_LAYOUT = setting("layout.very-wide", "Very wide windows", Kind::Choice("the same", &["the same"]));
            SMALL_LAYOUT = setting("layout.small", "Small windows", Kind::Choice("tile", &["the same"]));
        }
        "Panes" {
            CHAT_WIDTH = setting("chat.width", "Chat width", Kind::Amount(0.0, "px", [240.0, 720.0, 20.0]));
            CHAT_OPACITY = setting("chat.opacity", "Chat opacity over video", Kind::Amount(0.0, "%", [0.0, 100.0, 5.0]));
            CHAT_SIDE = setting("chat.side", "Chat side", Kind::Choice(AS_THE_LAYOUT, &[AS_THE_LAYOUT, "left", "right"]));
            STATUS_LINE = setting("layout.status-line", "Status line", Kind::Choice(AS_THE_LAYOUT, &[AS_THE_LAYOUT, "always", "on a key press", "never"]));
            REMEMBER_TABS = setting("layout.remember", "Reopen tabs", Kind::Switch(true));
        }
    }
    "Chat" {
        "Text" {
            TIMESTAMPS = setting("chat.timestamps", "Timestamps", Kind::Choice(AS_THE_LOOK, &[AS_THE_LOOK, "off", "24 h", "12 h"]));
            NAME_COLORS = setting("chat.names", "Name colors", Kind::Choice("readable", &["readable", "as chosen", "none"]));
            EMOTE_SIZE = setting("chat.emote-size", "Emote size", Kind::Amount(0.0, "px", [14.0, 72.0, 2.0]));
            TINT_ROWS = setting("chat.tint-rows", "Tint every other message", Kind::Choice(AS_THE_LOOK, &[AS_THE_LOOK, "on", "off"]));
            ROW_GAP = advanced("chat.row-gap", "Message spacing", Kind::Amount(0.0, "px", [0.0, 12.0, 0.5]));
            BADGE_SIZE = advanced("chat.badge-size", "Badge size", Kind::Amount(0.0, "px", [10.0, 36.0, 1.0]));
        }
        "Messages" {
            DELETED = setting("chat.deleted", "Deleted messages", Kind::Choice("struck through", &["struck through", "hidden", "unchanged"]));
            EMOTES_FROM = setting("chat.emotes", "Emotes", Kind::Words(&["7TV", "BTTV", "FFZ"]));
            ANIMATE = setting("chat.animate", "Animated emotes", Kind::Switch(true));
            LAST_READ = setting("chat.last-read", "Last read line", Kind::Switch(true));
            KEPT_MESSAGES = advanced("chat.keep", "Messages kept", Kind::Amount(5000.0, "", [500.0, 20000.0, 500.0]));
        }
        "History" {
            HISTORY = setting("chat.history", "Recent messages, from robotty.de", Kind::Switch(false));
            HISTORY_ADDRESS = advanced("chat.history-address", "Address", Kind::Text("recent-messages.robotty.de"));
        }
        "All chats" {
            SHARED_LIMIT = setting("chat.shared-limit", "Most messages per channel", Kind::Amount(2.0, "a second", [1.0, 20.0, 1.0]));
        }
    }
    "Badges" {
        "" {
            BADGES = setting("badges.all", "Badges", Kind::Switch(true));
        }
        "From Twitch" {
            BADGE_BROADCASTER = setting("badges.broadcaster", "Broadcaster", Kind::Switch(true));
            BADGE_MODERATOR = setting("badges.moderator", "Moderator", Kind::Switch(true));
            BADGE_VIP = setting("badges.vip", "VIP", Kind::Switch(true));
            BADGE_SUBSCRIBER = setting("badges.subscriber", "Subscriber and founder", Kind::Switch(true));
            BADGE_BITS = setting("badges.bits", "Bits", Kind::Switch(true));
            BADGE_GIFTS = setting("badges.gifts", "Gifted subscriptions", Kind::Switch(true));
            BADGE_PREDICTIONS = setting("badges.predictions", "Predictions", Kind::Switch(true));
            BADGE_PARTNER = setting("badges.partner", "Verified", Kind::Switch(true));
            BADGE_PRIME = setting("badges.prime", "Prime and Turbo", Kind::Switch(true));
            BADGE_QUIET = setting("badges.quiet", "No sound or video", Kind::Switch(true));
            BADGE_STAFF = setting("badges.staff", "Twitch staff", Kind::Switch(true));
            BADGE_EVENTS = setting("badges.events", "Games and events", Kind::Switch(true));
        }
        "From other services" {
            BADGE_7TV = setting("badges.7tv", "7TV", Kind::Switch(true));
            BADGE_BTTV = setting("badges.bttv", "BetterTTV", Kind::Switch(true));
            BADGE_FFZ = setting("badges.ffz", "FrankerFaceZ", Kind::Switch(true));
            BADGE_CHATTERINO = setting("badges.chatterino", "Chatterino", Kind::Switch(true));
        }
    }
    "Filters" {}
    "Video" {
        "Picture" {
            QUALITY = setting("video.quality", "Quality", Kind::Choice("best", &["best", "1080p", "720p", "480p"]));
            WARM = setting("video.warm", "Channels kept ready", Kind::Amount(5.0, "", [0.0, 8.0, 1.0]));
            SHARPEN_AFTER = setting("video.sharpen-after", "Full quality after", Kind::Amount(300.0, "ms", [0.0, 2000.0, 100.0]));
            DELAY = setting("video.delay", "Delay", Kind::Amount(12.0, "s", [4.0, 30.0, 1.0]));
            REWIND = setting("video.rewind", "Rewind", Kind::Amount(30.0, "min", [0.0, 120.0, 10.0]));
        }
        "Sound" {
            VOLUME = setting("video.volume", "Starting volume", Kind::Amount(50.0, "%", [0.0, 100.0, 5.0]));
            LOUDNESS = setting("video.loudness", "Even out loudness", Kind::Choice("off", &["off", "light", "strong"]));
        }
    }
    "Recording" {
        "" {
            RECORDINGS = setting("recording.folder", "Folder", Kind::Text("~/Videos/recordings"));
            LIMIT = setting("recording.limit", "Use at most", Kind::Amount(100.0, "GB", [10.0, 2000.0, 10.0]));
            FLOOR = setting("recording.keep-free", "Always leave free", Kind::Amount(20.0, "GB", [5.0, 500.0, 5.0]));
            WHEN_FULL = setting("recording.when-full", "When full", Kind::Choice("stop", &["stop", "delete the oldest"]));
            WARN = setting("recording.warn", "Warn before full", Kind::Amount(60.0, "min", [10.0, 240.0, 10.0]));
            ALWAYS = setting("recording.always", "Always record", Kind::Words(&[]));
            AUTOSTART = setting("recording.start-with-computer", "Start with the computer", Kind::Switch(false));
            STAY_AWAKE = advanced("recording.stay-awake", "Keep the computer awake", Kind::Switch(true));
            RECORD_CHAT = setting("recording.chat", "Record chat", Kind::Switch(true));
        }
        "Clips" {
            CLIP_LENGTH = setting("clips.length", "Clip length", Kind::Amount(30.0, "s", [10.0, 120.0, 2.0]));
            CLIP_MP4 = setting("clips.mp4", "Save as MP4", Kind::Switch(true));
        }
    }
    "Alerts" {
        "" {
            DESKTOP = setting("alerts.desktop", "Desktop notifications", Kind::Switch(true));
            ONLY_AWAY = setting("alerts.away", "Only when away", Kind::Switch(true));
        }
        "Mentions" {
            MENTION_ALERTS = setting("alerts.mentions", "Mentions", Kind::Choice("all open channels", &["all open channels", "the current one", NONE]));
            ALERT_SOUND = setting("alerts.sound", "Sound", Kind::Choice(NONE, &[NONE, "chime", "knock"]));
        }
        "Channels" {
            ALERT_LIVE = setting("alerts.live", "Goes live", Kind::Words(&[]));
            ALERT_GAME = setting("alerts.game", "Changes game", Kind::Words(&[]));
        }
    }
    "Account" {
        "" {
            CLIENT = advanced("account.client-id", "Client ID", Kind::Text(include_str!("../files/client-id").trim_ascii()));
        }
    }
    "Files" {}
}

/// All options, page by page.
pub fn all() -> impl Iterator<Item = &'static Setting> {
    PAGES.iter().flat_map(|(_, headings)| *headings).flat_map(|(_, settings)| *settings).copied()
}

impl Setting {
    /// What counts until the viewer chooses something.
    pub fn usual(&self) -> Value {
        match self.kind {
            Kind::Switch(is_on) => Value::Switch(is_on),
            Kind::Choice(word, _) | Kind::Text(word) => Value::Text(word.into()),
            Kind::Amount(amount, ..) => Value::Amount(amount),
            Kind::Words(words) => Value::Words(words.iter().map(|word| (*word).into()).collect()),
        }
    }

    /// Reads a choice from the values in a file.
    fn read(&self, values: &[&KdlValue]) -> Result<Value, String> {
        let first = values.first().copied();
        let word = || first.and_then(KdlValue::as_string);
        match self.kind {
            Kind::Switch(_) => first.and_then(KdlValue::as_bool).map(Value::Switch).ok_or("is #true or #false".into()),
            Kind::Amount(_, unit, [least, most, _]) => first
                .and_then(number)
                .map(f64::from)
                .filter(|amount| (least..=most).contains(amount))
                .map(Value::Amount)
                .ok_or_else(|| format!("is a number from {least} to {most} {unit}").trim_end().to_owned()),
            // The names of looks and layouts are known only once their files are read.
            Kind::Choice(_, words) => word()
                .filter(|word| words.len() < 2 || words.contains(word))
                .map(|word| Value::Text(word.to_owned().into()))
                .ok_or_else(|| format!("is one of {}", words.join(", "))),
            Kind::Text(_) => word().map(|word| Value::Text(word.to_owned().into())).ok_or("is a text".into()),
            Kind::Words(_) => {
                let words = values.iter().map(|value| value.as_string().map(|word| word.to_owned().into()));
                words.collect::<Option<_>>().map(Value::Words).ok_or("is a row of texts".into())
            }
        }
    }

    /// The line of the file that says this.
    pub fn line(&self, value: &Value) -> String {
        node(self, value).to_string().trim().to_owned()
    }
}

fn node(setting: &Setting, value: &Value) -> KdlNode {
    let mut node = KdlNode::new(setting.path);
    let mut push = |value: KdlValue| node.push(KdlEntry::new(value));
    match value {
        Value::Switch(is_on) => push(KdlValue::Bool(*is_on)),
        Value::Amount(amount) if amount.fract() == 0.0 => push(KdlValue::Integer(*amount as i128)),
        Value::Amount(amount) => push(KdlValue::Float(*amount)),
        Value::Text(text) => push(KdlValue::String(text.to_string())),
        Value::Words(words) => words.iter().for_each(|word| push(KdlValue::String(word.to_string()))),
    }
    node.autoformat();
    node
}

/// What the viewer has chosen. Everything else is as usual.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings(HashMap<&'static str, Value>);

impl Global for Settings {}

impl Settings {
    /// Reads the choices from the text of their file.
    pub fn read(text: &str) -> Result<Self, Mistake> {
        let file = File::read(text)?;
        let mut chosen = HashMap::new();
        for node in file.document.nodes() {
            let path = node.name().value();
            let setting = all().find(|setting| setting.path == path);
            let setting = setting.ok_or_else(|| file.mistake(node, format!("there is no setting {path}")))?;
            let values: Vec<&KdlValue> = node.entries().iter().map(KdlEntry::value).collect();
            let value = setting.read(&values).map_err(|problem| file.mistake(node, format!("{path} {problem}")))?;
            chosen.insert(setting.path, value);
        }
        Ok(Self(chosen))
    }

    /// What the viewer chose for this option, if they did.
    pub fn chosen(&self, setting: &Setting) -> Option<&Value> {
        self.0.get(setting.path)
    }

    /// What counts for this option.
    pub fn value(&self, setting: &Setting) -> Value {
        self.chosen(setting).cloned().unwrap_or_else(|| setting.usual())
    }

    /// Whether this option is on.
    pub fn is_on(&self, setting: &Setting) -> bool {
        self.value(setting) == Value::Switch(true)
    }

    /// The number for this option.
    pub fn amount(&self, setting: &Setting) -> f64 {
        match self.value(setting) {
            Value::Amount(amount) => amount,
            _ => 0.0,
        }
    }

    /// The number that the viewer chose for this option, if they did.
    pub fn chosen_amount(&self, setting: &Setting) -> Option<f32> {
        self.chosen(setting).map(|_| self.amount(setting) as f32)
    }

    /// The word for this option.
    pub fn text(&self, setting: &Setting) -> SharedString {
        match self.value(setting) {
            Value::Text(text) => text,
            _ => SharedString::default(),
        }
    }

    /// The words for this option.
    pub fn words(&self, setting: &Setting) -> Vec<SharedString> {
        match self.value(setting) {
            Value::Words(words) => words,
            _ => Vec::new(),
        }
    }

    /// The address of the service with older messages, if the viewer wants them.
    pub fn past_from(&self) -> Option<SharedString> {
        self.is_on(&HISTORY).then(|| self.text(&HISTORY_ADDRESS))
    }

    /// Changes an option for now. Without a value, it is as usual again.
    pub fn choose(&mut self, setting: &Setting, value: Option<Value>) {
        match value {
            Some(value) => self.0.insert(setting.path, value),
            None => self.0.remove(setting.path),
        };
    }
}

/// Writes one choice into the settings file and leaves the rest of it alone. Without a value, its line goes.
///
/// # Errors
///
/// Fails if the file has a mistake or cannot be written.
pub fn write(file: &Path, setting: &Setting, value: Option<&Value>) -> anyhow::Result<()> {
    let text = match fs::read_to_string(file) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        text => text?,
    };
    let mut document = File::read(&text)?.document;
    write_into(&mut document, setting, value);
    replace(file, &document.to_string())?;
    Ok(())
}

fn write_into(document: &mut KdlDocument, setting: &Setting, value: Option<&Value>) {
    let place = document.nodes().iter().position(|node| node.name().value() == setting.path);
    let nodes = document.nodes_mut();
    match (place, value) {
        (Some(place), Some(value)) => {
            let mut new = node(setting, value);
            // Its format holds the comments around it.
            if let Some(format) = nodes[place].format() {
                new.set_format(format.clone());
            }
            nodes[place] = new;
        }
        (None, Some(value)) => nodes.push(node(setting, value)),
        (Some(place), None) => drop(nodes.remove(place)),
        (None, None) => {}
    }
}

/// Replaces a file in one step, so that a full disk cannot leave half of it.
///
/// # Errors
///
/// Fails if the folder cannot be written to.
pub fn replace(file: &Path, text: &str) -> io::Result<()> {
    // A link, as in a folder of dotfiles, stays one.
    let file = file.canonicalize().unwrap_or_else(|_| file.to_owned());
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    if fs::metadata(&file).is_ok_and(|old| old.permissions().readonly()) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let new = file.with_extension("new");
    fs::write(&new, text)?;
    fs::rename(new, file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_option_has_a_name_of_its_own_and_can_be_read_back() {
        let paths: std::collections::HashSet<_> = all().map(|setting| setting.path).collect();
        assert_eq!(paths.len(), all().count());
        for setting in
            all().filter(|setting| !matches!(setting.kind, Kind::Amount(usual, _, [least, ..]) if usual < least))
        {
            let usual = setting.usual();
            let settings = Settings::read(&setting.line(&usual)).expect(setting.path);
            assert_eq!(settings.chosen(setting), Some(&usual));
        }
    }

    #[test]
    fn a_wrong_value_names_its_line() {
        let mistake = Settings::read("chat.history #true\nvideo.delay 99").expect_err("too much");
        assert_eq!(mistake.to_string(), "line 2: video.delay is a number from 4 to 30 s");
        assert!(Settings::read("chat.nothing 1").is_err());
        assert!(Settings::read("chat.deleted \"gone\"").is_err());
    }

    #[test]
    fn a_change_keeps_the_rest_of_the_file() {
        let folder = std::env::temp_dir().join(format!("settings-{}", std::process::id()));
        let file = folder.join("settings.kdl");
        write(&file, &DELAY, Some(&Value::Amount(8.0))).expect("a new file");
        assert_eq!(fs::read_to_string(&file).expect("a file"), "video.delay 8\n");

        fs::write(&file, "// Mine.\nvideo.delay 8 // short\n\n// Quiet.\nalerts.desktop #false\n").expect("a file");
        write(&file, &DELAY, Some(&Value::Amount(9.0))).expect("a change");
        write(&file, &ALERT_LIVE, Some(&Value::Words(vec!["nightferry".into()]))).expect("an addition");
        let text = fs::read_to_string(&file).expect("a file");
        assert!(text.starts_with("// Mine.\nvideo.delay 9"), "{text}");
        assert!(text.contains("// Quiet.\nalerts.desktop #false\nalerts.live nightferry\n"), "{text}");

        write(&file, &DELAY, None).expect("a removal");
        let settings = Settings::read(&fs::read_to_string(&file).expect("a file")).expect("settings");
        assert_eq!((settings.amount(&DELAY), settings.is_on(&DESKTOP)), (12.0, false));
        fs::remove_dir_all(folder).expect("cleaned up");
    }
}
