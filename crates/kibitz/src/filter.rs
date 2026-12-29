//! Rules that highlight or hide messages.

use gpui::SharedString;
use kdl::{KdlNode, KdlValue};
use regex::{Regex, RegexBuilder};

use crate::chat::Line;
use crate::file::{File, Mistake, entry};

/// What happens to a message. The last one that applies wins.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Verdict {
    /// Nothing.
    Plain,
    /// It stands out.
    Highlight,
    /// It stands out, alerts the viewer, and shows among the mentions.
    Mention,
    /// It does not show.
    Hide,
}

/// The verdicts by their names in the file.
pub const VERDICTS: [(&str, Verdict); 3] =
    [("highlight", Verdict::Highlight), ("mention", Verdict::Mention), ("hide", Verdict::Hide)];

fn name_of(verdict: Verdict) -> &'static str {
    VERDICTS.iter().find(|(_, known)| *known == verdict).map_or("", |(name, _)| name)
}

/// Which messages a rule is about.
#[derive(Clone, Debug)]
enum Subject {
    /// Those with the name of the viewer.
    Name,
    /// Those with a word or phrase, in small letters.
    Word(String),
    /// Those that a pattern fits.
    Pattern(Regex),
    /// Those of one chatter.
    Chatter(String),
    /// Those of chatters with a badge.
    Badge(String),
    /// The first message of somebody in a channel.
    FirstMessage,
}

/// One rule.
#[derive(Clone, Debug)]
pub struct Filter {
    verdict: Verdict,
    subject: Subject,
    /// The only channel in which it counts.
    channel: Option<SharedString>,
}

impl Filter {
    fn read(file: &File, node: &KdlNode) -> Result<Self, Mistake> {
        let verdict = VERDICTS.iter().find(|(name, _)| *name == node.name().value()).map(|(_, verdict)| *verdict);
        let verdict = verdict.ok_or_else(|| file.mistake(node, "a rule starts with highlight, mention or hide"))?;
        let text = |place: usize| node.get(place).and_then(KdlValue::as_string).filter(|text| !text.is_empty());
        let about = || text(1).ok_or_else(|| file.mistake(node, "this rule needs a text in quotes at the end"));
        let subject = match text(0) {
            Some("name") => Subject::Name,
            Some("word") => Subject::Word(about()?.to_lowercase()),
            Some("pattern") => {
                let pattern = RegexBuilder::new(about()?).case_insensitive(true).build();
                Subject::Pattern(pattern.map_err(|_| file.mistake(node, "this pattern cannot be read"))?)
            }
            Some("chatter") => Subject::Chatter(about()?.to_lowercase()),
            Some("badge") => Subject::Badge(about()?.to_lowercase()),
            Some("first-message") => Subject::FirstMessage,
            _ => return Err(file.mistake(node, "a rule is about name, word, pattern, chatter, badge or first-message")),
        };
        let channel = node.get("in").and_then(KdlValue::as_string).map(|channel| channel.to_lowercase().into());
        Ok(Self { verdict, subject, channel })
    }

    /// Whether it is about this message in this channel.
    pub fn fits(&self, line: &Line, channel: &str, own_name: Option<&str>) -> bool {
        if self.channel.as_ref().is_some_and(|only| only != channel) {
            return false;
        }
        match &self.subject {
            Subject::Name => own_name.is_some_and(|name| contains_word(&line.text.to_lowercase(), name)),
            Subject::Word(word) => contains_word(&line.text.to_lowercase(), word),
            Subject::Pattern(pattern) => pattern.is_match(&line.text),
            Subject::Chatter(name) => line.login == *name || line.name.to_lowercase() == *name,
            Subject::Badge(badge) => line.badges.iter().any(|held| held.key == *badge),
            Subject::FirstMessage => line.is_first,
        }
    }

    /// What it does to messages, in one word.
    pub fn verdict(&self) -> &'static str {
        name_of(self.verdict)
    }

    /// What it is about, in a few words.
    pub fn in_words(&self) -> String {
        let about = match &self.subject {
            Subject::Name => "my name".to_owned(),
            Subject::Word(word) => word.clone(),
            Subject::Pattern(pattern) => format!("/{pattern}/"),
            Subject::Chatter(name) => format!("@{name}"),
            Subject::Badge(badge) => format!("badge {badge}"),
            Subject::FirstMessage => "first messages".to_owned(),
        };
        match &self.channel {
            Some(channel) => format!("{about} in {channel}"),
            None => about,
        }
    }
}

/// Whether `text` contains `word` with no letters or digits around it. Both are in small letters.
fn contains_word(text: &str, word: &str) -> bool {
    let is_edge = |next: Option<char>| next.is_none_or(|next| !next.is_alphanumeric() && next != '_');
    text.match_indices(word).any(|(start, _)| {
        is_edge(text[..start].chars().next_back()) && is_edge(text[start + word.len()..].chars().next())
    })
}

/// All rules.
#[derive(Clone, Debug, Default)]
pub struct Filters(pub Vec<Filter>);

