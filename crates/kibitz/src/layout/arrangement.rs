//! Turns panes into rectangles for a window of a given size.

use gpui::{Bounds, Size, bounds, point, size};

use super::{Length, Pane, Place};

/// Width divided by height of most streams.
pub const ASPECT: f32 = 16.0 / 9.0;

/// Stills are at most this share of the picture, so that a few channels leave it most of the height.
const STILLS: f32 = 6.0;

/// The width that a pane beside the picture keeps if its layout does not name one.
const LEAST_WIDTH: f32 = 240.0;

/// The height that chat keeps below a picture.
const LEAST_HEIGHT: f32 = 200.0;

/// The share of the width that a second picture takes at most, beside what is on.
const SECOND: f32 = 0.6;

/// Lengths that panes have by themselves. They come from the theme.
#[derive(Clone, Copy, Debug)]
pub struct Measures {
    /// The height of the tabs.
    pub tabs: f32,
    /// The height of the line at the bottom.
    pub status: f32,
    /// The width of the list of channels.
    pub channels: f32,
    /// The height of what is on, in a single line.
    pub line: f32,
    /// The height of the name below a still.
    pub label: f32,
}

/// A pane and where it is.
#[derive(Clone, Debug)]
pub struct Placed<'a> {
    /// The pane.
    pub place: &'a Place,
    /// Where it is, in pixels.
    pub area: Bounds<f32>,
    /// Whether it lies over another pane.
    pub is_over: bool,
    /// Whether it is beside the picture.
    pub is_beside: bool,
}

impl Length {
    fn of(self, whole: f32) -> f32 {
        match self {
            Self::Pixels(pixels) => pixels,
            Self::Share(share) => whole * share,
        }
    }
}

/// How the panes on one level are arranged.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Around {
    Row,
    Column,
    Layers,
}

/// Gives every pane its place in a window of this size. Rows, columns and layers are not in the answer.
pub fn arrange<'a>(places: &'a [Place], window: Size<f32>, measures: &Measures) -> Vec<Placed<'a>> {
    let mut placed = Vec::new();
    let area = bounds(point(0.0, 0.0), window);
    place_all(places, Around::Column, area, false, measures, &mut placed);
    placed
}

/// The largest area with the shape of a stream in the middle of this one.
pub fn fitted(area: Bounds<f32>) -> Bounds<f32> {
    let width = area.size.width.min(area.size.height * ASPECT);
    let height = width / ASPECT;
    let left = area.origin.x + (area.size.width - width) / 2.0;
    let top = area.origin.y + (area.size.height - height) / 2.0;
    bounds(point(left, top), size(width, height))
}

/// The least that stays of a pane that ends above the controls, in pixels.
const LEAST_ABOVE_CONTROLS: f32 = 100.0;

/// Moves what lies over the picture away from its controls, which are `height` pixels high. Returns how far they are
/// above the lower side of the picture, because the line at the bottom of the window can cover that.
pub fn make_room_for_controls(placed: &mut [Placed], height: f32) -> f32 {
    let Some(picture) = placed.iter().find(|placed| placed.place.pane == Pane::Picture) else { return 0.0 };
    let picture = fitted(picture.area);
    let status = placed.iter().find(|placed| placed.is_over && placed.place.pane == Pane::Status);
    let bottom = status.map_or(picture.bottom(), |status| status.area.top().min(picture.bottom()));
    let controls = bounds(point(picture.left(), bottom - height), size(picture.size.width, height));
    let is_in_the_way =
        |placed: &&mut Placed| placed.is_over && placed.place.pane != Pane::Status && placed.area.intersects(&controls);
    for placed in placed.iter_mut().filter(is_in_the_way) {
        let area = &mut placed.area;
        let too_low = area.bottom() - controls.top();
        match placed.place.pane {
            Pane::Stills | Pane::Second => area.origin.y = (area.origin.y - too_low).max(0.0),
            _ => {
                area.size.height = (area.size.height - too_low).max(area.size.height.min(LEAST_ABOVE_CONTROLS));
                area.origin.y = area.origin.y.min(controls.top() - area.size.height).max(0.0);
            }
        }
    }
    picture.bottom() - bottom
}

