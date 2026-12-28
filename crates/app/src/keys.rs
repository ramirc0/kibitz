//! The keys of normal mode: counts, sequences, and an operator that waits for a motion.

use std::collections::BTreeMap;

use gpui::{Keystroke, SharedString};
use kdl::KdlValue;

use crate::file::{File, Mistake};

/// What a sequence of keys does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Goes to the next channel, or to the one with the number that was typed.
    NextChannel,
    /// Goes to the channel before this one.
    PreviousChannel,
    /// Goes to the channel that was watched before.
    LastChannel,
    /// Asks for a channel by name.
    PickChannel,
    /// Goes to the next channel in which the viewer was mentioned.
    NextMention,
    /// Keeps the picture while chat changes.
    PinPicture,
    /// Shows the picture of this chat.
    PictureHere,
    /// Closes the channel.
    CloseChannel,
    /// Opens the channel that was closed last.
    ReopenChannel,
    /// Moves the channel one place to the left.
    MoveChannelLeft,
    /// Moves the channel one place to the right.
    MoveChannelRight,
    /// Goes to a newer message.
    MessageDown,
    /// Goes to an older message.
    MessageUp,
    /// Goes half a page toward newer messages.
    MessagesDown,
    /// Goes half a page toward older messages.
    MessagesUp,
    /// Goes to the oldest message.
    OldestMessage,
    /// Goes back to the newest message, which chat then follows.
    NewestMessage,
    /// Searches chat.
    Search,
    /// Goes to the next message with the text that was searched.
    NextMatch,
    /// Goes to the message before this one with that text.
    PreviousMatch,
    /// Searches for messages of the same chatter.
    SameChatter,
    /// Copies the messages, or saves the stretch of video, that the motion after it covers.
    Copy,
    /// Starts to write.
    Write,
    /// Starts to answer this message.
    Reply,
    /// Closes what is open and follows chat again.
    Normal,
    /// Goes back by 5 seconds.
    Back,
    /// Goes ahead by 5 seconds.
    Ahead,
    /// Goes back by a minute.
    BackAMinute,
    /// Goes ahead by a minute.
    AheadAMinute,
    /// Goes to the oldest moment that is in memory.
    OldestMoment,
    /// Goes back to what is live.
    Live,
    /// Marks this moment with the letter that is typed after it.
    Mark,
    /// Goes to the moment that was marked with the letter after it.
    GoToMark,
    /// Saves the last 30 seconds.
    Clip,
    /// Stays only a few seconds behind live, or as far as usual again.
    ShortDelay,
    /// Shows the last channel small over the picture, or no longer.
    SecondPicture,
    /// Shows or hides the list of channels.
    ChannelList,
    /// Plays the stream from ten seconds before this message.
    PlayFromMessage,
    /// Pauses, or goes on.
    Pause,
    /// Turns the sound off or on.
    Mute,
    /// Turns the sound up.
    Louder,
    /// Turns the sound down.
    Quieter,
    /// Starts or stops a recording.
    Record,
    /// Fills the screen, or leaves it.
    Fullscreen,
    /// Shows or hides chat.
    Chat,
    /// Shows or hides the numbers of the player.
    Stats,
    /// Shows or hides the list of keys.
    Help,
    /// Changes to the next look.
    NextLook,
    /// Goes to the channel at this place, counted from one.
    Channel(usize),
    /// Shows the messages that mention the viewer.
    Mentions,
    /// Shows what was recorded.
    Recordings,
    /// Records this channel whenever it is live, or no longer.
    AlwaysRecord,
    /// Says when this channel goes live, or no longer.
    AlertAbout,
    /// Shows the page with all options.
    Settings,
    /// Signs in to Twitch.
    SignIn,
    /// Opens the page of this channel on Twitch.
    OpenOnTwitch,
    /// Opens the link in this message.
    OpenLink,
    /// Goes to the channel of the last alert.
    LatestAlert,
    /// Starts to pick messages, for the next `y`.
    PickMessages,
    /// Starts to pick a stretch of video, for the next `y`.
    PickMoments,
    /// Copies the message with the cursor.
    CopyMessage,
    /// Shows who wrote this message.
    Chatter,
    /// Puts a label on everything that can be clicked.
    Labels,
    /// Asks for a command by its name.
    ByName,
    /// Gives the keys to the next chat on screen.
    NextChat,
    /// Does nothing. It takes a key away from the set.
    Nothing,
    /// Changes to the layout with this name.
    Layout(SharedString),
}

