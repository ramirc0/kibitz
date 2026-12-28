//! Layouts: how the window splits into panes. Each one is a text file.

pub mod arrangement;

use kdl::{KdlDocument, KdlNode, KdlValue};

use crate::file::{File, Mistake, number};

/// How the window splits into panes.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    /// The panes from top to bottom.
    panes: Vec<Place>,
    /// The panes in a window that is taller than wide, if they differ.
    tall: Option<Vec<Place>>,
    /// The panes in a small window, if they differ.
    small: Option<Vec<Place>>,
    /// The panes while two channels show side by side, if they differ.
    two: Option<Vec<Place>>,
}

/// What a window looks like.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// At least as wide as high.
    Wide,
    /// Higher than wide.
    Tall,
    /// Too narrow for panes beside the picture.
    Small,
}

impl Shape {
    /// The width below which a window is small.
    const SMALL: f32 = 800.0;

    /// The shape of a window of this size.
    pub fn of(width: f32, height: f32) -> Self {
        if width < Self::SMALL {
            Self::Small
        } else if height > width {
            Self::Tall
        } else {
            Self::Wide
        }
    }
}

/// A pane and the room it gets.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    /// What it shows.
    pub pane: Pane,
    /// Its width. Without one, it takes what is left.
    pub width: Option<Length>,
    /// Its height. Without one, it takes what is left. A picture has it as the most that it may take.
    pub height: Option<Length>,
    /// The least width, for a pane without a width of its own.
    pub least: Option<Length>,
    /// The distance from each side of the layers around it.
    pub edges: Edges,
    /// Whether it shows only for a moment after a key.
    pub is_brief: bool,
}

/// Distances from the sides of what is around.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Edges {
    /// From the left.
    pub left: Option<Length>,
    /// From the right.
    pub right: Option<Length>,
    /// From the top.
    pub top: Option<Length>,
    /// From the bottom.
    pub bottom: Option<Length>,
}

/// A length on the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Length {
    /// A number of pixels.
    Pixels(f32),
    /// A share of the pane around it, from 0 to 1.
    Share(f32),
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
    /// The second channel, while there is one.
    Second,
    /// What is on, in a few lines or in a single one.
    Caption {
        /// Whether it is a single line.
        is_line: bool,
    },
    /// A page, which has the window to itself.
    Page,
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
        let body = |name| file.document.get(name).and_then(KdlNode::children);
        let missing = || Mistake { line: 1, problem: "panes is missing".to_owned() };
        let panes = places(&file, body("panes").ok_or_else(missing)?)?;
        let tall = body("tall").map(|tall| places(&file, tall)).transpose()?;
        let two = body("two").map(|two| places(&file, two)).transpose()?;
        let small = body("small").map(|small| places(&file, small)).transpose()?;
        Ok(Self { panes, tall, small, two })
    }

    /// The panes for a window of this shape, with one channel or two.
    pub fn panes(&self, shape: Shape, has_second: bool) -> &[Place] {
        let shaped = match shape {
            Shape::Wide => &None,
            Shape::Tall => &self.tall,
            Shape::Small => &self.small,
        };
        let two = self.two.as_ref().filter(|_| has_second);
        shaped.as_ref().or(two).unwrap_or(&self.panes)
    }

    /// Whether every open channel moves on screen, so that all of them have to be decoded.
    pub fn shows_all_pictures(&self, shape: Shape) -> bool {
        let moves = |pane: &Pane| matches!(pane, Pane::Stills | Pane::Wall);
        self.panes(shape, false).iter().any(|place| place.contains(&moves))
    }
}

impl Layout {
    /// Whether chat lies over the picture.
    pub fn has_chat_over_picture(&self, shape: Shape) -> bool {
        let is_layered = |place: &Place| matches!(place.pane, Pane::Layers(_)) && place.contains(&is_chat);
        self.panes(shape, false).iter().any(is_layered)
    }

    /// Whether it shows all pictures at once.
    pub fn shows_wall(&self) -> bool {
        self.panes.iter().any(|place| place.contains(&|pane| *pane == Pane::Wall))
    }
}

/// Whether a pane has messages of channels.
pub fn is_chat(pane: &Pane) -> bool {
    matches!(pane, Pane::Chat(_))
}

impl Place {
    /// A pane that takes what is left.
    pub fn of(pane: Pane) -> Self {
        Self { pane, width: None, height: None, least: None, edges: Edges::default(), is_brief: false }
    }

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
    let is_on = |name| node.get(name).and_then(KdlValue::as_bool).unwrap_or(false);
    let length = |name| length(file, node, name);
    let pane = match node.name().value() {
        "row" => Pane::Row(inside()?),
        "column" => Pane::Column(inside()?),
        "layers" => Pane::Layers(inside()?),
        "tabs" => Pane::Tabs,
        "channels" => Pane::Channels,
        "stills" => Pane::Stills,
        "picture" => Pane::Picture,
        "wall" => Pane::Wall,
        "second" => Pane::Second,
        "caption" => Pane::Caption { is_line: is_on("line") },
        "names" => Pane::Names,
        "chat" => Pane::Chat(chatters),
        "mentions" => Pane::Mentions,
        "status" => Pane::Status,
        other => return Err(file.mistake(node, format!("there is no pane {other}"))),
    };
    let edges =
        Edges { left: length("left")?, right: length("right")?, top: length("top")?, bottom: length("bottom")? };
    Ok(Place {
        pane,
        width: length("width")?,
        height: length("height")?,
        least: length("least")?,
        edges,
        is_brief: is_on("brief"),
    })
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
        assert_eq!(files.len(), 1);
        for file in files {
            let text = std::fs::read_to_string(file.path()).expect("a file");
            let layout = Layout::read(&text).unwrap_or_else(|mistake| panic!("{:?}, {mistake}", file.path()));
            assert!(
                [Shape::Wide, Shape::Tall, Shape::Small].iter().all(|shape| !layout.panes(*shape, false).is_empty())
            );
        }
    }

    #[test]
    fn panes_sit_in_rows_and_columns() {
        let layout = Layout::read("panes {\n  row {\n    picture\n    chat width=\"25%\" of=\"last\"\n  }\n}");
        let layout = layout.expect("a layout");
        let [Place { pane: Pane::Row(row), .. }] = layout.panes(Shape::Tall, true) else { panic!("{layout:?}") };
        assert_eq!(row[0].pane, Pane::Picture);
        assert_eq!((row[1].pane.clone(), row[1].width), (Pane::Chat(Chatters::Last), Some(Length::Share(0.25))));
        assert!(!layout.shows_all_pictures(Shape::Wide));
    }

    #[test]
    fn a_mistake_names_its_line() {
        let mistake = Layout::read("panes {\n  tabs\n  char width=3\n}").expect_err("a mistake");
        assert_eq!(mistake.to_string(), "line 3: there is no pane char");
        let mistake = Layout::read("panes {\n  chat width=\"wide\"\n}").expect_err("a mistake");
        assert_eq!(mistake.line, 2);
    }
}
