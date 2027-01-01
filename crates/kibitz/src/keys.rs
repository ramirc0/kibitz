//! The keys of normal mode: counts, sequences, and an operator that waits for a motion.

use std::collections::BTreeMap;

use gpui::{Keystroke, Modifiers, SharedString};
use kdl::{KdlEntry, KdlNode, KdlValue};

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
    /// Moves the channel one place up.
    MoveChannelUp,
    /// Moves the channel one place down.
    MoveChannelDown,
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
    /// Starts to write with what the clipboard has.
    Paste,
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
    /// Copies the messages that were picked, or else the one with the cursor.
    CopyMessage,
    /// Shows who wrote this message.
    Chatter,
    /// Puts a label on everything that can be clicked.
    Labels,
    /// Asks for a command by its name.
    ByName,
    /// Gives the keys to the next chat on screen.
    NextChat,
    /// Ends the app, or only closes the window while something records.
    Quit,
    /// Ends the app and starts it again.
    Restart,
    /// Does what is next until the newest version runs, such as asking whether there is one.
    Update,
    /// Does nothing. It takes a key away from the set.
    Nothing,
    /// Changes to the layout with this name.
    Layout(SharedString),
}

/// The commands, their names in the file, and what they do in a word or two. Layouts are commands too, with the name of the layout behind.
const COMMANDS: [(&str, Command, &str); 68] = [
    ("next-channel", Command::NextChannel, "Next channel"),
    ("previous-channel", Command::PreviousChannel, "Previous channel"),
    ("last-channel", Command::LastChannel, "Last used channel"),
    ("go-to-channel", Command::PickChannel, "Go to channel"),
    ("next-mention", Command::NextMention, "Next mention"),
    ("pin-video", Command::PinPicture, "Pin video"),
    ("watch-here", Command::PictureHere, "Watch this channel"),
    ("close-tab", Command::CloseChannel, "Close tab"),
    ("reopen-tab", Command::ReopenChannel, "Reopen closed tab"),
    ("move-tab-up", Command::MoveChannelUp, "Move tab up"),
    ("move-tab-down", Command::MoveChannelDown, "Move tab down"),
    ("message-down", Command::MessageDown, "Next message"),
    ("message-up", Command::MessageUp, "Previous message"),
    ("half-page-down", Command::MessagesDown, "Half page down"),
    ("half-page-up", Command::MessagesUp, "Half page up"),
    ("first-message", Command::OldestMessage, "First message"),
    ("latest-message", Command::NewestMessage, "Latest message"),
    ("search", Command::Search, "Search"),
    ("next-match", Command::NextMatch, "Next match"),
    ("previous-match", Command::PreviousMatch, "Previous match"),
    ("next-by-user", Command::SameChatter, "Next message by user"),
    ("copy", Command::Copy, "Copy"),
    ("write", Command::Write, "Write message"),
    ("paste", Command::Paste, "Paste into chat"),
    ("reply", Command::Reply, "Reply"),
    ("normal", Command::Normal, "Normal mode"),
    ("rewind", Command::Back, "Rewind 5 s"),
    ("forward", Command::Ahead, "Forward 5 s"),
    ("rewind-minute", Command::BackAMinute, "Rewind 1 min"),
    ("forward-minute", Command::AheadAMinute, "Forward 1 min"),
    ("rewind-start", Command::OldestMoment, "Start of buffer"),
    ("live", Command::Live, "Go to live"),
    ("mark", Command::Mark, "Set mark"),
    ("go-to-mark", Command::GoToMark, "Go to mark"),
    ("clip", Command::Clip, "Clip"),
    ("low-latency", Command::ShortDelay, "Low latency"),
    ("picture-in-picture", Command::SecondPicture, "Picture-in-picture"),
    ("channel-list", Command::ChannelList, "Toggle channel list"),
    ("play-from-message", Command::PlayFromMessage, "Play from message"),
    ("pause", Command::Pause, "Pause"),
    ("mute", Command::Mute, "Mute"),
    ("volume-up", Command::Louder, "Volume up"),
    ("volume-down", Command::Quieter, "Volume down"),
    ("record", Command::Record, "Record"),
    ("fullscreen", Command::Fullscreen, "Fullscreen"),
    ("chat", Command::Chat, "Toggle chat"),
    ("stats", Command::Stats, "Video stats"),
    ("help", Command::Help, "Keyboard shortcuts"),
    ("mentions", Command::Mentions, "Mentions"),
    ("recordings", Command::Recordings, "Recordings"),
    ("auto-record", Command::AlwaysRecord, "Auto-record channel"),
    ("notify-when-live", Command::AlertAbout, "Notify when live"),
    ("settings", Command::Settings, "Settings"),
    ("sign-in", Command::SignIn, "Sign in"),
    ("open-on-twitch", Command::OpenOnTwitch, "Open on Twitch"),
    ("open-link", Command::OpenLink, "Open link"),
    ("last-notification", Command::LatestAlert, "Last notification"),
    ("select-messages", Command::PickMessages, "Select messages"),
    ("select-clip", Command::PickMoments, "Select clip"),
    ("copy-message", Command::CopyMessage, "Copy message"),
    ("user-card", Command::Chatter, "User card"),
    ("link-hints", Command::Labels, "Link hints"),
    ("command-line", Command::ByName, "Command line"),
    ("next-chat", Command::NextChat, "Next chat pane"),
    ("quit", Command::Quit, "Quit"),
    ("restart", Command::Restart, "Restart"),
    ("update", Command::Update, "Update"),
    ("nothing", Command::Nothing, "Nothing"),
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
            Command::MoveChannelUp,
            Command::MoveChannelDown,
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
            Command::Paste,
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
            Command::Quit,
            Command::Restart,
            Command::Update,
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
            if let Some(other) = keys.keys().find(|other| collide(other, &typed)) {
                return Err(file.mistake(node, format!("it collides with {:?}", other.join(" "))));
            }
            if typed.len() > 1 && is_digit(&typed[0]) {
                return Err(file.mistake(node, "a digit is a key of its own, or part of a count"));
            }
            keys.insert(typed, command);
        }
        Ok(Self(keys))
    }

    /// The same keys with `changes`. These win over all keys that they collide with.
    pub fn changed_by(&self, changes: &Self) -> Self {
        let mut keys = self.0.clone();
        keys.retain(|typed, _| !changes.0.keys().any(|new| collide(new, typed)));
        keys.extend(changes.0.clone());
        keys.retain(|_, command| *command != Command::Nothing);
        Self(keys)
    }

    /// Whether these keys are the ones that copy what a motion covers.
    pub fn copies(&self, typed: &[String]) -> bool {
        self.0.get(typed) == Some(&Command::Copy)
    }

    /// Whether this key ends the app wherever it is pressed. A letter alone does not, because it may be typed text.
    pub fn quits(&self, key: &str) -> bool {
        key.contains('-') && key.len() > 1 && self.0.get([key.to_owned()].as_slice()) == Some(&Command::Quit)
    }

    /// Says what the keys that were typed so far mean.
    pub fn reading(&self, typed: &[String]) -> Reading {
        let (count, rest) = self.split_count(typed);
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

    /// Splits the number at the start from the keys after it. A digit with a command of its own starts no number.
    fn split_count<'a>(&self, typed: &'a [String]) -> (Option<usize>, &'a [String]) {
        if typed.first().is_some_and(|first| self.0.contains_key(std::slice::from_ref(first))) {
            return (None, typed);
        }
        split_count(typed)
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
        match self.reading(own_keys) {
            Reading::Complete(order) if order.command.is_motion() => {
                Reading::Complete(Order { count, copies: true, ..order })
            }
            Reading::Complete(_) => Reading::Unknown,
            other => other,
        }
    }

    /// The keys that can come after those that were typed, and their commands.
    pub fn following(&self, typed: &[String]) -> Vec<(String, Command)> {
        let (_, rest) = self.split_count(typed);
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

    /// All keys that lead to a command, the shortest sequences first.
    pub fn keys_for(&self, wanted: &Command) -> impl Iterator<Item = String> {
        let mut found: Vec<&Vec<String>> =
            self.0.iter().filter(|(_, command)| *command == wanted).map(|(keys, _)| keys).collect();
        found.sort_by_key(|keys| keys.len());
        found.into_iter().map(|keys| keys.join(" "))
    }

    /// The other commands that lose their keys when `typed` leads to `command`.
    pub fn losing_to(&self, typed: &[String], command: &Command) -> Vec<Command> {
        let mut losing: Vec<Command> = Vec::new();
        for (keys, other) in &self.0 {
            if other != command && collide(keys, typed) && !losing.contains(other) {
                losing.push(other.clone());
            }
        }
        losing
    }

    /// Changes the text of a file, which changes these keys, so that `wanted` are all the keys that lead to `command`.
    ///
    /// They win over whatever they collide with. Comments in the file stay.
    pub fn give(&self, text: &str, command: &Command, wanted: &[String]) -> Result<String, Mistake> {
        let split = |typed: &str| typed.split(' ').map(str::to_owned).collect::<Vec<_>>();
        let is_free = |typed: &str| !wanted.iter().any(|wanted| collide(&split(wanted), &split(typed)));
        let mut document = File::read(text)?.document;
        document.nodes_mut().retain(|node| {
            let leads_here =
                node.get(0).and_then(KdlValue::as_string).and_then(Command::named).as_ref() == Some(command);
            !leads_here && is_free(node.name().value())
        });
        let is_told =
            |typed: &str| document.nodes().iter().any(|node| collide(&split(node.name().value()), &split(typed)));
        let unwanted: Vec<String> = self.keys_for(command).filter(|typed| is_free(typed) && !is_told(typed)).collect();
        let mut lead = |typed: &str, command: &Command| {
            let mut node = KdlNode::new(typed);
            node.push(KdlEntry::new(command.name()));
            node.autoformat();
            document.nodes_mut().push(node);
        };
        unwanted.iter().for_each(|typed| lead(typed, &Command::Nothing));
        for typed in wanted.iter().filter(|typed| self.0.get(&split(typed)) != Some(command)) {
            lead(typed, command);
        }
        let text = document.to_string();
        Self::read(&text).map(|_| text)
    }
}

