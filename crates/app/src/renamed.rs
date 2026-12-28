//! What settings, their words and commands were called before. Files that say it still count.

/// Settings, by their old and their present names.
const SETTINGS: &[(&str, &str)] = &[
    ("keys.set", "keys.preset"),
    ("keys.menu", "keys.hints"),
    ("keys.menu-delay", "keys.hints-delay"),
    ("look.name", "theme.name"),
    ("look.at-night", "theme.night"),
    ("look.font", "theme.font"),
    ("look.names-font", "theme.username-font"),
    ("look.text-size", "theme.font-size"),
    ("look.palette", "theme.color-scheme"),
    ("layout.wide", "layout.name"),
    ("layout.remember", "layout.restore-tabs"),
    ("chat.names", "chat.username-colors"),
    ("chat.tint-rows", "chat.alternating-rows"),
    ("chat.row-gap", "chat.message-spacing"),
    ("chat.animate", "chat.animated-emotes"),
    ("chat.keep", "chat.scrollback"),
    ("chat.history-address", "chat.history-server"),
    ("chat.shared-limit", "chat.merged-limit"),
    ("video.warm", "video.preload"),
    ("video.sharpen-after", "video.quality-delay"),
    ("video.loudness", "video.normalize"),
    ("recording.keep-free", "recording.min-free"),
    ("recording.always", "recording.auto"),
    ("recording.start-with-computer", "recording.launch-at-login"),
    ("recording.stay-awake", "recording.prevent-sleep"),
    ("alerts.desktop", "notifications.desktop"),
    ("alerts.away", "notifications.unfocused"),
    ("alerts.mentions", "notifications.mentions"),
    ("alerts.sound", "notifications.sound"),
    ("alerts.live", "notifications.live"),
    ("alerts.game", "notifications.category"),
];

/// Settings that are gone.
const GONE: &[&str] = &["layout.tall", "layout.very-wide", "layout.small"];

/// Words that settings take.
const WORDS: &[(&str, &str)] = &[
    ("familiar", "twitch"),
    ("as the look", "from theme"),
    ("as the layout", "from layout"),
    ("as chosen", "original"),
    ("struck through", "strikethrough"),
    ("unchanged", "shown"),
    ("delete the oldest", "delete oldest"),
    ("the current one", "current channel"),
    ("on a key press", "on key press"),
];

/// Commands.
const COMMANDS: &[(&str, &str)] = &[
    ("pick-channel", "go-to-channel"),
    ("pin-picture", "pin-video"),
    ("picture-here", "watch-here"),
    ("close-channel", "close-tab"),
    ("reopen-channel", "reopen-tab"),
    ("move-channel-left", "move-tab-up"),
    ("move-tab-left", "move-tab-up"),
    ("move-channel-right", "move-tab-down"),
    ("move-tab-right", "move-tab-down"),
    ("messages-down", "half-page-down"),
    ("messages-up", "half-page-up"),
    ("oldest-message", "first-message"),
    ("newest-message", "latest-message"),
    ("same-chatter", "next-by-user"),
    ("back", "rewind"),
    ("ahead", "forward"),
    ("back-a-minute", "rewind-minute"),
    ("ahead-a-minute", "forward-minute"),
    ("oldest-moment", "rewind-start"),
    ("short-delay", "low-latency"),
    ("second-picture", "picture-in-picture"),
    ("louder", "volume-up"),
    ("quieter", "volume-down"),
    ("next-look", "next-theme"),
    ("always-record", "auto-record"),
    ("alert-about", "notify-when-live"),
    ("latest-alert", "last-notification"),
    ("pick-messages", "select-messages"),
    ("pick-moments", "select-clip"),
    ("chatter", "user-card"),
    ("labels", "link-hints"),
];

fn present<'a>(name: &'a str, renamed: &[(&str, &'static str)]) -> &'a str {
    renamed.iter().find(|(old, _)| *old == name).map_or(name, |(_, present)| present)
}

/// The present name of a setting.
pub fn setting(name: &str) -> &str {
    present(name, SETTINGS)
}

/// Whether a setting is gone, so that files can still name it.
pub fn is_gone(name: &str) -> bool {
    GONE.contains(&name)
}

/// The present form of a word that a setting takes.
pub fn word(word: &str) -> &str {
    present(word, WORDS)
}

/// The present name of a command.
pub fn command(name: &str) -> &str {
    present(name, COMMANDS)
}