/// The commands, their names in the file, and what they do in a word or two. Layouts are commands too, with the name of the layout behind.
const COMMANDS: [(&str, Command, &str); 65] = [
    ("next-channel", Command::NextChannel, "next channel"),
    ("previous-channel", Command::PreviousChannel, "previous channel"),
    ("last-channel", Command::LastChannel, "last channel"),
    ("pick-channel", Command::PickChannel, "go to a channel"),
    ("next-mention", Command::NextMention, "next mention"),
    ("pin-picture", Command::PinPicture, "pin the picture"),
    ("picture-here", Command::PictureHere, "picture here"),
    ("close-channel", Command::CloseChannel, "close"),
    ("reopen-channel", Command::ReopenChannel, "reopen"),
    ("move-channel-left", Command::MoveChannelLeft, "move tab left"),
    ("move-channel-right", Command::MoveChannelRight, "move tab right"),
    ("message-down", Command::MessageDown, "newer message"),
    ("message-up", Command::MessageUp, "older message"),
    ("messages-down", Command::MessagesDown, "half a page down"),
    ("messages-up", Command::MessagesUp, "half a page up"),
    ("oldest-message", Command::OldestMessage, "oldest message"),
    ("newest-message", Command::NewestMessage, "newest message"),
    ("search", Command::Search, "search"),
    ("next-match", Command::NextMatch, "next match"),
    ("previous-match", Command::PreviousMatch, "previous match"),
    ("same-chatter", Command::SameChatter, "same chatter"),
    ("copy", Command::Copy, "copy"),
    ("write", Command::Write, "write"),
    ("reply", Command::Reply, "reply"),
    ("normal", Command::Normal, "back to normal"),
    ("back", Command::Back, "back 5 s"),
    ("ahead", Command::Ahead, "ahead 5 s"),
    ("back-a-minute", Command::BackAMinute, "back 1 min"),
    ("ahead-a-minute", Command::AheadAMinute, "ahead 1 min"),
    ("oldest-moment", Command::OldestMoment, "oldest moment"),
    ("live", Command::Live, "live"),
    ("mark", Command::Mark, "mark"),
    ("go-to-mark", Command::GoToMark, "go to mark"),
    ("clip", Command::Clip, "clip"),
    ("short-delay", Command::ShortDelay, "short delay"),
    ("second-picture", Command::SecondPicture, "second picture"),
    ("channel-list", Command::ChannelList, "channel list"),
    ("play-from-message", Command::PlayFromMessage, "play from here"),
    ("pause", Command::Pause, "pause"),
    ("mute", Command::Mute, "mute"),
    ("louder", Command::Louder, "louder"),
    ("quieter", Command::Quieter, "quieter"),
    ("record", Command::Record, "record"),
    ("fullscreen", Command::Fullscreen, "fullscreen"),
    ("chat", Command::Chat, "chat"),
    ("stats", Command::Stats, "stats"),
    ("help", Command::Help, "all keys"),
    ("next-look", Command::NextLook, "next look"),
    ("mentions", Command::Mentions, "mentions"),
    ("recordings", Command::Recordings, "recordings"),
    ("always-record", Command::AlwaysRecord, "always record"),
    ("alert-about", Command::AlertAbout, "alert when live"),
    ("settings", Command::Settings, "settings"),
    ("sign-in", Command::SignIn, "sign in"),
    ("open-on-twitch", Command::OpenOnTwitch, "open on Twitch"),
    ("open-link", Command::OpenLink, "open link"),
    ("latest-alert", Command::LatestAlert, "last alert"),
    ("pick-messages", Command::PickMessages, "select messages"),
    ("pick-moments", Command::PickMoments, "select video"),
    ("copy-message", Command::CopyMessage, "copy message"),
    ("chatter", Command::Chatter, "user card"),
    ("labels", Command::Labels, "labels"),
    ("command-line", Command::ByName, "command"),
    ("next-chat", Command::NextChat, "next chat"),
    ("nothing", Command::Nothing, "nothing"),
];

