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
    /// What it does, where the name does not say it.
    pub about: &'static str,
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

const fn setting(path: &'static str, name: &'static str, about: &'static str, kind: Kind) -> Setting {
    Setting { path, name, about, kind, is_advanced: false }
}

const fn advanced(path: &'static str, name: &'static str, about: &'static str, kind: Kind) -> Setting {
    Setting { path, name, about, kind, is_advanced: true }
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
            KEY_SET = setting("keys.set", "Key set", "Familiar has the keys of Twitch and Chatterino. Vim adds modes, counts and motions. A file keys.kdl changes single keys of either.", Kind::Choice("vim", &["familiar", "vim"]));
            KEY_MENU = setting("keys.menu", "Show what can follow", "After a first key such as Space, a small list shows the rest.", Kind::Switch(true));
            KEY_MENU_DELAY = advanced("keys.menu-delay", "Show it after", "", Kind::Amount(400.0, "ms", [0.0, 2000.0, 100.0]));
            KEY_TIMEOUT = advanced("keys.timeout", "Forget half-typed keys after", "With 0, they wait for you.", Kind::Amount(0.0, "ms", [0.0, 10000.0, 200.0]));
            MEDIA_KEYS = setting("keys.media", "Media keys", "They pause the picture and change the channel.", Kind::Switch(true));
        }
    }
    "Look" {
        "" {
            LOOK = setting("look.name", "Fonts, spacing and colors", "Each look is one file. Copy one to make your own.", Kind::Choice(NONE, &[]));
            NIGHT_LOOK = setting("look.at-night", "While the system is dark", "Follows the system when you choose another one here.", Kind::Choice("the same", &["the same"]));
            FONT = setting("look.font", "Text font", "", Kind::Text(AS_THE_LOOK));
            NAMES_FONT = advanced("look.names-font", "Font for names", "", Kind::Text(AS_THE_LOOK));
            TEXT_SIZE = setting("look.text-size", "Text size", "Lines grow with it.", Kind::Amount(0.0, "px", [9.0, 28.0, 0.5]));
            PALETTE = setting("look.palette", "Colors from a file", "The path of a base16 or base24 scheme. About 600 of them exist.", Kind::Text(NONE));
        }
    }
    "Layout" {
        "" {
            WIDE_LAYOUT = setting("layout.wide", "Wider than tall", "Most windows.", Kind::Choice(NONE, &[]));
            TALL_LAYOUT = setting("layout.tall", "Taller than wide", "Half a screen, or a portrait monitor.", Kind::Choice("the same", &["the same"]));
            VERY_WIDE_LAYOUT = setting("layout.very-wide", "Very wide", "From 2.4 to 1 on, such as 32:9.", Kind::Choice("the same", &["the same"]));
            SMALL_LAYOUT = setting("layout.small", "Small", "Below 800 pixels. Side panes would leave the picture almost no room there.", Kind::Choice("tile", &["the same"]));
        }
        "Panes" {
            CHAT_WIDTH = setting("chat.width", "Width of chat", "", Kind::Amount(0.0, "px", [240.0, 720.0, 20.0]));
            CHAT_OPACITY = setting("chat.opacity", "Chat over the picture", "How much of the picture it hides.", Kind::Amount(0.0, "%", [0.0, 100.0, 5.0]));
            CHAT_SIDE = setting("chat.side", "Side of chat", "", Kind::Choice(AS_THE_LAYOUT, &[AS_THE_LAYOUT, "left", "right"]));
            STATUS_LINE = setting("layout.status-line", "Line at the bottom", "It shows the mode, the quality and half-typed keys.", Kind::Choice(AS_THE_LAYOUT, &[AS_THE_LAYOUT, "always", "on a key press", "never"]));
            REMEMBER_TABS = setting("layout.remember", "Open with the tabs of last time", "", Kind::Switch(true));
        }
    }
    "Chat" {
        "Text" {
            TIMESTAMPS = setting("chat.timestamps", "Timestamps", "", Kind::Choice(AS_THE_LOOK, &[AS_THE_LOOK, "off", "24 h", "12 h"]));
            NAME_COLORS = setting("chat.names", "Colors of names", "Readable shifts a color until it stands out from the background.", Kind::Choice("readable", &["readable", "as chosen", "none"]));
            EMOTE_SIZE = setting("chat.emote-size", "Emote size", "Twitch draws them 28 px high.", Kind::Amount(0.0, "px", [14.0, 72.0, 2.0]));
            TINT_ROWS = setting("chat.tint-rows", "Tint every other message", "", Kind::Choice(AS_THE_LOOK, &[AS_THE_LOOK, "on", "off"]));
            ROW_GAP = advanced("chat.row-gap", "Space between messages", "", Kind::Amount(0.0, "px", [0.0, 12.0, 0.5]));
            BADGE_SIZE = advanced("chat.badge-size", "Badge size", "", Kind::Amount(18.0, "px", [10.0, 36.0, 1.0]));
        }
        "Messages" {
            DELETED = setting("chat.deleted", "Deleted messages", "", Kind::Choice("struck through", &["struck through", "hidden", "unchanged"]));
            EMOTES_FROM = setting("chat.emotes", "Emotes from", "Besides those of Twitch.", Kind::Words(&["7TV", "BTTV", "FFZ"]));
            ANIMATE = setting("chat.animate", "Animated emotes", "", Kind::Switch(true));
            LAST_READ = setting("chat.last-read", "Line below the last message you saw", "", Kind::Switch(true));
            KEPT_MESSAGES = advanced("chat.keep", "Messages kept per channel", "", Kind::Amount(5000.0, "", [500.0, 20000.0, 500.0]));
        }
        "On joining a channel" {
            HISTORY = setting("chat.history", "Fetch recent messages", "They come from recent-messages.robotty.de. That service is not part of Twitch and learns which channels you open.", Kind::Switch(false));
            HISTORY_ADDRESS = advanced("chat.history-address", "Address of the service", "You can run your own.", Kind::Text("recent-messages.robotty.de"));
        }
        "All chats in one" {
            SHARED_LIMIT = setting("chat.shared-limit", "At most, per channel", "Keeps a busy channel from pushing the others out.", Kind::Amount(2.0, "a second", [1.0, 20.0, 1.0]));
        }
    }
    "Badges" {
        "" {
            BADGES = setting("badges.all", "Show badges", "Switches all of them at once.", Kind::Switch(true));
        }
        "From Twitch" {
            BADGE_BROADCASTER = setting("badges.broadcaster", "Broadcaster", "", Kind::Switch(true));
            BADGE_MODERATOR = setting("badges.moderator", "Moderator", "", Kind::Switch(true));
            BADGE_VIP = setting("badges.vip", "VIP", "", Kind::Switch(true));
            BADGE_SUBSCRIBER = setting("badges.subscriber", "Subscriber and founder", "", Kind::Switch(true));
            BADGE_BITS = setting("badges.bits", "Bits", "", Kind::Switch(true));
            BADGE_GIFTS = setting("badges.gifts", "Gifted subscriptions", "", Kind::Switch(true));
            BADGE_PREDICTIONS = setting("badges.predictions", "Predictions", "", Kind::Switch(true));
            BADGE_PARTNER = setting("badges.partner", "Verified", "", Kind::Switch(true));
            BADGE_PRIME = setting("badges.prime", "Prime and Turbo", "", Kind::Switch(true));
            BADGE_QUIET = setting("badges.quiet", "Watching without sound or video", "", Kind::Switch(true));
            BADGE_STAFF = setting("badges.staff", "Twitch staff", "", Kind::Switch(true));
            BADGE_EVENTS = setting("badges.events", "Games, events and everything else", "", Kind::Switch(true));
        }
        "From other services" {
            BADGE_7TV = setting("badges.7tv", "7TV", "", Kind::Switch(true));
            BADGE_BTTV = setting("badges.bttv", "BetterTTV", "", Kind::Switch(true));
            BADGE_FFZ = setting("badges.ffz", "FrankerFaceZ", "", Kind::Switch(true));
            BADGE_CHATTERINO = setting("badges.chatterino", "Chatterino", "", Kind::Switch(true));
        }
    }
    "Filters" {}
    "Video" {
        "Picture" {
            QUALITY = setting("video.quality", "Quality", "Best is what the channel sends. More than 1080p needs the website token, under Account. Recordings take the best in any case.", Kind::Choice("best", &["best", "1080p", "720p", "480p"]));
            WARM = setting("video.warm", "Channels kept warm", "Changing to one of these shows at once. Each costs about 0.7 Mbps. The rest are chat only.", Kind::Amount(5.0, "", [0.0, 8.0, 1.0]));
            SHARPEN_AFTER = setting("video.sharpen-after", "Full quality after", "Passing a channel stays cheap.", Kind::Amount(300.0, "ms", [0.0, 2000.0, 100.0]));
            DELAY = setting("video.delay", "Delay", "Behind the newest video there is. With less than 12, ad breaks can stop the picture.", Kind::Amount(12.0, "s", [4.0, 30.0, 1.0]));
            REWIND = setting("video.rewind", "Rewind", "30 minutes at 1080p60 take about 1.7 GB of disk.", Kind::Amount(30.0, "min", [0.0, 120.0, 10.0]));
        }
        "Sound" {
            VOLUME = setting("video.volume", "Volume at the start", "", Kind::Amount(50.0, "%", [0.0, 100.0, 5.0]));
            LOUDNESS = setting("video.loudness", "Even out loudness", "Makes channels about equally loud.", Kind::Choice("off", &["off", "light", "strong"]));
        }
    }
    "Recording" {
        "" {
            RECORDINGS = setting("recording.folder", "Folder", "", Kind::Text("~/Videos/recordings"));
            LIMIT = setting("recording.limit", "Use at most", "An hour of 1080p60 takes 2.8 to 3.8 GB.", Kind::Amount(100.0, "GB", [10.0, 2000.0, 10.0]));
            FLOOR = setting("recording.keep-free", "Leave free", "On the disk, whoever fills it. This is never off.", Kind::Amount(20.0, "GB", [5.0, 500.0, 5.0]));
            WHEN_FULL = setting("recording.when-full", "When either is reached", "Deleting works like a security camera. What you keep always stays. If it brings no room, recording stops.", Kind::Choice("stop", &["stop", "delete the oldest"]));
            WARN = setting("recording.warn", "Warn me", "In the app and on your desktop, while there is still time.", Kind::Amount(60.0, "min before", [10.0, 240.0, 10.0]));
            ALWAYS = setting("recording.always", "Always record", "Starts by itself whenever one of these is live.", Kind::Words(&[]));
            AUTOSTART = setting("recording.start-with-computer", "Start with the computer", "Without a window, to record the channels above.", Kind::Switch(false));
            STAY_AWAKE = advanced("recording.stay-awake", "Keep the computer awake", "While it records, as long as it has mains power.", Kind::Switch(true));
            RECORD_CHAT = setting("recording.chat", "Record chat too", "Takes a few MB per hour.", Kind::Switch(true));
        }
        "Clips" {
            CLIP_LENGTH = setting("clips.length", "Clip the last", "", Kind::Amount(30.0, "s", [10.0, 120.0, 2.0]));
            CLIP_MP4 = setting("clips.mp4", "Save clips as MP4 too", "Other programs and sites take that file. The clip then needs its room twice.", Kind::Switch(true));
        }
    }
    "Alerts" {
        "" {
            DESKTOP = setting("alerts.desktop", "Desktop notifications", "", Kind::Switch(true));
            ONLY_AWAY = setting("alerts.away", "Only while you look at another window", "", Kind::Switch(true));
        }
        "Mentions" {
            MENTION_ALERTS = setting("alerts.mentions", "Alert me in", "", Kind::Choice("all open channels", &["all open channels", "the current one", NONE]));
            ALERT_SOUND = setting("alerts.sound", "Sound", "", Kind::Choice(NONE, &[NONE, "chime", "knock"]));
        }
        "Channels" {
            ALERT_LIVE = setting("alerts.live", "When these go live", "", Kind::Words(&[]));
            ALERT_GAME = setting("alerts.game", "When these change the game", "", Kind::Words(&[]));
        }
    }
    "Account" {
        "" {
            CLIENT = advanced("account.client-id", "Client ID", "The number under which Twitch knows this app. It is no secret.", Kind::Text(""));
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
