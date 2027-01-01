//! Themes: the fonts, sizes and colors of the app. Each one is a text file.

use std::sync::Arc;

use gpui::{Font, FontFallbacks, FontFeatures, FontWeight, Global, Hsla, Pixels, Rgba, SharedString, px};

use crate::file::{File, Mistake, number};
use crate::layout::arrangement::Measures;
use crate::scheme::Scheme;
use crate::settings::{
    BADGE_SIZE, CHAT_OPACITY, EMOTE_SIZE, FONT, NAME_COLORS, NAMES_FONT, ROW_GAP, Settings, TEXT_SIZE, TIMESTAMPS,
    TINT_ROWS,
};

/// The size of text for which the parts of the app are measured.
const MEASURED_AT: f32 = 13.0;

/// Hours and minutes of a whole day.
const HOURS_24: &str = "%H:%M";

/// The fonts, sizes and colors of the app.
#[derive(Clone, Debug)]
pub struct Theme {
    /// The font of text.
    pub font: Font,
    /// The font of names.
    pub name_font: Font,
    /// The font of keys, codes and files.
    pub code_font: Font,
    /// The size of text.
    pub size: Pixels,
    /// How much larger names are than other text.
    pub name_growth: Pixels,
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
    /// The width of the list of channels.
    pub list_width: Pixels,
    /// The height of a badge.
    pub badge: Pixels,
    /// How round boxes and buttons are.
    pub radius: Pixels,
    /// How the current channel stands out in the tabs.
    pub current_tab: CurrentTab,
    /// How the line at the bottom names what the keys do.
    pub mode: ModeStyle,
    /// Whether the tabs have the faces of channels.
    pub has_faces_in_tabs: bool,
    /// Whether the list of channels has their faces.
    pub has_faces_in_list: bool,
    /// Whether chats have a frame with their title on its upper side, and switches are text.
    pub is_framed: bool,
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
    /// Text on that color.
    pub on_current: Hsla,
    /// Behind boxes that lie over everything.
    pub raised: Hsla,
    /// Around those boxes.
    pub edge: Hsla,
    /// Behind the names of the settings and the file beside them.
    pub shelf: Hsla,
    /// Behind keys and buttons.
    pub key: Hsla,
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
    /// How much of a picture the chat over it hides, from 0 to 1.
    pub chat_opacity: f32,
}

/// How the current channel stands out in the tabs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CurrentTab {
    /// It is a little lighter.
    Picked,
    /// It has the color that marks what is current.
    Filled,
    /// It has a line below.
    Underlined,
}

/// How the line at the bottom names what the keys do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModeStyle {
    /// In capitals.
    Plain,
    /// In capitals on the color that marks what is current.
    Filled,
    /// In the slanted font of names.
    Italic,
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

impl Global for Theme {}

