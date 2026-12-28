//! The icons of the app, which are part of the program.

use std::borrow::Cow;

use gpui::{AssetSource, SharedString, Styled, Svg, svg};

/// All icons by their names.
const ICONS: [(&str, &[u8]); 11] = [
    ("chat", include_bytes!("../files/icons/chat.svg")),
    ("clip", include_bytes!("../files/icons/clip.svg")),
    ("fullscreen", include_bytes!("../files/icons/fullscreen.svg")),
    ("library", include_bytes!("../files/icons/library.svg")),
    ("muted", include_bytes!("../files/icons/muted.svg")),
    ("pause", include_bytes!("../files/icons/pause.svg")),
    ("play", include_bytes!("../files/icons/play.svg")),
    ("record", include_bytes!("../files/icons/record.svg")),
    ("second", include_bytes!("../files/icons/second.svg")),
    ("settings", include_bytes!("../files/icons/settings.svg")),
    ("sound", include_bytes!("../files/icons/sound.svg")),
];

/// Hands the icons to GPUI.
pub struct Icons;

impl AssetSource for Icons {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        Ok(ICONS.iter().find(|(name, _)| *name == path).map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, _: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(ICONS.iter().map(|(name, _)| (*name).into()).collect())
    }
}

/// The icon with this name. It has the color of text.
pub fn icon(name: &'static str) -> Svg {
    svg().path(name).size_5().flex_none()
}