fn place_all<'a>(
    places: &'a [Place],
    around: Around,
    area: Bounds<f32>,
    is_over: bool,
    measures: &Measures,
    placed: &mut Vec<Placed<'a>>,
) {
    let areas = match around {
        Around::Row => side_by_side(places, area, measures),
        Around::Column => one_below_another(places, area, measures),
        Around::Layers => places.iter().map(|place| layer(place, area, measures)).collect(),
    };
    let is_beside = around == Around::Row && places.iter().any(is_main);
    for (index, (place, area)) in places.iter().zip(areas).enumerate().filter(|(_, (_, area))| area.size.width > 0.0) {
        let is_over = is_over || (around == Around::Layers && index > 0);
        let mut inside = |inner: &'a [Place], around| place_all(inner, around, area, is_over, measures, placed);
        match &place.pane {
            Pane::Row(inner) => inside(inner, Around::Row),
            Pane::Column(inner) => inside(inner, Around::Column),
            Pane::Layers(inner) => inside(inner, Around::Layers),
            _ => placed.push(Placed { place, area, is_over, is_beside: is_beside && !is_main(place) }),
        }
    }
}

/// Whether a pane has the shape of a stream.
fn is_picture(place: &Place) -> bool {
    match &place.pane {
        Pane::Picture | Pane::Second | Pane::Wall => true,
        Pane::Layers(inner) => inner.first().is_some_and(is_picture),
        _ => false,
    }
}

/// Whether the room that a pane does not need goes to the panes beside it.
pub fn is_main(place: &Place) -> bool {
    place.contains(&|pane| matches!(pane, Pane::Picture | Pane::Wall))
}

/// The height that a pane has by itself.
fn own_height(place: &Place, area: Size<f32>, measures: &Measures) -> Option<f32> {
    if is_picture(place) {
        return None;
    }
    let of_pane = || match place.pane {
        Pane::Tabs => Some(measures.tabs),
        Pane::Status => Some(measures.status),
        Pane::Caption { is_line: true } => Some(measures.line),
        Pane::Stills if area.width > area.height / 3.0 => Some(area.width / STILLS / ASPECT + measures.label),
        _ => None,
    };
    place.height.map(|height| height.of(area.height)).or_else(of_pane)
}

/// The height below which a pane makes no sense.
fn least_height(place: &Place) -> f32 {
    let is_chat = |pane: &Pane| matches!(pane, Pane::Chat(_));
    if place.contains(&is_chat) { LEAST_HEIGHT } else { 0.0 }
}

fn one_below_another(places: &[Place], area: Bounds<f32>, measures: &Measures) -> Vec<Bounds<f32>> {
    let own: Vec<Option<f32>> = places.iter().map(|place| own_height(place, area.size, measures)).collect();
    let rest = (area.size.height - own.iter().flatten().sum::<f32>()).max(0.0);
    let others = || places.iter().zip(&own).filter(|(place, own)| own.is_none() && !is_picture(place));
    let pictures = places.iter().filter(|place| is_picture(place)).count();
    let least: f32 = others().map(|(place, _)| least_height(place)).sum();
    let for_pictures = (rest - least).max(rest / 2.0);
    let picture = |place: &Place| {
        let most = place.height.map_or(f32::INFINITY, |height| height.of(area.size.height));
        (area.size.width / ASPECT).min(most).min(for_pictures / pictures as f32)
    };
    let left = rest - places.iter().filter(|place| is_picture(place)).map(picture).sum::<f32>();
    let sharing = others().count() as f32;
    let mut top = area.origin.y;
    let place_one = |(place, own): (&Place, &Option<f32>)| {
        let height = match own {
            Some(own) => *own,
            // What lies over a picture that is alone can use the whole window.
            None if places.len() == 1 => area.size.height,
            None if is_picture(place) => picture(place),
            None => left / sharing,
        };
        let one = bounds(point(area.origin.x, top), size(area.size.width, height));
        top += height;
        one
    };
    places.iter().zip(&own).map(place_one).collect()
}

/// The width beyond which a pane with a picture has room that it does not need.
fn useful_width(place: &Place, height: f32, measures: &Measures) -> f32 {
    match &place.pane {
        Pane::Picture | Pane::Second => height * ASPECT,
        Pane::Column(inner) => {
            let mut fixed = 0.0;
            // How high the panes are for each pixel of width.
            let mut growth = 0.0;
            for place in inner {
                match &place.pane {
                    Pane::Stills => {
                        fixed += measures.label;
                        growth += 1.0 / STILLS / ASPECT;
                    }
                    _ if is_picture(place) => growth += 1.0 / ASPECT,
                    _ => fixed += own_height(place, size(0.0, height), measures).unwrap_or(0.0),
                }
            }
            (height - fixed).max(0.0) / growth
        }
        _ => f32::INFINITY,
    }
}

