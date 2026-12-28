//! Color schemes: those of the Tinted Theming collection by their names, and files in its format.

use gpui::{Hsla, Rgba};

use crate::setup::expanded;

/// One scheme in each line: its name, and the colors from base00 to base0F.
const COLLECTION: &str = include_str!("../files/schemes/schemes.txt");

/// The sixteen colors of a base16 scheme. A base24 scheme begins with them too.
#[derive(Clone, Debug, PartialEq)]
pub struct Scheme(pub [Hsla; 16]);

impl Scheme {
    /// The names of all schemes that ship, in order.
    pub fn names() -> impl Iterator<Item = &'static str> {
        COLLECTION.lines().filter_map(|line| line.split(' ').next())
    }

    /// The name of a scheme that ships, from what somebody typed, such as `Rosé Pine` or `Tokyo Night Dark`.
    pub fn name_from(words: &str) -> Option<&'static str> {
        let wanted = words.trim().to_lowercase().replace([' ', '_'], "-").replace('é', "e");
        Self::names().find(|name| *name == wanted)
    }

    /// The scheme with this name, or the one in this file.
    ///
    /// # Errors
    ///
    /// Fails if there is neither, or if the file holds no scheme.
    pub fn open(name_or_file: &str) -> Result<Self, String> {
        if let Some(name) = Self::name_from(name_or_file) {
            let line = COLLECTION.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix(' '));
            let colors = line.into_iter().flat_map(|line| line.split(' ').map(color));
            return Self::from_colors(colors);
        }
        let text = std::fs::read_to_string(expanded(name_or_file));
        Self::read(&text.map_err(|_| format!("There is no color scheme {name_or_file}"))?)
    }

    /// Reads the YAML of a scheme.
    fn read(text: &str) -> Result<Self, String> {
        Self::from_colors((0..16).map(|number| {
            let name = format!("base{number:02x}:");
            let line = text.lines().map(str::trim).find_map(|line| {
                line.get(..name.len()).filter(|start| start.eq_ignore_ascii_case(&name))?;
                Some(&line[name.len()..])
            })?;
            color(line.trim_start_matches([' ', '"', '\'', '#']).get(..6)?)
        }))
    }

    fn from_colors(colors: impl Iterator<Item = Option<Hsla>>) -> Result<Self, String> {
        let colors: Option<Vec<Hsla>> = colors.collect();
        let colors = colors.and_then(|colors| colors.try_into().ok());
        colors.map(Self).ok_or_else(|| "The color scheme has no colors from base00 to base0F".to_owned())
    }
}

fn color(digits: &str) -> Option<Hsla> {
    Rgba::try_from(format!("#{digits}").as_str()).ok().map(Hsla::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_scheme_that_ships_can_be_opened() {
        assert!(Scheme::names().count() > 500);
        for name in Scheme::names() {
            assert!(Scheme::open(name).is_ok(), "{name}");
        }
    }

    #[test]
    fn a_name_can_be_typed_as_people_write_it() {
        assert_eq!(Scheme::name_from("Miami"), Some("miami"));
        assert_eq!(Scheme::name_from("Tokyo Night Dark"), Some("tokyo-night-dark"));
        assert_eq!(Scheme::name_from("Rosé Pine"), Some("rose-pine"));
        assert_eq!(Scheme::open("Mimia").expect_err("no scheme"), "There is no color scheme Mimia");
    }

    #[test]
    fn a_file_holds_sixteen_colors() {
        let lines: String =
            (0..16).map(|number| format!("  base{number:02X}: \"#{number:x}{number:x}0000\"\n")).collect();
        let scheme = Scheme::read(&format!("palette:\n{lines}")).expect("a scheme");
        assert_eq!(Some(scheme.0[5]), color("550000"));
        assert!(Scheme::read("base00: \"000000\"").is_err());
    }
}