/// The rules until the viewer has a file with their own.
pub const USUAL: &str = "// One rule in each line, about all channels or one:\n\
    //   mention word \"speedrun\" in=\"nightferry\"\n\
    //   highlight badge \"moderator\"\n\
    //   hide pattern \"^!\\\\w+\"\n\
    // Rules are about name, word, pattern, chatter, badge or first-message.\n\
    mention name\n";

impl Filters {
    /// Reads the rules from the text of their file.
    pub fn read(text: &str) -> Result<Self, Mistake> {
        let file = File::read(text)?;
        file.document.nodes().iter().map(|node| Filter::read(&file, node)).collect::<Result<_, _>>().map(Self)
    }

    /// What the rules say about a message in a channel.
    pub fn verdict(&self, line: &Line, channel: &str, own_name: Option<&str>) -> Verdict {
        let fitting = self.0.iter().filter(|rule| rule.fits(line, channel, own_name));
        fitting.map(|rule| rule.verdict).max().unwrap_or(Verdict::Plain)
    }
}

impl Filters {
    /// The places of the rules that give all messages of a chatter this verdict.
    pub fn about(&self, login: &str, verdict: Verdict) -> Vec<usize> {
        let is_about = |rule: &Filter| {
            let is_theirs = matches!(&rule.subject, Subject::Chatter(chatter) if *chatter == login.to_lowercase());
            is_theirs && rule.verdict == verdict && rule.channel.is_none()
        };
        self.0.iter().enumerate().filter(|(_, rule)| is_about(rule)).map(|(place, _)| place).collect()
    }
}

/// What a rule can be about, as the file and as people say it, if a text says the rest.
pub const SUBJECTS: [(&str, &str); 4] =
    [("word", "Word"), ("chatter", "User"), ("badge", "Badge"), ("pattern", "Regex")];

/// The line for a rule about `text`, which is one of the `SUBJECTS`.
pub fn rule(verdict: Verdict, subject: &str, text: &str) -> String {
    let mut node = KdlNode::new(name_of(verdict));
    node.push(entry(subject));
    node.push(entry(text));
    node.autoformat();
    node.to_string().trim().to_owned()
}

/// The text of a file without the rule at `place`.
///
/// # Errors
///
/// Fails if the file has a mistake.
pub fn without(text: &str, place: usize) -> Result<String, Mistake> {
    let mut document = File::read(text)?.document;
    if place < document.nodes().len() {
        document.nodes_mut().remove(place);
    }
    Ok(document.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(name: &str, text: &str) -> Line {
        Line { login: name.to_owned(), name: name.to_owned().into(), text: text.to_owned(), ..Line::default() }
    }

    fn verdict(rules: &str, name: &str, text: &str) -> Verdict {
        Filters::read(rules).expect("rules").verdict(&line(name, text), "here", Some("nightferry"))
    }

    #[test]
    fn a_rule_is_about_whole_words() {
        assert_eq!(verdict("highlight word meshy", "a", "so Meshy!"), Verdict::Highlight);
        assert_eq!(verdict("highlight word meshy", "a", "meshyyy"), Verdict::Plain);
        assert_eq!(verdict("highlight word \"無理\"", "a", "無理 だ"), Verdict::Highlight);
        assert_eq!(verdict("mention name", "a", "hi @NightFerry"), Verdict::Mention);
    }

    #[test]
    fn the_strongest_rule_wins() {
        let rules = "hide chatter bot\nmention name\nhighlight pattern \"^!\\\\w+\"";
        assert_eq!(verdict(rules, "bot", "@nightferry hello"), Verdict::Hide);
        assert_eq!(verdict(rules, "a", "!song nightferry"), Verdict::Mention);
        assert_eq!(verdict(rules, "a", "!song"), Verdict::Highlight);
    }

    #[test]
    fn a_rule_can_count_in_one_channel() {
        assert_eq!(verdict("hide word a in=there", "a", "a"), Verdict::Plain);
        assert_eq!(verdict("hide word a in=Here", "a", "a"), Verdict::Hide);
    }

    #[test]
    fn the_rules_about_a_chatter_can_be_found() {
        let rules = "highlight chatter Meshy\nhide chatter meshy\nhighlight word meshy\nhighlight chatter meshy\n";
        let filters = Filters::read(rules).expect("rules");
        assert_eq!(filters.about("meshy", Verdict::Highlight), [0, 3]);
        assert!(filters.about("other", Verdict::Highlight).is_empty());
    }

    #[test]
    fn rules_are_read_and_written() {
        assert_eq!(Filters::read(USUAL).expect("the usual rules").0.len(), 1);
        assert_eq!(Filters::read("hide\n").expect_err("a mistake").line, 1);
        assert_eq!(Filters::read("mention name\nhide pattern \"(\"").expect_err("a mistake").line, 2);
        let rule = rule(Verdict::Hide, "chatter", "some_bot");
        assert_eq!(Filters::read(&rule).expect("a rule").0[0].in_words(), "@some_bot");
        assert_eq!(without("mention name\nhide word a\n", 0).expect("the rest"), "hide word a\n");
        let hidden = self::rule(Verdict::Hide, "word", "שלום\u{200f}");
        assert_eq!(Filters::read(&hidden).expect("a rule").0[0].in_words(), "שלום\u{200f}");
    }
}