/// The commands that the list of all keys shows, in groups.
pub const GROUPS: [(&str, &[Command]); 4] = [
    (
        "Channels",
        &[
            Command::PickChannel,
            Command::NextChannel,
            Command::PreviousChannel,
            Command::LastChannel,
            Command::NextMention,
            Command::CloseChannel,
            Command::ReopenChannel,
            Command::MoveChannelLeft,
            Command::MoveChannelRight,
            Command::PinPicture,
            Command::PictureHere,
        ],
    ),
    (
        "Video",
        &[
            Command::Back,
            Command::Ahead,
            Command::BackAMinute,
            Command::AheadAMinute,
            Command::Live,
            Command::Pause,
            Command::Record,
            Command::Clip,
            Command::PickMoments,
            Command::Mark,
            Command::GoToMark,
            Command::SecondPicture,
            Command::Fullscreen,
            Command::Mute,
            Command::Louder,
            Command::Quieter,
            Command::Stats,
        ],
    ),
    (
        "Chat",
        &[
            Command::Write,
            Command::Reply,
            Command::MessageDown,
            Command::MessageUp,
            Command::NewestMessage,
            Command::OldestMessage,
            Command::Search,
            Command::NextMatch,
            Command::PreviousMatch,
            Command::PlayFromMessage,
            Command::Chatter,
            Command::SameChatter,
            Command::Copy,
            Command::PickMessages,
            Command::OpenLink,
            Command::NextChat,
            Command::Chat,
        ],
    ),
    (
        "App",
        &[
            Command::Mentions,
            Command::Recordings,
            Command::AlwaysRecord,
            Command::AlertAbout,
            Command::LatestAlert,
            Command::ChannelList,
            Command::Labels,
            Command::ByName,
            Command::Settings,
            Command::SignIn,
            Command::Help,
        ],
    ),
];

impl Command {
    /// The command with this name, such as `record`, `layout rail` or `channel 3`.
    pub fn named(name: &str) -> Option<Self> {
        match name.split_once(' ') {
            Some(("layout", layout)) => return Some(Self::Layout(layout.to_owned().into())),
            Some(("channel", number)) => return number.parse().ok().map(Self::Channel),
            _ => {}
        }
        COMMANDS.iter().find(|(known, ..)| *known == name).map(|(_, command, _)| command.clone())
    }

    /// The names of all commands that need nothing else.
    pub fn names() -> impl Iterator<Item = &'static str> {
        COMMANDS.iter().map(|(name, ..)| *name)
    }

    /// Its name in the file.
    pub fn name(&self) -> String {
        match self {
            Self::Layout(layout) => format!("layout {layout}"),
            Self::Channel(number) => format!("channel {number}"),
            _ => COMMANDS.iter().find(|(_, known, _)| known == self).map_or("", |(name, ..)| name).to_owned(),
        }
    }

    /// What it does, in a word or two.
    pub fn does(&self) -> SharedString {
        match COMMANDS.iter().find(|(_, known, _)| known == self) {
            Some((_, _, does)) => (*does).into(),
            None => self.name().into(),
        }
    }

    /// Whether `y` can take it as a motion.
    fn is_motion(&self) -> bool {
        matches!(
            self,
            Self::MessageDown
                | Self::MessageUp
                | Self::MessagesDown
                | Self::MessagesUp
                | Self::OldestMessage
                | Self::NewestMessage
                | Self::Back
                | Self::BackAMinute
                | Self::OldestMoment
                | Self::GoToMark
        )
    }

    /// Whether a letter has to follow.
    fn takes_letter(&self) -> bool {
        matches!(self, Self::Mark | Self::GoToMark)
    }
}

/// A complete command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Order {
    /// What to do.
    pub command: Command,
    /// The number that was typed, if there was one.
    pub count: Option<usize>,
    /// Whether to copy what the motion covers and not go there.
    pub copies: bool,
    /// The letter behind a command that takes one.
    pub letter: Option<char>,
}

