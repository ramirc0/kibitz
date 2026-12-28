//! What the app remembers by itself between two runs: the open channels, and notes about chatters.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::{fs, io};

use kdl::{KdlDocument, KdlEntry, KdlNode, KdlValue};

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
    /// Reads the file, if there is one.
    pub fn open(file: PathBuf) -> Self {
        let saved = match fs::read_to_string(&file) {
            Ok(text) => read(&text).unwrap_or_else(|| {
                log::warn!("{} cannot be read", file.display());
                Remembered::default()
            }),
            Err(_) => Remembered::default(),
        };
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
            "note" => remembered.notes.extend(word(0).zip(word(1))),
            _ => {}
        }
    }
    Some(remembered)
}

fn text(remembered: &Remembered) -> String {
    let node = |name: &str, words: &[&str]| {
        let mut node = KdlNode::new(name);
        words.iter().for_each(|word| node.push(KdlEntry::new(*word)));
        node
    };
    let mut document = KdlDocument::new();
    let nodes = document.nodes_mut();
    nodes.extend(remembered.tabs.iter().map(|name| node("tab", &[name])));
    nodes.extend(remembered.current.iter().map(|name| node("current", &[name])));
    nodes.extend(remembered.is_signed_in.then(|| node("signed-in", &[])));
    nodes.extend(remembered.has_website_token.then(|| node("website-token", &[])));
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
        memory.now.notes.insert("42".to_owned(), "knows \"a lot\"\nabout maps".to_owned());
        memory.save().expect("a file");
        assert_eq!(Memory::open(file.clone()).now, memory.now);
        fs::remove_dir_all(file.parent().expect("a folder")).expect("cleaned up");
    }
}
