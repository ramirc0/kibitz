//! The icons of the app. They are from Lucide, and part of the program.

use std::borrow::Cow;

use gpui::{AssetSource, IntoElement, Pixels, SharedString, Styled, TransformationMatrix, canvas};

macro_rules! icons {
    ($($icon:ident $file:literal,)*) => {
        /// What an icon stands for.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Icon {
            $(#[doc = concat!("Drawn by `", $file, ".svg`.")] $icon,)*
        }

        impl Icon {
            fn file(self) -> &'static str {
                match self {
                    $(Self::$icon => $file,)*
                }
            }
        }

        const FILES: &[(&str, &[u8])] = &[$(($file, include_bytes!(concat!("../files/icons/", $file, ".svg"))),)*];
    };
}

icons! {
    Account "user",
    Add "plus",
    Advanced "sliders-horizontal",
    Alerts "bell",
    Badges "badge-check",
    Browser "external-link",
    Chat "message-square",
    Clip "scissors",
    Close "x",
    Copy "copy",
    Delete "trash",
    Filters "funnel",
    Folder "folder",
    Fullscreen "maximize",
    Hide "eye-off",
    Highlight "highlighter",
    Keep "bookmark",
    Keys "keyboard",
    Layout "layout-dashboard",
    LeaveFullscreen "minimize",
    Look "palette",
    Muted "volume-x",
    NextOne "skip-forward",
    Note "pencil",
    Pause "pause",
    Pin "pin",
    Play "play",
    Record "circle-dot",
    Recordings "film",
    Reply "reply",
    Restore "undo-2",
    Search "search",
    Settings "settings",
    SignIn "log-in",
    Sound "volume-2",
    Stats "gauge",
    Stop "circle-stop",
    Video "monitor-play",
    VideoFile "file-video-camera",
    Viewers "users",
}

/// Hands the icons to GPUI.
pub struct Icons;

impl AssetSource for Icons {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        Ok(FILES.iter().find(|(file, _)| *file == path).map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, _: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(FILES.iter().map(|(file, _)| (*file).into()).collect())
    }
}

/// An icon in the color of the text around it, also while the mouse is over that.
pub fn icon(icon: Icon, size: Pixels) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, cx| {
            let color = window.text_style().color;
            let file = icon.file().into();
            if let Err(error) = window.paint_svg(bounds, file, None, TransformationMatrix::unit(), color, cx) {
                log::warn!("{icon:?} cannot be drawn: {error:#}");
            }
        },
    )
    .flex_none()
    .size(size)
}
