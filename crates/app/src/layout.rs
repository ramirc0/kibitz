//! Layouts: how the window splits into panes. Each one is a text file.

use kdl::{KdlDocument, KdlNode, KdlValue};

use crate::file::{File, Mistake, number};

/// How the window splits into panes.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    /// What it is made for.
    pub about: String,
    /// The panes from top to bottom.
    panes: Vec<Place>,
    /// The panes in a window that is taller than wide, if they differ.
    tall: Option<Vec<Place>>,
}

/// A pane and the room it gets.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    /// What it shows.
    pub pane: Pane,
    /// Its width. Without one, it takes what is left.
    pub width: Option<Length>,
    /// Its height. Without one, it takes what is left.
    pub height: Option<Length>,
    /// The side of the window to which it sticks, for a pane in `layers`.
    pub side: Side,
    /// Whether it shows only for a moment after a key.
    pub is_brief: bool,
}

/// A length on the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Length {
    /// A number of pixels.
    Pixels(f32),
    /// A share of the pane around it, from 0 to 1.
    Share(f32),
}

/// Sides of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// On the left.
    Left,
    /// On the right.
    Right,
    /// At the bottom.
    Bottom,
}

/// Whose messages a chat shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chatters {
    /// Those of the current channel.
    Current,
    /// Those of the channel that was current before.
    Last,
    /// Those of all channels, with a limit for each.
    All,
}

/// What a pane shows.
#[derive(Clone, Debug, PartialEq)]
pub enum Pane {
    /// Panes side by side.
    Row(Vec<Place>),
    /// Panes from top to bottom.
    Column(Vec<Place>),
    /// Panes on top of each other. The first one is at the back.
    Layers(Vec<Place>),
    /// The channels as text.
    Tabs,
    /// The channels as a list with what they do.
    Channels,
    /// The channels as moving stills.
    Stills,
    /// The picture. It is as high as its width asks for.
    Picture,
    /// All pictures, with the current one three times as large or more.
    Wall,
    /// What is on.
    Caption,
    /// What is on, and the names of all channels.
    Names,
    /// Messages.
    Chat(Chatters),
    /// Messages of all channels that mention the viewer.
    Mentions,
    /// One line with the mode, the channel and the keys typed so far.
    Status,
}

impl Layout {
    /// Reads a layout from the text of its file.
    pub fn read(text: &str) -> Result<Self, Mistake> {
        let file = File::read(text)?;
        let (node, about) = file.value("about")?;
        let about = about.as_string().ok_or_else(|| file.mistake(node, "about is a text"))?.to_owned();
        let body = |name| file.document.get(name).and_then(KdlNode::children);
        let missing = || Mistake { line: 1, problem: "panes is missing".to_owned() };
        let panes = places(&file, body("panes").ok_or_else(missing)?)?;
        let tall = body("tall").map(|tall| places(&file, tall)).transpose()?;
        Ok(Self { about, panes, tall })
    }

    /// The panes for a window of this shape.
    pub fn panes(&self, is_tall: bool) -> &[Place] {
        self.tall.as_deref().filter(|_| is_tall).unwrap_or(&self.panes)
    }

    /// Whether every open channel moves on screen, so that all of them have to be decoded.
    pub fn shows_all_pictures(&self, is_tall: bool) -> bool {
        let moves = |pane: &Pane| matches!(pane, Pane::Stills | Pane::Wall);
        self.panes(is_tall).iter().any(|place| place.contains(&moves))
    }
}

impl Place {
    /// Whether its pane, or one inside it, is what `is_wanted` looks for.
    pub fn contains(&self, is_wanted: &dyn Fn(&Pane) -> bool) -> bool {
        match &self.pane {
            Pane::Row(inner) | Pane::Column(inner) | Pane::Layers(inner) => {
                inner.iter().any(|place| place.contains(is_wanted))
            }
            pane => is_wanted(pane),
        }
    }
}

