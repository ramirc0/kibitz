//! The keys of normal mode: counts, sequences, and an operator that waits for a motion.

use std::collections::BTreeMap;

use gpui::{Keystroke, SharedString};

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
    /// Changes to the layout with this name.
    Layout(SharedString),
}

/// The commands and their names in the file. Layouts are commands too, with the name of the layout behind.
const COMMANDS: [(&str, Command); 48] = [
    ("next-channel", Command::NextChannel),
    ("previous-channel", Command::PreviousChannel),
    ("last-channel", Command::LastChannel),
    ("pick-channel", Command::PickChannel),
    ("next-mention", Command::NextMention),
    ("pin-picture", Command::PinPicture),
    ("picture-here", Command::PictureHere),
    ("close-channel", Command::CloseChannel),
    ("reopen-channel", Command::ReopenChannel),
    ("move-channel-left", Command::MoveChannelLeft),
    ("move-channel-right", Command::MoveChannelRight),
    ("message-down", Command::MessageDown),
    ("message-up", Command::MessageUp),
    ("messages-down", Command::MessagesDown),
    ("messages-up", Command::MessagesUp),
    ("oldest-message", Command::OldestMessage),
    ("newest-message", Command::NewestMessage),
    ("search", Command::Search),
    ("next-match", Command::NextMatch),
    ("previous-match", Command::PreviousMatch),
    ("same-chatter", Command::SameChatter),
    ("copy", Command::Copy),
    ("write", Command::Write),
    ("reply", Command::Reply),
    ("normal", Command::Normal),
    ("back", Command::Back),
    ("ahead", Command::Ahead),
    ("back-a-minute", Command::BackAMinute),
    ("ahead-a-minute", Command::AheadAMinute),
    ("oldest-moment", Command::OldestMoment),
    ("live", Command::Live),
    ("mark", Command::Mark),
    ("go-to-mark", Command::GoToMark),
    ("clip", Command::Clip),
    ("short-delay", Command::ShortDelay),
    ("second-picture", Command::SecondPicture),
    ("channel-list", Command::ChannelList),
    ("play-from-message", Command::PlayFromMessage),
    ("pause", Command::Pause),
    ("mute", Command::Mute),
    ("louder", Command::Louder),
    ("quieter", Command::Quieter),
    ("record", Command::Record),
    ("fullscreen", Command::Fullscreen),
    ("chat", Command::Chat),
    ("stats", Command::Stats),
    ("help", Command::Help),
    ("next-look", Command::NextLook),
];

impl Command {
    fn named(name: &str) -> Option<Self> {
        COMMANDS.iter().find(|(known, _)| *known == name).map(|(_, command)| command.clone())
    }

    /// Its name in the file.
    fn name(&self) -> String {
        match self {
            Self::Layout(layout) => format!("layout {layout}"),
            _ => COMMANDS.iter().find(|(_, known)| known == self).map_or("", |(name, _)| name).to_owned(),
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
#[derive(Clone, Debug)]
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
            let command = match (name, node.get(1).and_then(|value| value.as_string())) {
                ("layout", Some(layout)) => Some(Command::Layout(layout.to_owned().into())),
                _ => Command::named(name),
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

    /// The keys that can come after those that were typed, and the names of their commands.
    pub fn following(&self, typed: &[String]) -> Vec<(String, String)> {
        let (_, rest) = split_count(typed);
        let longer = self.0.iter().filter(|(keys, _)| !rest.is_empty() && keys.len() > rest.len());
        longer
            .filter(|(keys, _)| keys.starts_with(rest))
            .map(|(keys, command)| (keys[rest.len()..].join(" "), command.name()))
            .collect()
    }

    /// The first keys that lead to a command.
    pub fn key_for(&self, wanted: &Command) -> Option<String> {
        self.0.iter().find(|(_, command)| *command == wanted).map(|(keys, _)| keys.join(" "))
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
        (_, "space") => "Space".to_owned(),
        (_, "enter") => "Enter".to_owned(),
        (_, "escape") => "Escape".to_owned(),
        (_, "tab") => "Tab".to_owned(),
        (_, name) if name.len() > 1 && name.starts_with('f') => name.to_uppercase(),
        (_, name) if key.modifiers.shift && !key.modifiers.control => name.to_uppercase(),
        (_, name) => name.to_owned(),
    };
    if key.modifiers.control { format!("Ctrl-{name}") } else { name }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(typed: &str) -> Reading {
        let keys = Keys::read(include_str!("../files/keys.kdl")).expect("the keys that ship");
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
        assert_eq!(following, [("g", "pause"), ("t", "live")].map(|(key, name)| (key.to_owned(), name.to_owned())));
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
    }
}