impl Theme {
    /// Reads a theme from the text of its file. A file has to set everything.
    ///
    /// Characters that its fonts lack come from `fallbacks`.
    pub fn read(text: &str, fallbacks: &FontFallbacks) -> Result<Self, Mistake> {
        let file = File::read(text)?;
        let font = |name| {
            let (node, value) = file.value(name)?;
            let font = value.as_string().ok_or_else(|| file.mistake(node, format!("{name} is the name of a font")))?;
            // Digits of one width, so that a time does not move the text behind it.
            let features = FontFeatures(Arc::new(vec![("tnum".to_owned(), 1)]));
            let font = Font { fallbacks: Some(fallbacks.clone()), features, ..gpui::font(font.to_owned()) };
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
        let switch = |name| {
            let (node, value) = file.value(name)?;
            value.as_bool().ok_or_else(|| file.mistake(node, format!("{name} is #true or #false")))
        };
        let (node, current_tab) = file.value("current-tab")?;
        let (mode_node, mode) = file.value("mode")?;
        Ok(Self {
            font: font("font")?,
            name_font: Font { weight: FontWeight::SEMIBOLD, ..font("name-font")? },
            code_font: font("code-font")?,
            size: size("size")?,
            name_growth: size("name-growth")?,
            line_height: size("line-height")?,
            gap: size("gap")?,
            emote: size("emote")?,
            padding: size("padding")?,
            bar_height: size("bar-height")?,
            status_height: size("status-height")?,
            list_width: size("list-width")?,
            badge: size("badge")?,
            radius: size("radius")?,
            current_tab: match current_tab.as_string() {
                Some("picked") => CurrentTab::Picked,
                Some("filled") => CurrentTab::Filled,
                Some("underlined") => CurrentTab::Underlined,
                _ => return Err(file.mistake(node, "current-tab is picked, filled or underlined")),
            },
            mode: match mode.as_string() {
                Some("plain") => ModeStyle::Plain,
                Some("filled") => ModeStyle::Filled,
                Some("italic") => ModeStyle::Italic,
                _ => return Err(file.mistake(mode_node, "mode is plain, filled or italic")),
            },
            has_faces_in_tabs: switch("faces-in-tabs")?,
            has_faces_in_list: switch("faces-in-list")?,
            is_framed: switch("frames")?,
            time_format: if switch("timestamps")? { HOURS_24.into() } else { SharedString::default() },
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
            on_current: color("on-current")?,
            raised: color("raised")?,
            edge: color("edge")?,
            shelf: color("shelf")?,
            key: color("key")?,
            alert: color("alert")?,
            alert_fill: color("alert-fill")?,
            recording: color("recording")?,
            over: color("over")?,
            over_text: color("over-text")?,
            over_dim: color("over-dim")?,
            chat_opacity: color("over")?.a,
        })
    }

    /// The same theme with what the viewer chose for all themes.
    pub fn changed_by(mut self, settings: &Settings) -> Self {
        if let Some(size) = settings.chosen_amount(&TEXT_SIZE).map(px) {
            let growth = size / self.size;
            self.size = size;
            let lengths = [
                &mut self.name_growth,
                &mut self.line_height,
                &mut self.gap,
                &mut self.emote,
                &mut self.badge,
                &mut self.padding,
                &mut self.bar_height,
                &mut self.status_height,
                &mut self.list_width,
            ];
            for length in lengths {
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
            "original" => NameColors::AsChosen,
            "none" => NameColors::None,
            _ => NameColors::Readable,
        };
        if settings.chosen(&CHAT_OPACITY).is_some() {
            self.chat_opacity = settings.amount(&CHAT_OPACITY) as f32 / 100.0;
        }
        self
    }

    /// The same theme with the colors of a scheme.
    pub fn painted(mut self, Scheme(colors): &Scheme) -> Self {
        let (behind, text, red, blue) = (colors[0], colors[5], colors[8], colors[13]);
        self.panel = behind;
        self.bar = behind.blend(colors[1].opacity(0.6));
        // Much black on white looks dirty.
        let shade = if luminance(behind) > 0.5 { 0.05 } else { 0.25 };
        self.void = behind.blend(gpui::black().opacity(shade));
        self.stripe = if self.stripe == self.panel { behind } else { behind.blend(colors[1].opacity(0.5)) };
        self.picked = colors[1];
        self.line = colors[2];
        self.text = text;
        self.dim = colors[4];
        self.faint = colors[3];
        (self.current, self.alert, self.recording) = (blue, red, red);
        (self.on_current, self.raised, self.edge) = (behind, behind.blend(colors[1].opacity(0.6)), colors[2]);
        (self.shelf, self.key) = (self.void, colors[2]);
        self.alert_fill = behind.blend(red.opacity(0.15));
        (self.over, self.over_text, self.over_dim) = (behind.alpha(self.over.a), text, colors[4]);
        self
    }

    /// A length that is `length` pixels beside text of 13 pixels, and grows with the text.
    pub fn scaled(&self, length: f32) -> Pixels {
        self.size * (length / MEASURED_AT)
    }

    /// The lengths that panes have by themselves.
    pub fn measures(&self) -> Measures {
        let line = self.size * 1.7;
        Measures {
            tabs: self.bar_height.into(),
            status: self.status_height.into(),
            channels: self.list_width.into(),
            line: (line + self.scaled(15.0)).into(),
            label: self.scaled(25.0).into(),
        }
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

    const THEMES: [(&str, &str); 4] = [
        ("quiet", include_str!("../files/themes/quiet.kdl")),
        ("terminal", include_str!("../tests/files/themes/terminal.kdl")),
        ("roomy", include_str!("../tests/files/themes/roomy.kdl")),
        ("paper", include_str!("../tests/files/themes/paper.kdl")),
    ];

    fn theme(text: &str) -> Result<Theme, Mistake> {
        Theme::read(text, &FontFallbacks::from_fonts(Vec::new()))
    }

    #[test]
    fn every_theme_can_be_read() {
        for (name, text) in THEMES {
            theme(text).unwrap_or_else(|mistake| panic!("{name}, {mistake}"));
        }
    }

    #[test]
    fn a_mistake_names_its_line() {
        let text = THEMES[0].1;
        let line = text.lines().position(|line| line.starts_with("panel")).expect("a panel") + 1;
        let wrong = text.replace("panel \"#111113\"", "panel \"grayish\"");
        let mistake = theme(&wrong).expect_err("a mistake");
        assert_eq!(mistake, Mistake { line, problem: "panel is a color such as \"#1b1b1e\"".to_owned() });
        assert_eq!(theme("size 1\nfont \"A").expect_err("a mistake").line, 2);
    }

    #[test]
    fn a_scheme_paints_a_theme() {
        let scheme = Scheme::open("miami").expect("a scheme");
        let painted = theme(THEMES[0].1).expect("a theme").painted(&scheme);
        assert_eq!((painted.panel, painted.text), (scheme.0[0], scheme.0[5]));
    }

    #[test]
    fn the_opacity_of_chat_leaves_everything_else_over_the_picture() {
        let before = theme(THEMES[0].1).expect("a theme");
        let mut settings = Settings::default();
        settings.choose(&CHAT_OPACITY, Some(crate::settings::Value::Amount(0.0)));
        let after = before.clone().changed_by(&settings);
        assert_eq!((before.chat_opacity, after.chat_opacity), (before.over.a, 0.0));
        assert_eq!(after.over, before.over);
    }

    #[test]
    fn text_grows_with_its_line() {
        let mut settings = Settings::default();
        let before = theme(THEMES[3].1).expect("a theme");
        settings.choose(&TEXT_SIZE, Some(crate::settings::Value::Amount(27.0)));
        let after = before.clone().changed_by(&settings);
        assert_eq!((after.size, after.line_height), (px(27.0), before.line_height * 2.0));
        assert_eq!((after.list_width, after.padding), (before.list_width * 2.0, before.padding * 2.0));
        assert_eq!(after.scaled(32.0), before.scaled(32.0) * 2.0);
    }

    #[test]
    fn names_can_be_read_on_every_theme() {
        for (name, text) in THEMES {
            let theme = theme(text).expect("a theme");
            for color in ["#0000ff", "#ffff00", "#000000", "#ffffff", "#8a2be2"] {
                let color = theme.readable(Rgba::try_from(color).expect("a color").into());
                assert!(contrast(luminance(color), luminance(theme.panel)) > 4.2, "{name}");
            }
        }
    }
}
