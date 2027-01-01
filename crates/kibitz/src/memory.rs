//! What the app remembers by itself between two runs, such as the open channels and notes about chatters.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::{fs, io};

use chrono::{DateTime, SecondsFormat, Utc};
use kdl::{KdlDocument, KdlNode, KdlValue};
use semver::Version;

use crate::file::{entry, text_of};
use crate::settings::replace;

/// What the app remembers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Remembered {
    /// The open channels in their order.
    pub tabs: Vec<String>,
    /// The channel that was watched.
    pub current: Option<String>,
    /// Whether the keyring holds a login.
    pub is_signed_in: bool,
    /// Whether the keyring holds a token of the website.
    pub has_website_token: bool,
    /// When to ask for a newer version again.
    pub next_look: Option<DateTime<Utc>>,
    /// The newer version that the viewer does not want yet.
    pub put_off: Option<Version>,
    /// Notes about chatters, by the number of their account.
    pub notes: BTreeMap<String, String>,
}

/// The file with what the app remembers.
pub struct Memory {
    file: PathBuf,
    /// What the file says.
    saved: Remembered,
    /// What the app remembers now.
    pub now: Remembered,
}

impl Memory {
    /// Reads the file, if there is one. A damaged one stays beside it as a backup.
    pub fn open(file: PathBuf) -> Self {
        let saved = text_of(&file, "").ok().and_then(|text| read(&text)).unwrap_or_else(|| {
            log::warn!("{} cannot be read", file.display());
            let _ = fs::rename(&file, file.with_extension("kdl.bak"));
            Remembered::default()
        });
        Self { file, now: saved.clone(), saved }
    }

    /// Writes the file if something has changed.
    ///
    /// # Errors
    ///
    /// Fails if the file cannot be written.
    pub fn save(&mut self) -> io::Result<()> {
        if self.now != self.saved {
            replace(&self.file, &text(&self.now))?;
            self.saved = self.now.clone();
        }
        Ok(())
    }
}

fn read(text: &str) -> Option<Remembered> {
    let document = KdlDocument::parse_v2(text).ok()?;
    let mut remembered = Remembered::default();
    for node in document.nodes() {
        let word = |place: usize| node.get(place).and_then(KdlValue::as_string).map(str::to_owned);
        match node.name().value() {
            "tab" => remembered.tabs.extend(word(0)),
            "current" => remembered.current = word(0),
            "signed-in" => remembered.is_signed_in = true,
            "website-token" => remembered.has_website_token = true,
            "update-check" => remembered.next_look = word(0).and_then(|time| time.parse().ok()),
            "update-later" => remembered.put_off = word(0).and_then(|version| version.parse().ok()),
            "note" => remembered.notes.extend(word(0).zip(word(1))),
            _ => {}
        }
    }
    Some(remembered)
}

fn text(remembered: &Remembered) -> String {
    let node = |name: &str, words: &[&str]| {
        let mut node = KdlNode::new(name);
        words.iter().for_each(|word| node.push(entry(*word)));
        node
    };
    let mut document = KdlDocument::new();
    let nodes = document.nodes_mut();
    nodes.extend(remembered.tabs.iter().map(|name| node("tab", &[name])));
    nodes.extend(remembered.current.iter().map(|name| node("current", &[name])));
    nodes.extend(remembered.is_signed_in.then(|| node("signed-in", &[])));
    nodes.extend(remembered.has_website_token.then(|| node("website-token", &[])));
    let next_look = remembered.next_look.map(|time| time.to_rfc3339_opts(SecondsFormat::Secs, true));
    nodes.extend(next_look.map(|time| node("update-check", &[&time])));
    nodes.extend(remembered.put_off.iter().map(|version| node("update-later", &[&version.to_string()])));
    nodes.extend(remembered.notes.iter().map(|(chatter, note)| node("note", &[chatter, note])));
    document.autoformat();
    document.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_remembers_what_it_was_told() {
        let file = std::env::temp_dir().join(format!("memory-{}/remembered.kdl", std::process::id()));
        let mut memory = Memory::open(file.clone());
        assert_eq!(memory.now, Remembered::default());
        memory.now.tabs = vec!["one".to_owned(), "123".to_owned()];
        memory.now.current = Some("123".to_owned());
        memory.now.is_signed_in = true;
        memory.now.next_look = Some("2027-01-02T08:30:00Z".parse().expect("a time"));
        memory.now.put_off = Some("0.3.1-dev.12".parse().expect("a version"));
        memory.now.notes.insert("42".to_owned(), "knows \"a lot\"\nabout maps".to_owned());
        memory.now.notes.insert("43".to_owned(), "\u{200f}שלום\u{200e} \u{feff}\u{7f}\u{2066}".to_owned());
        memory.save().expect("a file");
        assert_eq!(Memory::open(file.clone()).now, memory.now);

        fs::write(&file, "note \"42").expect("a damaged file");
        assert_eq!(Memory::open(file.clone()).now, Remembered::default());
        assert_eq!(fs::read_to_string(file.with_extension("kdl.bak")).expect("a backup"), "note \"42");
        fs::remove_dir_all(file.parent().expect("a folder")).expect("cleaned up");
    }
}
