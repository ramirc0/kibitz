//! The text files that hold themes, layouts and keys, and what is wrong with them.

use kdl::{KdlDocument, KdlNode, KdlValue};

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

/// A number, written with or without a decimal point.
pub fn number(value: &KdlValue) -> Option<f32> {
    value.as_float().or_else(|| value.as_integer().map(|number| number as f64)).map(|number| number as f32)
}