/// What the keys so far mean.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reading {
    /// More keys are needed.
    Waiting,
    /// No command starts like this.
    Unknown,
    /// A complete command.
    Complete(Order),
}

/// Which keys do what.
#[derive(Clone, Debug, Default)]
pub struct Keys(BTreeMap<Vec<String>, Command>);

impl Keys {
    /// Reads the keys from the text of their file.
    pub fn read(text: &str) -> Result<Self, Mistake> {
        let file = File::read(text)?;
        let mut keys: BTreeMap<Vec<String>, Command> = BTreeMap::new();
        for node in file.document.nodes() {
            let typed: Vec<String> = node.name().value().split(' ').map(str::to_owned).collect();
            let name = node.get(0).and_then(|value| value.as_string());
            let name = name.ok_or_else(|| file.mistake(node, "a key needs the name of a command"))?;
            let command = match node.get(1) {
                Some(KdlValue::String(rest)) => Command::named(&format!("{name} {rest}")),
                Some(rest) => Command::named(&format!("{name} {rest}")),
                None => Command::named(name),
            };
            let command = command.ok_or_else(|| file.mistake(node, format!("there is no command {name}")))?;
            // Nothing has to wait for a timeout when no sequence is the beginning of another one.
            if let Some(other) = keys.keys().find(|other| other.starts_with(&typed) || typed.starts_with(other)) {
                return Err(file.mistake(node, format!("it collides with {:?}", other.join(" "))));
            }
            if typed[0].starts_with(|first: char| ('1'..='9').contains(&first)) {
                return Err(file.mistake(node, "a digit is always part of a count"));
            }
            keys.insert(typed, command);
        }
        Ok(Self(keys))
    }

    /// The same keys with `changes`. These win over all keys that they collide with.
    pub fn changed_by(&self, changes: &Self) -> Self {
        let mut keys = self.0.clone();
        keys.retain(|typed, _| !changes.0.keys().any(|new| new.starts_with(typed) || typed.starts_with(new)));
        keys.extend(changes.0.clone());
        keys.retain(|_, command| *command != Command::Nothing);
        Self(keys)
    }

    /// Whether these keys are the ones that copy what a motion covers.
    pub fn copies(&self, typed: &[String]) -> bool {
        self.0.get(typed) == Some(&Command::Copy)
    }

    /// Says what the keys that were typed so far mean.
    pub fn reading(&self, typed: &[String]) -> Reading {
        let (count, rest) = split_count(typed);
        let with_letter = self.0.iter().find(|(keys, command)| command.takes_letter() && rest.starts_with(keys));
        if let Some((keys, command)) = with_letter {
            let mut letters = rest[keys.len()..].iter().flat_map(|key| key.chars());
            return match (letters.next(), letters.next()) {
                (None, _) => Reading::Waiting,
                (letter, None) => Reading::Complete(Order { command: command.clone(), count, copies: false, letter }),
                _ => Reading::Unknown,
            };
        }
        match self.0.range(rest.to_vec()..).next() {
            _ if rest.is_empty() => Reading::Waiting,
            Some((keys, command)) if keys == rest && *command == Command::Copy => Reading::Waiting,
            Some((keys, command)) if keys == rest => {
                Reading::Complete(Order { command: command.clone(), count, copies: false, letter: None })
            }
            Some((keys, _)) if keys.starts_with(rest) => Reading::Waiting,
            _ => self.copied(count, rest),
        }
    }

    /// Reads `y` with its motion. A count may stand before either of them.
    fn copied(&self, count: Option<usize>, typed: &[String]) -> Reading {
        let operator = self.0.iter().find(|(keys, command)| **command == Command::Copy && typed.starts_with(keys));
        let Some((operator, _)) = operator else { return Reading::Unknown };
        let motion = &typed[operator.len()..];
        let (own_count, own_keys) = split_count(motion);
        let count = own_count.or(count);
        if own_keys == operator {
            return Reading::Complete(Order { command: Command::Copy, count, copies: true, letter: None });
        }
        match self.reading(motion) {
            Reading::Complete(order) if order.command.is_motion() => {
                Reading::Complete(Order { count, copies: true, ..order })
            }
            Reading::Complete(_) => Reading::Unknown,
            other => other,
        }
    }