fn side_by_side(places: &[Place], area: Bounds<f32>, measures: &Measures) -> Vec<Bounds<f32>> {
    let Size { width, height } = area.size;
    let own = |place: &Place| {
        let of_pane = || match place.pane {
            Pane::Channels => Some(measures.channels),
            Pane::Second => Some((height * ASPECT).min(width * SECOND)),
            _ => None,
        };
        place.width.map(|own| own.of(width)).or_else(of_pane)
    };
    let rest = (width - places.iter().filter_map(own).sum::<f32>()).max(0.0);
    let is_beside = |place: &&Place| own(place).is_none() && !is_main(place);
    let least = |place: &Place| place.least.map_or(LEAST_WIDTH, |least| least.of(width));
    // A narrow window has no room for the last ones.
    let mut room = if places.iter().any(|place| own(place).is_none() && is_main(place)) { rest / 2.0 } else { rest };
    let has_room = |place: &&Place| {
        room -= least(place);
        room >= 0.0
    };
    let fitting = places.iter().filter(is_beside).take_while(has_room).count().max(1);
    let shown: Vec<&Place> = places.iter().filter(is_beside).take(fitting).collect();
    let beside = shown.len() as f32;
    let least: f32 = shown.iter().map(|place| least(place)).sum();
    let main = places.iter().find(|place| own(place).is_none() && is_main(place));
    let main = main.map_or(0.0, |place| match beside > 0.0 {
        true => useful_width(place, height, measures).min((rest - least).max(rest / 2.0)),
        false => rest,
    });
    let mut left = area.origin.x;
    let place_one = |place: &Place| {
        let width = match own(place) {
            Some(own) => own.min(width),
            None if is_main(place) => main,
            None if shown.iter().any(|one| std::ptr::eq(*one, place)) => (rest - main) / beside,
            None => 0.0,
        };
        let one = bounds(point(left, area.origin.y), size(width, height));
        left += width;
        one
    };
    places.iter().map(place_one).collect()
}

