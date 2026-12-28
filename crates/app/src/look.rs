//! Looks: the fonts, sizes and colors of the app. Each one is a text file.

use gpui::{Font, FontFallbacks, FontWeight, Global, Hsla, Pixels, Rgba, SharedString, px};

use crate::file::{File, Mistake, number};
use crate::settings::{
    BADGE_SIZE, CHAT_OPACITY, EMOTE_SIZE, FONT, NAME_COLORS, NAMES_FONT, ROW_GAP, Settings, TEXT_SIZE, TIMESTAMPS,
    TINT_ROWS,
};

/// Hours and minutes of a whole day.
const HOURS_24: &str = "%H:%M";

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
    /// The height of a badge.
    pub badge: Pixels,
    /// How messages show when they were sent, in the letters of `strftime`. Empty if they do not.
    pub time_format: SharedString,
    /// How the colors of names are treated.
    pub name_colors: NameColors,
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

/// How the colors that chatters chose are treated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameColors {
    /// They move toward white or black until they can be read.
    Readable,
    /// They stay as they are.
    AsChosen,
    /// All names have the color of text.
    None,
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
            badge: px(18.0),
            time_format: match timestamps.as_bool() {
                Some(true) => HOURS_24.into(),
                Some(false) => SharedString::default(),
                None => return Err(file.mistake(node, "timestamps is #true or #false")),
            },
            name_colors: NameColors::Readable,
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

    /// The same look with what the viewer chose for all looks.
    pub fn changed_by(mut self, settings: &Settings) -> Self {
        if let Some(size) = settings.chosen_amount(&TEXT_SIZE).map(px) {
            let growth = size / self.size;
            self.size = size;
            for length in [&mut self.line_height, &mut self.bar_height, &mut self.status_height] {
                *length *= growth;
            }
        }
        let sizes = [(&mut self.gap, &ROW_GAP), (&mut self.emote, &EMOTE_SIZE), (&mut self.badge, &BADGE_SIZE)];
        for (length, setting) in sizes {
            if let Some(chosen) = settings.chosen_amount(setting) {
                *length = px(chosen);
            }
        }
        for (font, setting) in [(&mut self.font, &FONT), (&mut self.name_font, &NAMES_FONT)] {
            if settings.chosen(setting).is_some() {
                font.family = settings.text(setting);
            }
        }
        match settings.text(&TIMESTAMPS).as_ref() {
            "off" => self.time_format = SharedString::default(),
            "24 h" => self.time_format = HOURS_24.into(),
            "12 h" => self.time_format = "%-I:%M %p".into(),
            _ => {}
        }
        match settings.text(&TINT_ROWS).as_ref() {
            "off" => self.stripe = self.panel,
            "on" if self.stripe == self.panel => self.stripe = self.panel.blend(self.text.opacity(0.05)),
            _ => {}
        }
        self.name_colors = match settings.text(&NAME_COLORS).as_ref() {
            "as chosen" => NameColors::AsChosen,
            "none" => NameColors::None,
            _ => NameColors::Readable,
        };
        if settings.chosen(&CHAT_OPACITY).is_some() {
            self.over = self.over.alpha(settings.amount(&CHAT_OPACITY) as f32 / 100.0);
        }
        self
    }

    /// The same look with the colors of a base16 or base24 scheme.
    pub fn painted(mut self, scheme: &str) -> Result<Self, &'static str> {
        let colors: Vec<Hsla> = (0..16)
            .map(|number| {
                let name = format!("base{number:02x}:");
                let line = scheme.lines().find_map(|line| {
                    let line = line.trim();
                    line.get(..name.len()).filter(|start| start.eq_ignore_ascii_case(&name))?;
                    Some(line[name.len()..].trim_start_matches([' ', '"', '\'', '#']))
                })?;
                Rgba::try_from(format!("#{}", line.get(..6)?).as_str()).ok().map(Hsla::from)
            })
            .collect::<Option<_>>()
            .ok_or("this file has no colors from base00 to base0F")?;
        let (behind, text, red, blue) = (colors[0], colors[5], colors[8], colors[13]);
        self.panel = behind;
        self.bar = behind.blend(colors[1].opacity(0.6));
        self.void = behind.blend(gpui::black().opacity(0.25));
        self.stripe = if self.stripe == self.panel { behind } else { behind.blend(colors[1].opacity(0.5)) };
        self.picked = colors[1];
        self.line = colors[2];
        self.text = text;
        self.dim = colors[4];
        self.faint = colors[3];
        (self.current, self.alert, self.recording) = (blue, red, red);
        self.alert_fill = behind.blend(red.opacity(0.15));
        (self.over, self.over_text, self.over_dim) = (behind.alpha(self.over.a), text, colors[4]);
        Ok(self)
    }

    /// The color for the name of a chatter who chose `color`.
    pub fn name_color(&self, color: Option<Hsla>) -> Hsla {
        match (self.name_colors, color) {
            (NameColors::None, _) => self.text,
            (_, None) => self.dim,
            (NameColors::AsChosen, Some(color)) => color,
            (NameColors::Readable, Some(color)) => self.readable(color),
        }
    }

    /// Moves a color that a chatter chose toward white or black, until it can be read on the panel.
    fn readable(&self, color: Hsla) -> Hsla {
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

    const LOOKS: [(&str, &str); 4] = [
        ("quiet", include_str!("../files/looks/quiet.kdl")),
        ("terminal", include_str!("../files/looks/terminal.kdl")),
        ("roomy", include_str!("../files/looks/roomy.kdl")),
        ("paper", include_str!("../files/looks/paper.kdl")),
    ];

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
    fn a_scheme_paints_a_look() {
        let scheme: String =
            (0..16).map(|number| format!("  base{number:02X}: \"#{number:x}{number:x}0000\"\n")).collect();
        let painted = look(LOOKS[0].1).expect("a look").painted(&format!("palette:\n{scheme}")).expect("a scheme");
        assert_eq!(painted.text, Hsla::from(Rgba::try_from("#550000").expect("a color")));
        assert!(look(LOOKS[0].1).expect("a look").painted("base00: \"000000\"").is_err());
    }

    #[test]
    fn text_grows_with_its_line() {
        let mut settings = Settings::default();
        let before = look(LOOKS[3].1).expect("a look");
        settings.choose(&TEXT_SIZE, Some(crate::settings::Value::Amount(27.0)));
        let after = before.clone().changed_by(&settings);
        assert_eq!((after.size, after.line_height), (px(27.0), before.line_height * 2.0));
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