    /// The keys that can come after those that were typed, and their commands.
    pub fn following(&self, typed: &[String]) -> Vec<(String, Command)> {
        let (_, rest) = split_count(typed);
        let longer = self.0.iter().filter(|(keys, _)| !rest.is_empty() && keys.len() > rest.len());
        longer
            .filter(|(keys, _)| keys.starts_with(rest))
            .map(|(keys, command)| (keys[rest.len()..].join(" "), command.clone()))
            .collect()
    }

    /// The first keys that lead to a command.
    pub fn key_for(&self, wanted: &Command) -> Option<String> {
        self.keys_for(wanted).next()
    }

    /// All keys that lead to a command.
    pub fn keys_for(&self, wanted: &Command) -> impl Iterator<Item = String> {
        self.0.iter().filter(move |(_, command)| *command == wanted).map(|(keys, _)| keys.join(" "))
    }

    /// All keys and the names of their commands.
    pub fn all(&self) -> impl Iterator<Item = (String, String)> {
        self.0.iter().map(|(keys, command)| (keys.join(" "), command.name()))
    }
}

/// Splits the number at the start from the keys after it.
fn split_count(typed: &[String]) -> (Option<usize>, &[String]) {
    let is_digit = |key: &String| key.len() == 1 && key.as_bytes()[0].is_ascii_digit();
    if typed.first().is_none_or(|key| key == "0") {
        return (None, typed);
    }
    let digits = typed.iter().take_while(|key| is_digit(key)).count();
    (typed[..digits].concat().parse().ok(), &typed[digits..])
}

