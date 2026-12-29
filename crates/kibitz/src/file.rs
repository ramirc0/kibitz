//! The text files that hold themes, layouts and keys, and what is wrong with them.

use std::path::Path;
use std::{fs, io};

use kdl::{KdlDocument, KdlEntry, KdlEntryFormat, KdlNode, KdlValue};

/// A mistake in a file, and the line it is on.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[error("line {line}: {problem}")]
pub struct Mistake {
    /// Counted from one.
    pub line: usize,
    /// What is wrong.
    pub problem: String,
}

/// The text of a file, taken apart.
pub struct File<'a> {
    text: &'a str,
    /// Its entries.
    pub document: KdlDocument,
}

impl<'a> File<'a> {
    /// Takes the text of a file apart.
    pub fn read(text: &'a str) -> Result<Self, Mistake> {
        KdlDocument::parse_v2(text).map(|document| Self { text, document }).map_err(|error| {
            let first = error.diagnostics.first();
            let problem = first.and_then(|found| found.message.clone()).unwrap_or_else(|| error.to_string());
            Mistake { line: line_at(text, first.map_or(0, |found| found.span.offset())), problem }
        })
    }

    /// Says what is wrong at an entry.
    pub fn mistake(&self, node: &KdlNode, problem: impl Into<String>) -> Mistake {
        Mistake { line: line_at(self.text, node.name().span().offset()), problem: problem.into() }
    }

    /// The first value of the entry `name`, which must be there.
    pub fn value(&self, name: &str) -> Result<(&KdlNode, &KdlValue), Mistake> {
        let node = self
            .document
            .get(name)
            .ok_or_else(|| Mistake { line: self.text.lines().count().max(1), problem: format!("{name} is missing") })?;
        let value = node.get(0).ok_or_else(|| self.mistake(node, format!("{name} needs a value")))?;
        Ok((node, value))
    }
}

fn line_at(text: &str, offset: usize) -> usize {
    text[..text.floor_char_boundary(offset)].matches('\n').count() + 1
}

/// The text of a file, or `usual` if there is none.
///
/// # Errors
///
/// Fails if there is a file that cannot be read.
pub fn text_of(file: &Path, usual: &str) -> io::Result<String> {
    match fs::read_to_string(file) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(usual.to_owned()),
        text => text,
    }
}

/// An entry with this value for a file, which can be read back whatever is in it.
pub fn entry(value: impl Into<KdlValue>) -> KdlEntry {
    let mut entry = KdlEntry::new(value);
    let mut written = String::new();
    for sign in entry.value().to_string().chars() {
        // KDL takes these only in this form, and the library writes them as they are.
        let is_hidden = sign.is_control()
            || matches!(sign, '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}');
        if is_hidden { written.extend(sign.escape_unicode()) } else { written.push(sign) }
    }
    let leading = " ".to_owned();
    entry.set_format(KdlEntryFormat { value_repr: written, leading, autoformat_keep: true, ..Default::default() });
    entry
}

/// A number, written with or without a decimal point.
pub fn number(value: &KdlValue) -> Option<f32> {
    value.as_float().or_else(|| value.as_integer().map(|number| number as f64)).map(|number| number as f32)
}