fn places(file: &File, document: &KdlDocument) -> Result<Vec<Place>, Mistake> {
    document.nodes().iter().map(|node| place(file, node)).collect()
}

fn place(file: &File, node: &KdlNode) -> Result<Place, Mistake> {
    let inside = || node.children().map_or(Ok(Vec::new()), |children| places(file, children));
    let chatters = match node.get("of").and_then(KdlValue::as_string) {
        None => Chatters::Current,
        Some("last") => Chatters::Last,
        Some("all") => Chatters::All,
        Some(other) => return Err(file.mistake(node, format!("of is \"last\" or \"all\", and not {other:?}"))),
    };
    let pane = match node.name().value() {
        "row" => Pane::Row(inside()?),
        "column" => Pane::Column(inside()?),
        "layers" => Pane::Layers(inside()?),
        "tabs" => Pane::Tabs,
        "channels" => Pane::Channels,
        "stills" => Pane::Stills,
        "picture" => Pane::Picture,
        "wall" => Pane::Wall,
        "caption" => Pane::Caption,
        "names" => Pane::Names,
        "chat" => Pane::Chat(chatters),
        "mentions" => Pane::Mentions,
        "status" => Pane::Status,
        other => return Err(file.mistake(node, format!("there is no pane {other}"))),
    };
    let side = match node.get("side").and_then(KdlValue::as_string) {
        None | Some("bottom") => Side::Bottom,
        Some("left") => Side::Left,
        Some("right") => Side::Right,
        Some(other) => return Err(file.mistake(node, format!("side is left, right or bottom, and not {other:?}"))),
    };
    let is_brief = node.get("brief").and_then(KdlValue::as_bool).unwrap_or(false);
    Ok(Place { pane, width: length(file, node, "width")?, height: length(file, node, "height")?, side, is_brief })
}

/// Reads a number of pixels, or a share such as "25%".
fn length(file: &File, node: &KdlNode, name: &str) -> Result<Option<Length>, Mistake> {
    let Some(value) = node.get(name) else { return Ok(None) };
    let share = || value.as_string()?.strip_suffix('%')?.parse::<f32>().ok().map(|share| Length::Share(share / 100.0));
    let length = number(value).map(Length::Pixels).or_else(share);
    length
        .map(Some)
        .ok_or_else(|| file.mistake(node, format!("{name} is a number of pixels, or a share such as \"25%\"")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_layout_that_ships_can_be_read() {
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/files/layouts");
        let files: Vec<_> = std::fs::read_dir(folder).expect("a folder").flatten().collect();
        assert_eq!(files.len(), 8);
        for file in files {
            let text = std::fs::read_to_string(file.path()).expect("a file");
            let layout = Layout::read(&text).unwrap_or_else(|mistake| panic!("{:?}, {mistake}", file.path()));
            assert!(!layout.panes(false).is_empty() && !layout.panes(true).is_empty());
        }
    }

    #[test]
    fn panes_sit_in_rows_and_columns() {
        let layout =
            Layout::read("about \"\"\npanes {\n  row {\n    picture\n    chat width=\"25%\" of=\"last\"\n  }\n}");
        let layout = layout.expect("a layout");
        let [Place { pane: Pane::Row(row), .. }] = layout.panes(true) else { panic!("{layout:?}") };
        assert_eq!(row[0].pane, Pane::Picture);
        assert_eq!((row[1].pane.clone(), row[1].width), (Pane::Chat(Chatters::Last), Some(Length::Share(0.25))));
        assert!(!layout.shows_all_pictures(false));
    }

    #[test]
    fn a_mistake_names_its_line() {
        let mistake = Layout::read("about \"\"\npanes {\n  tabs\n  char width=3\n}").expect_err("a mistake");
        assert_eq!(mistake.to_string(), "line 4: there is no pane char");
        let mistake = Layout::read("about \"\"\npanes {\n  chat width=\"wide\"\n}").expect_err("a mistake");
        assert_eq!(mistake.line, 3);
    }
}
