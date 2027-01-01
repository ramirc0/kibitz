//! The icons of the app, which are part of the program. All but that of the viewers are from Lucide.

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
    Category "gamepad-2",
    Chat "message-square",
    Clip "scissors",
    ChannelList "panel-left",
    Close "x",
    Copy "copy",
    Day "calendar",
    Delete "trash",
    Filters "funnel",
    Folder "folder",
    Forward "rotate-cw",
    Fullscreen "maximize",
    Hide "eye-off",
    Highlight "highlighter",
    Keep "bookmark",
    Keys "keyboard",
    Layout "layout-dashboard",
    LeaveFullscreen "minimize",
    Theme "palette",
    Muted "volume-x",
    Newest "arrow-down",
    NextOne "skip-forward",
    Note "pencil",
    Offline "radio-off",
    Pause "pause",
    PictureInPicture "picture-in-picture-2",
    Pin "pin",
    Play "play",
    Record "circle-dot",
    Recordings "film",
    Reply "reply",
    Restore "undo-2",
    Rewind "rotate-ccw",
    Save "check",
    Search "search",
    Settings "settings",
    SignIn "log-in",
    Sound "volume-2",
    Stats "gauge",
    Stop "circle-stop",
    Update "circle-arrow-up",
    Uptime "clock",
    Video "monitor-play",
    VideoFile "file-video-camera",
    Viewers "viewer",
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
