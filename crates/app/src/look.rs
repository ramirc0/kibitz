//! Looks: the fonts, sizes and colors of the app. Each one is a text file.

use gpui::{Font, FontFallbacks, FontWeight, Global, Hsla, Pixels, Rgba, px};

use crate::file::{File, Mistake, number};

/// The looks that ship with the app. None of them is a default.
pub const LOOKS: [(&str, &str); 4] = [
    ("quiet", include_str!("../looks/quiet.kdl")),
    ("terminal", include_str!("../looks/terminal.kdl")),
    ("roomy", include_str!("../looks/roomy.kdl")),
    ("paper", include_str!("../looks/paper.kdl")),
];

/// The fonts, sizes and colors of the app.
#[derive(Clone, Debug)]
pub struct Look {
    /// The font of text.
    pub font: Font,
    /// The font of names.
    pub name_font: Font,
    /// The size of text.
    pub size: Pixels,
    /// The height of a line of text.
    pub line_height: Pixels,
    /// The room between two messages.
    pub gap: Pixels,
    /// The height of an emote.
    pub emote: Pixels,
    /// The room between text and the edge of its pane.
    pub padding: Pixels,
    /// The height of the tabs.
    pub bar_height: Pixels,
    /// The height of the line at the bottom.
    pub status_height: Pixels,
    /// Whether messages show when they were sent.
    pub timestamps: bool,
    /// Behind and between the panes.
    pub void: Hsla,
    /// Behind chat and lists.
    pub panel: Hsla,
    /// Behind the tabs and the line at the bottom.
    pub bar: Hsla,
    /// Behind the channel that is watched.
    pub picked: Hsla,
    /// Behind every other message.
    pub stripe: Hsla,
    /// Between panes.
    pub line: Hsla,
    /// Text.
    pub text: Hsla,
    /// Text that matters less.
    pub dim: Hsla,
    /// Text that matters least.
    pub faint: Hsla,
    /// Marks the pane or message that keys act on.
    pub current: Hsla,
    /// Needs the viewer.
    pub alert: Hsla,
    /// Behind what needs the viewer.
    pub alert_fill: Hsla,
    /// Marks a recording.
    pub recording: Hsla,
    /// Behind text over a picture.
    pub over: Hsla,
    /// Text over a picture.
    pub over_text: Hsla,
    /// Text over a picture that matters less.
    pub over_dim: Hsla,
}

impl Global for Look {}

impl Look {
    /// Reads a look from the text of its file. A file has to set everything.
    ///
    /// Characters that its fonts lack come from `fallbacks`.
    pub fn read(text: &str, fallbacks: &FontFallbacks) -> Result<Self, Mistake> {
        let file = File::read(text)?;
        let font = |name| {
            let (node, value) = file.value(name)?;
            let font = value.as_string().ok_or_else(|| file.mistake(node, format!("{name} is the name of a font")))?;
            let font = Font { fallbacks: Some(fallbacks.clone()), ..gpui::font(font.to_owned()) };
            Ok(font)
        };
        let size = |name| {
            let (node, value) = file.value(name)?;
            number(value).map(px).ok_or_else(|| file.mistake(node, format!("{name} is a number of pixels")))
        };
        let color = |name| {
            let (node, value) = file.value(name)?;
            let color = value.as_string().and_then(|color| Rgba::try_from(color).ok());
            color.map(Hsla::from).ok_or_else(|| file.mistake(node, format!("{name} is a color such as \"#1b1b1e\"")))
        };
        let (node, timestamps) = file.value("timestamps")?;
        Ok(Self {
            font: font("font")?,
            name_font: Font { weight: FontWeight::SEMIBOLD, ..font("name-font")? },
            size: size("size")?,
            line_height: size("line-height")?,
            gap: size("gap")?,
            emote: size("emote")?,
            padding: size("padding")?,
            bar_height: size("bar-height")?,
            status_height: size("status-height")?,
            timestamps: timestamps.as_bool().ok_or_else(|| file.mistake(node, "timestamps is #true or #false"))?,
            void: color("void")?,
            panel: color("panel")?,
            bar: color("bar")?,
            picked: color("picked")?,
            stripe: color("stripe")?,
            line: color("line")?,
            text: color("text")?,
            dim: color("dim")?,
            faint: color("faint")?,
            current: color("current")?,
            alert: color("alert")?,
            alert_fill: color("alert-fill")?,
            recording: color("recording")?,
            over: color("over")?,
            over_text: color("over-text")?,
            over_dim: color("over-dim")?,
        })
    }

    /// Moves a color that a chatter chose toward white or black, until it can be read on the panel.
    pub fn readable(&self, color: Hsla) -> Hsla {
        let panel = luminance(self.panel);
        let step = if panel < 0.25 { 0.04 } else { -0.04 };
        let mut color = color;
        while contrast(luminance(color), panel) < 4.5 && (0.0..1.0).contains(&(color.l + step)) {
            color.l += step;
        }
        color
    }
}

/// How bright a color is, from 0 to 1.
fn luminance(color: Hsla) -> f32 {
    let Rgba { r, g, b, .. } = color.into();
    0.2126 * r.powf(2.2) + 0.7152 * g.powf(2.2) + 0.0722 * b.powf(2.2)
}

fn contrast(one: f32, other: f32) -> f32 {
    (one.max(other) + 0.05) / (one.min(other) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(text: &str) -> Result<Look, Mistake> {
        Look::read(text, &FontFallbacks::from_fonts(Vec::new()))
    }

    #[test]
    fn every_look_that_ships_can_be_read() {
        for (name, text) in LOOKS {
            look(text).unwrap_or_else(|mistake| panic!("{name}, {mistake}"));
        }
    }

    #[test]
    fn a_mistake_names_its_line() {
        let text = LOOKS[0].1;
        let line = text.lines().position(|line| line.starts_with("panel")).expect("a panel") + 1;
        let wrong = text.replace("panel \"#111113\"", "panel \"grayish\"");
        let mistake = look(&wrong).expect_err("a mistake");
        assert_eq!(mistake, Mistake { line, problem: "panel is a color such as \"#1b1b1e\"".to_owned() });
        assert_eq!(look("size 1\nfont \"A").expect_err("a mistake").line, 2);
    }

    #[test]
    fn names_can_be_read_on_every_look() {
        for (name, text) in LOOKS {
            let look = look(text).expect("a look");
            for color in ["#0000ff", "#ffff00", "#000000", "#ffffff", "#8a2be2"] {
                let color = look.readable(Rgba::try_from(color).expect("a color").into());
                assert!(contrast(luminance(color), luminance(look.panel)) > 4.2, "{name}");
            }
        }
    }
}
