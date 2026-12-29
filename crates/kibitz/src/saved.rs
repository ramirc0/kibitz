//! What lies beside the video of a recording: its chat, and what the channel said about it.

use std::fs;
use std::ops::Range;
use std::path::Path;

use gpui::SharedString;
use serde_json::{Value, json};

use crate::chat::Line;
use crate::info::Info;

/// The file with the messages of a recording, one in each line.
pub const CHAT: &str = "chat.jsonl";

/// The file with what the channel said about its stream, one line for each change.
pub const ABOUT: &str = "about.jsonl";

/// Messages that show again after a jump.
const SHOWN_AGAIN: usize = 150;

/// What a channel said about a recorded stream.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct About {
    /// The title at the start.
    pub title: SharedString,
    /// The games or topics, in their order.
    pub categories: Vec<SharedString>,
}

/// A message as a line of a file.
pub fn chat_line(line: &Line) -> String {
    let mut text = serde_json::to_string(line).unwrap_or_default();
    text.push('\n');
    text
}

/// What a channel says about its stream, as a line of a file.
pub fn about_line(info: &Info) -> String {
    format!("{}\n", json!({ "title": info.title.as_ref(), "category": info.category.as_ref() }))
}

/// Reads a file that lies beside the video. After a crash, it can end in the middle of a letter.
fn read(folder: &Path, file: &str) -> String {
    let bytes = fs::read(folder.join("notes").join(file)).unwrap_or_default();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Reads what the channel said about the recording in `folder`.
pub fn read_about(folder: &Path) -> About {
    let text = read(folder, ABOUT);
    let mut about = About::default();
    for value in text.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()) {
        let field = |name: &str| SharedString::from(value[name].as_str().unwrap_or_default().to_owned());
        if about.title.is_empty() {
            about.title = field("title");
        }
        if !field("category").is_empty() && about.categories.last() != Some(&field("category")) {
            about.categories.push(field("category"));
        }
    }
    about
}

/// Reads the messages of the recording in `folder`, the oldest first.
pub fn read_chat(folder: &Path) -> Vec<Line> {
    let text = read(folder, CHAT);
    let mut lines: Vec<Line> = text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect();
    lines.sort_by_key(|line| line.sent);
    lines
}

/// Whether the messages or titles of the recording in `folder` contain `wanted`, which is in small letters.
pub fn mentions(folder: &Path, wanted: &str) -> bool {
    [ABOUT, CHAT].iter().any(|file| read(folder, file).to_lowercase().contains(wanted))
}

/// The chat of a recording that plays.
#[derive(Default)]
pub struct SavedChat {
    lines: Vec<Line>,
    /// Which of them were shown since the last jump.
    shown: Range<usize>,
}

/// What a chat has to show next.
#[derive(Debug, PartialEq)]
pub enum Next {
    /// These messages come after the ones that show.
    More(Range<usize>),
    /// The viewer jumped, so only these messages show.
    Instead(Range<usize>),
}

impl SavedChat {
    /// Takes all messages of the recording so far, in order. What shows stays.
    pub fn grow(&mut self, lines: Vec<Line>) {
        self.lines = lines;
    }

    /// The messages at these places.
    pub fn lines(&self, places: Range<usize>) -> &[Line] {
        &self.lines[places]
    }

    /// Goes to a time in milliseconds since 1970. Says what to show, if that changed.
    pub fn go_to(&mut self, time: i64) -> Option<Next> {
        let end = self.lines.partition_point(|line| line.sent <= time);
        let before = self.shown.clone();
        if end == before.end {
            return None;
        }
        if end > before.end && end - before.end <= SHOWN_AGAIN {
            self.shown.end = end;
            return Some(Next::More(before.end..end));
        }
        self.shown = end.saturating_sub(SHOWN_AGAIN)..end;
        Some(Next::Instead(self.shown.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_comes_back_as_it_was() {
        // The file has colors with eight bits for each part.
        let color = Some(gpui::Rgba::try_from("#daa520").expect("a color").into());
        let answers = Some(("who".into(), "what".into()));
        let line = Line { id: "42".to_owned(), color, answers, ..Line::made_up(7) };
        let read: Line = serde_json::from_str(chat_line(&line).trim_end()).expect("a message");
        let hex = |line: &Line| line.color.map(|color| u32::from(gpui::Rgba::from(color)));
        assert_eq!((hex(&read), &read.answers), (hex(&line), &line.answers));
        assert_eq!((read.id, read.pieces, read.sent), (line.id, line.pieces, line.sent));
    }

    #[test]
    fn a_damaged_byte_costs_one_message() {
        let folder = std::env::temp_dir().join(format!("saved-{}", std::process::id()));
        fs::create_dir_all(folder.join("notes")).expect("a folder");
        let line = chat_line(&Line { text: "hello".to_owned(), ..Line::made_up(1) });
        // Power went away in the middle of an emoji.
        let cut = &"\u{1f600}".as_bytes()[..2];
        fs::write(folder.join("notes").join(CHAT), [line.as_bytes(), cut, b"\n", line.as_bytes()].concat())
            .expect("a file");
        let found = (read_chat(&folder).len(), mentions(&folder, "hello"));
        fs::remove_dir_all(&folder).expect("a folder");
        assert_eq!(found, (2, true));
    }

    #[test]
    fn chat_follows_the_picture_and_its_jumps() {
        let lines = (0..1000).map(|number| Line { sent: i64::from(number) * 10, ..Line::made_up(number) });
        let mut chat = SavedChat { lines: lines.collect(), shown: 0..0 };
        assert_eq!(chat.go_to(25), Some(Next::More(0..3)));
        assert_eq!(chat.go_to(29), None);
        assert_eq!(chat.go_to(45), Some(Next::More(3..5)));
        assert_eq!(chat.go_to(9_000), Some(Next::Instead(751..901)));
        assert_eq!(chat.go_to(35), Some(Next::Instead(0..4)));
    }
}