/// The name of a key as the file spells it, such as `G`, `Ctrl-d` or `Space`.
pub fn name_of(key: &Keystroke) -> String {
    let typed = key.key_char.as_deref().filter(|typed| typed.chars().count() == 1 && *typed != " " && *typed != "\n");
    let name = match (typed, key.key.as_str()) {
        (Some(typed), _) if !key.modifiers.control && !key.modifiers.alt => return typed.to_owned(),
        (_, "pageup") => "PageUp".to_owned(),
        (_, "pagedown") => "PageDown".to_owned(),
        (_, name) if name.len() > 1 => name[..1].to_uppercase() + &name[1..],
        (_, name) if key.modifiers.shift => name.to_uppercase(),
        (_, name) => name.to_owned(),
    };
    let modifiers = [
        (key.modifiers.control, "Ctrl-"),
        (key.modifiers.alt, "Alt-"),
        (key.modifiers.shift && name.len() > 1, "Shift-"),
    ];
    modifiers.into_iter().filter(|(is_held, _)| *is_held).map(|(_, name)| name).collect::<String>() + &name
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(typed: &str) -> Reading {
        let keys = Keys::read(include_str!("../files/keys/vim.kdl")).expect("the keys that ship");
        keys.reading(&typed.split(' ').map(str::to_owned).collect::<Vec<_>>())
    }

    fn order(command: Command, count: Option<usize>, copies: bool) -> Reading {
        Reading::Complete(Order { command, count, copies, letter: None })
    }

    #[test]
    fn sequences_wait_until_they_are_complete() {
        assert_eq!(reading("g"), Reading::Waiting);
        assert_eq!(reading("g t"), order(Command::NextChannel, None, false));
        assert_eq!(reading("g z"), Reading::Unknown);
        assert_eq!(reading("Z"), Reading::Unknown);
        assert_eq!(reading("Space"), Reading::Waiting);
    }

    #[test]
    fn a_count_stands_before_the_keys() {
        assert_eq!(reading("3"), Reading::Waiting);
        assert_eq!(reading("3 g"), Reading::Waiting);
        assert_eq!(reading("3 g t"), order(Command::NextChannel, Some(3), false));
        assert_eq!(reading("1 0 j"), order(Command::MessageDown, Some(10), false));
        assert_eq!(reading("0"), order(Command::OldestMoment, None, false));
    }

    #[test]
    fn a_mark_takes_a_letter() {
        let marked = |command, copies| Reading::Complete(Order { command, count: None, copies, letter: Some('a') });
        assert_eq!(reading("m"), Reading::Waiting);
        assert_eq!(reading("m a"), marked(Command::Mark, false));
        assert_eq!(reading("' a"), marked(Command::GoToMark, false));
        assert_eq!(reading("y '"), Reading::Waiting);
        assert_eq!(reading("y ' a"), marked(Command::GoToMark, true));
        assert_eq!(reading("m Escape"), Reading::Unknown);
    }

    #[test]
    fn the_keys_that_can_follow_are_known() {
        let keys = Keys::read("\"g t\" \"live\"\n\"g g\" \"pause\"\n\"x\" \"mute\"").expect("keys");
        let following = keys.following(&["3".to_owned(), "g".to_owned()]);
        assert_eq!(
            following,
            [("g", Command::Pause), ("t", Command::Live)].map(|(key, command)| (key.to_owned(), command))
        );
        assert!(keys.following(&[]).is_empty());
    }

    #[test]
    fn copying_takes_a_motion() {
        assert_eq!(reading("y"), Reading::Waiting);
        assert_eq!(reading("y y"), order(Command::Copy, None, true));
        assert_eq!(reading("3 y y"), order(Command::Copy, Some(3), true));
        assert_eq!(reading("y 5"), Reading::Waiting);
        assert_eq!(reading("y 5 k"), order(Command::MessageUp, Some(5), true));
        assert_eq!(reading("y 2 b"), order(Command::BackAMinute, Some(2), true));
        assert_eq!(reading("y g"), Reading::Waiting);
        assert_eq!(reading("y g g"), order(Command::OldestMessage, None, true));
        assert_eq!(reading("y q"), Reading::Unknown);
        assert_eq!(reading("y Z"), Reading::Unknown);
    }

    #[test]
    fn a_file_with_a_mistake_says_where() {
        let mistake = |text: &str| Keys::read(text).expect_err("a mistake");
        assert_eq!(mistake("\"a\" \"mute\"\n\"b\" \"dance\"").to_string(), "line 2: there is no command dance");
        assert_eq!(mistake("\"g\" \"mute\"\n\"g t\" \"pause\"").to_string(), "line 2: it collides with \"g\"");
        assert_eq!(mistake("\"3 g\" \"mute\"").line, 1);
    }

    #[test]
    fn keys_are_named_as_the_file_spells_them() {
        let name = |key: &'static str, typed: Option<&str>| {
            name_of(&Keystroke { key_char: typed.map(str::to_owned), ..Keystroke::parse(key).expect("a key") })
        };
        assert_eq!(name("shift-g", Some("G")), "G");
        assert_eq!(name("shift-4", Some("$")), "$");
        assert_eq!(name("ctrl-d", None), "Ctrl-d");
        assert_eq!(name("space", Some(" ")), "Space");
        assert_eq!(name("escape", None), "Escape");
        assert_eq!(name("f8", None), "F8");
        assert_eq!(name("ctrl-shift-tab", None), "Ctrl-Shift-Tab");
        assert_eq!(name("ctrl-shift-t", None), "Ctrl-T");
        assert_eq!(name("alt-c", Some("c")), "Alt-c");
        assert_eq!(name("shift-left", None), "Shift-Left");
        assert_eq!(name("pageup", None), "PageUp");
    }

    #[test]
    fn a_change_wins_over_the_keys_of_the_set() {
        let set = Keys::read("\"g t\" \"live\"\n\"g g\" \"pause\"\n\"x\" \"mute\"").expect("a set");
        let changes = Keys::read("\"g\" \"record\"\n\"x\" \"nothing\"\n\"z\" \"channel\" 3").expect("changes");
        let keys: Vec<_> = set.changed_by(&changes).all().collect();
        assert_eq!(keys, [("g", "record"), ("z", "channel 3")].map(|(key, name)| (key.to_owned(), name.to_owned())));
    }

    #[test]
    fn the_familiar_keys_can_be_read() {
        let keys = Keys::read(include_str!("../files/keys/familiar.kdl")).expect("the keys that ship");
        assert_eq!(keys.key_for(&Command::Pause).as_deref(), Some("Space"));
        assert_eq!(keys.reading(&["Ctrl-3".to_owned()]), order(Command::Channel(3), None, false));
    }
}