fn layer(place: &Place, area: Bounds<f32>, measures: &Measures) -> Bounds<f32> {
    let Size { width: whole_width, height: whole_height } = area.size;
    let edges = &place.edges;
    let from = |edge: Option<Length>, whole| edge.map(|edge| edge.of(whole));
    let (left, right) = (from(edges.left, whole_width), from(edges.right, whole_width));
    let (top, bottom) = (from(edges.top, whole_height), from(edges.bottom, whole_height));
    let between =
        |one: Option<f32>, other: Option<f32>, whole: f32| (whole - one.unwrap_or(0.0) - other.unwrap_or(0.0)).max(0.0);
    let of_pane = (place.pane == Pane::Channels).then_some(measures.channels);
    let width = from(place.width, whole_width).or(of_pane).unwrap_or(between(left, right, whole_width));
    let is_free = is_picture(place) && place.width.is_some();
    let width = if is_free { width.min(between(top, bottom, whole_height) * ASPECT) } else { width };
    let own = if is_free { Some(width / ASPECT) } else { own_height(place, area.size, measures) };
    let height = own.unwrap_or(between(top, bottom, whole_height));
    let x = left.unwrap_or_else(|| right.map_or(0.0, |right| whole_width - right - width));
    let y = top.unwrap_or_else(|| bottom.map_or(0.0, |bottom| whole_height - bottom - height));
    bounds(area.origin + point(x.max(0.0), y.max(0.0)), size(width.min(whole_width), height.min(whole_height)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{Layout, Shape};

    const MEASURES: Measures = Measures { tabs: 32.0, status: 24.0, channels: 232.0, line: 37.0, label: 25.0 };

    fn layout(name: &str) -> Layout {
        let folder = if name == "rail" { "files" } else { "tests/files" };
        let file = format!("{}/{folder}/layouts/{name}.kdl", env!("CARGO_MANIFEST_DIR"));
        Layout::read(&std::fs::read_to_string(file).expect("a file")).expect("a layout")
    }

    /// The width and height of the first pane that is wanted.
    fn room_for(layout: &Layout, window: (f32, f32), is_wanted: impl Fn(&Pane) -> bool) -> (f32, f32) {
        let panes = layout.panes(Shape::of(window.0, window.1), false);
        let placed = arrange(panes, size(window.0, window.1), &MEASURES);
        let Placed { area, .. } = placed.iter().find(|placed| is_wanted(&placed.place.pane)).expect("this pane");
        (area.size.width.round(), area.size.height.round())
    }

    #[test]
    fn pictures_are_as_large_as_on_the_mockups() {
        let is_picture = |pane: &Pane| *pane == Pane::Picture;
        for (name, window, picture) in [
            ("strip", (1920.0, 1169.0), (1580.0, 889.0)),
            ("rail", (1920.0, 1169.0), (1288.0, 725.0)),
            ("film", (1920.0, 1169.0), (1580.0, 889.0)),
            ("stack", (1440.0, 2529.0), (1440.0, 810.0)),
            ("desk", (4096.0, 1121.0), (1950.0, 1097.0)),
        ] {
            assert_eq!(room_for(&layout(name), window, is_picture), picture, "{name}");
        }
        assert_eq!(room_for(&layout("wall"), (1920.0, 1169.0), |pane| *pane == Pane::Wall), (1580.0, 889.0));
    }

    #[test]
    fn a_page_has_the_window_to_itself() {
        let places = [Place::of(Pane::Page), Place::of(Pane::Status)];
        let placed = arrange(&places, size(1920.0, 1169.0), &MEASURES);
        assert_eq!(placed[0].area.size, size(1920.0, 1145.0));
        assert_eq!(placed[1].area.size, size(1920.0, 24.0));
    }

    #[test]
    fn every_layout_keeps_its_panes_inside_and_apart() {
        let windows = [(1920.0, 1169.0), (960.0, 1169.0), (4096.0, 1121.0), (1440.0, 2529.0), (700.0, 500.0)];
        for name in ["cinema", "desk", "film", "rail", "stack", "strip", "tile", "wall"] {
            for (window, has_second) in windows.into_iter().flat_map(|window| [(window, false), (window, true)]) {
                let layout = layout(name);
                let panes = layout.panes(Shape::of(window.0, window.1), has_second);
                let placed = arrange(panes, size(window.0, window.1), &MEASURES);
                for (index, one) in placed.iter().enumerate() {
                    let end = one.area.bottom_right();
                    let is_inside = one.area.origin.x > -0.5
                        && one.area.origin.y > -0.5
                        && end.x < window.0 + 0.5
                        && end.y < window.1 + 0.5;
                    assert!(is_inside, "{name} in {window:?}: {one:?}");
                    for other in placed[..index].iter().filter(|other| !other.is_over && !one.is_over) {
                        let shared = one.area.intersect(&other.area).size;
                        assert!(shared.width < 0.5 || shared.height < 0.5, "{name} in {window:?}: {one:?}, {other:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn panes_beside_the_picture_have_an_edge_to_drag() {
        for (name, beside) in [("rail", 2), ("strip", 1), ("desk", 4), ("wall", 1), ("cinema", 0)] {
            let layout = layout(name);
            let placed = arrange(layout.panes(Shape::Wide, false), size(1920.0, 1169.0), &MEASURES);
            assert_eq!(placed.iter().filter(|placed| placed.is_beside).count(), beside, "{name}");
        }
    }

    #[test]
    fn nothing_covers_the_controls() {
        const CONTROLS: f32 = 74.0;
        for name in ["cinema", "tile"] {
            for window in [(1920.0, 1169.0), (1920.0, 1080.0), (4096.0, 1121.0), (960.0, 1169.0), (640.0, 480.0)] {
                let layout = layout(name);
                let mut placed =
                    arrange(layout.panes(Shape::of(window.0, window.1), true), size(window.0, window.1), &MEASURES);
                let above = make_room_for_controls(&mut placed, CONTROLS);
                let is_picture = |placed: &&Placed| placed.place.pane == Pane::Picture;
                let picture = fitted(placed.iter().find(is_picture).expect("a picture").area);
                let controls = bounds(
                    point(picture.left(), picture.bottom() - above - CONTROLS),
                    size(picture.size.width, CONTROLS),
                );
                for over in placed.iter().filter(|placed| placed.is_over) {
                    let shared = over.area.intersect(&controls).size;
                    assert!(shared.width < 0.5 || shared.height < 0.5, "{name} in {window:?}: {over:?}");
                }
            }
        }
    }

    #[test]
    fn a_picture_alone_leaves_no_strip_below_what_lies_over_it() {
        let tile = layout("tile");
        let placed = arrange(tile.panes(Shape::Wide, false), size(640.0, 480.0), &MEASURES);
        let status = placed.iter().find(|placed| placed.place.pane == Pane::Status).expect("this pane");
        assert_eq!(status.area.bottom_right().y, 480.0);
    }

    #[test]
    fn chat_keeps_room_in_every_window() {
        let is_chat = |pane: &Pane| matches!(pane, Pane::Chat(_));
        for name in ["cinema", "desk", "film", "rail", "stack", "strip", "wall"] {
            for window in [(1920.0, 1169.0), (960.0, 1169.0), (1440.0, 2529.0), (1280.0, 720.0)] {
                let (width, height) = room_for(&layout(name), window, is_chat);
                assert!(width >= 239.0 && height >= 160.0, "{name} in {window:?}: {width} x {height}");
            }
        }
        let (width, height) = room_for(&layout("rail"), (640.0, 480.0), is_chat);
        assert!(width >= 239.0 && height >= 160.0, "{width} x {height}");
    }
}