/// Whether one of these sequences is the beginning of the other, so that only one of them can work.
fn collide(one: &[String], other: &[String]) -> bool {
    one.starts_with(other) || other.starts_with(one)
}

fn is_digit(key: &String) -> bool {
    key.len() == 1 && key.as_bytes()[0].is_ascii_digit()
}

/// Splits the number at the start from the keys after it.
fn split_count(typed: &[String]) -> (Option<usize>, &[String]) {
    if typed.first().is_none_or(|key| key == "0") {
        return (None, typed);
    }
    let digits = typed.iter().take_while(|key| is_digit(key)).count();
    (typed[..digits].concat().parse().ok(), &typed[digits..])
}

/// The name of a key as the file spells it, such as `G`, `Ctrl-d` or `Space`.
pub fn name_of(key: &Keystroke) -> String {
    let Modifiers { control, alt, shift, platform, .. } = key.modifiers;
    let typed = key.key_char.as_deref().filter(|typed| typed.chars().count() == 1 && *typed != " " && *typed != "\n");
    if let Some(typed) = typed.filter(|_| !control && !alt && !platform) {
        return typed.to_owned();
    }
    let is_letter = key.key.chars().count() == 1;
    let name = match key.key.as_str() {
        "pageup" => "PageUp".to_owned(),
        "pagedown" => "PageDown".to_owned(),
        name if is_letter && !shift => name.to_owned(),
        name if is_letter => name.to_uppercase(),
        name => {
            let mut letters = name.chars();
            letters.next().into_iter().flat_map(char::to_uppercase).chain(letters).collect()
        }
    };
    let modifiers = [
        (control, "Ctrl-"),
        (alt, "Alt-"),
        (platform, if cfg!(target_os = "macos") { "Cmd-" } else { "Super-" }),
        (shift && !is_letter, "Shift-"),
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

    #[test]
    fn a_key_with_a_modifier_quits_everywhere() {
        for set in [include_str!("../files/keys/vim.kdl"), include_str!("../files/keys/twitch.kdl")] {
            let keys = Keys::read(set).expect("the keys that ship");
            assert!(keys.quits("Ctrl-q") && !keys.quits("q") && !keys.quits("Ctrl-k"));
        }
        assert!(!Keys::read(r#""Q" "quit""#).expect("keys").quits("Q"));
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
        assert_eq!(reading("3 0 j"), order(Command::MessageDown, Some(30), false));
    }

    #[test]
    fn the_player_has_the_keys_of_mpv() {
        let keys = [
            ("9", Command::Quieter),
            ("0", Command::Louder),
            ("m", Command::Mute),
            ("p", Command::Pause),
            ("f", Command::Fullscreen),
            ("I", Command::Stats),
            ("Left", Command::Back),
            ("Right", Command::Ahead),
            ("Down", Command::BackAMinute),
            ("Up", Command::AheadAMinute),
            ("Home", Command::OldestMoment),
        ];
        for (typed, command) in keys {
            assert_eq!(reading(typed), order(command, None, false), "{typed}");
        }
        assert_eq!(reading("y 9 k"), order(Command::MessageUp, Some(9), true));
        let vim = Keys::read(include_str!("../files/keys/vim.kdl")).expect("the keys that ship");
        assert_eq!(vim.key_for(&Command::Fullscreen).as_deref(), Some("f"));
    }

    #[test]
    fn a_mark_takes_a_letter() {
        let marked = |command, copies| Reading::Complete(Order { command, count: None, copies, letter: Some('a') });
        assert_eq!(reading("M"), Reading::Waiting);
        assert_eq!(reading("M a"), marked(Command::Mark, false));
        assert_eq!(reading("' a"), marked(Command::GoToMark, false));
        assert_eq!(reading("y '"), Reading::Waiting);
        assert_eq!(reading("y ' a"), marked(Command::GoToMark, true));
        assert_eq!(reading("M Escape"), Reading::Unknown);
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
        assert_eq!(name("ctrl-ö", None), "Ctrl-ö");
        assert_eq!(name("alt-shift-ö", Some("Œ")), "Alt-Ö");
    }

    #[test]
    fn a_shortcut_of_the_system_is_no_letter() {
        let (typed, command) = (Some("f".to_owned()), Keystroke::parse("cmd-f").expect("a key"));
        for key_char in [typed, None] {
            let name = name_of(&Keystroke { key_char, ..command.clone() });
            assert_eq!(name, if cfg!(target_os = "macos") { "Cmd-f" } else { "Super-f" });
        }
    }

    #[test]
    fn a_change_wins_over_the_keys_of_the_set() {
        let set = Keys::read("\"g t\" \"live\"\n\"g g\" \"pause\"\n\"x\" \"mute\"").expect("a set");
        let changes = Keys::read("\"g\" \"record\"\n\"x\" \"nothing\"\n\"z\" \"channel\" 3").expect("changes");
        let changed = set.changed_by(&changes);
        let keys: Vec<_> = changed.0.iter().map(|(keys, command)| (keys.join(" "), command.name())).collect();
        assert_eq!(keys, [("g", "record"), ("z", "channel 3")].map(|(key, name)| (key.to_owned(), name.to_owned())));
    }

    #[test]
    fn the_twitch_keys_can_be_read() {
        let keys = Keys::read(include_str!("../files/keys/twitch.kdl")).expect("the keys that ship");
        assert_eq!(keys.key_for(&Command::Pause).as_deref(), Some("Space"));
        assert_eq!(keys.reading(&["Ctrl-3".to_owned()]), order(Command::Channel(3), None, false));
    }

    #[test]
    fn a_command_takes_other_keys() {
        let set = Keys::read(include_str!("../files/keys/vim.kdl")).expect("the keys that ship");
        let change = |text: &str, command: &Command, wanted: &[&str]| {
            let wanted: Vec<String> = wanted.iter().map(|typed| (*typed).to_owned()).collect();
            let text = set.give(text, command, &wanted).expect("keys that fit");
            let keys = set.changed_by(&Keys::read(&text).expect("a file that can be read"));
            (text, keys)
        };
        let of = |keys: &Keys, command: &Command| keys.keys_for(command).collect::<Vec<_>>();

        let (text, keys) = change("// mine\n\"Q\" \"stats\"\n", &Command::Mute, &["z"]);
        assert_eq!(of(&keys, &Command::Mute), ["z"]);
        assert_eq!(of(&keys, &Command::Stats), ["I", "Q"]);
        assert!(text.starts_with("// mine\n"), "{text}");

        // It takes a key from another command, which gets it back.
        let (text, keys) = change(&text, &Command::Mute, &["p"]);
        assert_eq!((of(&keys, &Command::Mute), of(&keys, &Command::Pause)), (vec!["p".to_owned()], vec![]));
        assert_eq!(set.losing_to(&["p".to_owned()], &Command::Mute), [Command::Pause]);
        let (text, keys) = change(&text, &Command::Pause, &["p"]);
        assert_eq!((of(&keys, &Command::Mute), of(&keys, &Command::Pause)), (vec![], vec!["p".to_owned()]));

        // With its usual keys, nothing is left of it in the file.
        let (text, _) = change(&text, &Command::Mute, &["m"]);
        assert_eq!(text, "// mine\n\"Q\" \"stats\"\n");
        let digits = ["1 g".to_owned()];
        assert!(set.give("", &Command::Mute, &digits).is_err());
    }
}
