//! The media keys of the keyboard, and what the desktop shows about the picture.

use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use souvlaki::{MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, PlatformConfig};

/// What the desktop shows.
#[derive(Clone, Default, PartialEq)]
pub struct Showing {
    /// The channel.
    pub channel: String,
    /// The title of its stream.
    pub title: String,
    /// Whether the picture stands still.
    pub is_paused: bool,
}

/// The connection to the media keys. It ends when this is dropped.
pub struct MediaKeys {
    controls: MediaControls,
    showing: Showing,
}

impl MediaKeys {
    /// Listens to the media keys, if the system has them.
    pub fn listen() -> Option<(Self, UnboundedReceiver<MediaControlEvent>)> {
        if cfg!(test) {
            return None;
        }
        let config = PlatformConfig { display_name: "Kibitz", dbus_name: env!("CARGO_BIN_NAME"), hwnd: None };
        let (sender, events) = unbounded();
        let listen = || {
            let mut controls = MediaControls::new(config)?;
            controls.attach(move |event| drop(sender.unbounded_send(event)))?;
            Ok::<_, souvlaki::Error>(controls)
        };
        let controls = listen().inspect_err(|error| log::info!("no media keys: {error:?}")).ok()?;
        Some((Self { controls, showing: Showing::default() }, events))
    }

    /// Tells the desktop what shows, if that has changed.
    pub fn tell(&mut self, showing: Showing) {
        if showing == self.showing {
            return;
        }
        let about =
            MediaMetadata { title: Some(&showing.title), artist: Some(&showing.channel), ..MediaMetadata::default() };
        let playback = match showing.is_paused {
            true => MediaPlayback::Paused { progress: None },
            false => MediaPlayback::Playing { progress: None },
        };
        let told = self.controls.set_metadata(about).and_then(|()| self.controls.set_playback(playback));
        if let Err(error) = told {
            log::debug!("the desktop does not listen: {error:?}");
        }
        self.showing = showing;
    }
}
