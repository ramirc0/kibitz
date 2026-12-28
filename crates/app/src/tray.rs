//! The icon in the tray of a Linux desktop. It shows that the app still runs while no window says so.
//!
//! A Mac needs none, because the app stays in the Dock.

/// What a click on the icon or in its menu asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Wish {
    /// Show the window.
    Open,
    /// End the recording of this channel.
    Stop(String),
    /// End the app.
    Quit,
}

/// What the icon has to tell.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    /// The channels that are recorded: how Twitch calls them, and how they write their names.
    pub recorded: Vec<(String, String)>,
    /// Whether the app has a window.
    pub has_window: bool,
    /// Whether channels are recorded as soon as they are live.
    pub waits: bool,
}

impl Shown {
    /// Whether there is anything that the viewer could overlook.
    fn matters(&self) -> bool {
        !self.has_window || !self.recorded.is_empty()
    }

    /// What goes on, in a few words.
    pub fn in_words(&self) -> String {
        match self.recorded.as_slice() {
            [] if self.waits => "Waiting to record".to_owned(),
            [] => String::new(),
            recorded => {
                let names: Vec<&str> = recorded.iter().map(|(_, name)| name.as_str()).collect();
                format!("Recording {}", names.join(", "))
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub use linux::Tray;

#[cfg(target_os = "linux")]
mod linux {
    use std::sync::mpsc::{Sender, channel};
    use std::thread;

    use futures::channel::mpsc::UnboundedSender;
    use ksni::blocking::{Handle, TrayMethods};
    use ksni::menu::StandardItem;
    use ksni::{Icon, MenuItem, ToolTip};

    use super::{Shown, Wish};

    /// The width and height of the icon.
    const SIZE: i32 = 44;

    /// The icon in the tray.
    pub struct Tray {
        told: Shown,
        shown: Sender<Shown>,
    }

    impl Tray {
        /// Prepares the icon. It shows once there is something to tell.
        pub fn open(wishes: UnboundedSender<Wish>) -> Self {
            let (shown, changes) = channel::<Shown>();
            // The desktop may take a while to answer.
            thread::spawn(move || {
                let mut icon: Option<Handle<Item>> = None;
                for shown in changes {
                    if !shown.matters() {
                        if let Some(icon) = icon.take() {
                            icon.shutdown().wait();
                        }
                    } else if let Some(icon) = &icon {
                        icon.update(|item| item.shown = shown);
                    } else {
                        // After a login, the app can be faster than the panel.
                        let item = Item { shown, wishes: wishes.clone() }.assume_sni_available(true);
                        icon = item.spawn().inspect_err(|error| log::info!("no icon in the tray: {error}")).ok();
                    }
                }
            });
            Self { told: Shown { has_window: true, ..Shown::default() }, shown }
        }

        /// Shows this from now on.
        pub fn tell(&mut self, shown: Shown) {
            if self.told != shown {
                self.told = shown.clone();
                let _ = self.shown.send(shown);
            }
        }
    }

    struct Item {
        shown: Shown,
        wishes: UnboundedSender<Wish>,
    }

    impl Item {
        fn wish(&self, wish: Wish) {
            let _ = self.wishes.unbounded_send(wish);
        }
    }

    fn entry(label: String, wish: Wish) -> MenuItem<Item> {
        // An underscore would mark a letter as a key.
        let label = label.replace('_', "__");
        StandardItem {
            label,
            activate: Box::new(move |item: &mut Item, _| item.wish(wish.clone())),
            ..Default::default()
        }
        .into()
    }

    impl ksni::Tray for Item {
        fn id(&self) -> String {
            "twitch-client".to_owned()
        }

        fn title(&self) -> String {
            "Twitch".to_owned()
        }

        fn tool_tip(&self) -> ToolTip {
            ToolTip { title: self.title(), description: self.shown.in_words(), ..ToolTip::default() }
        }

        fn icon_pixmap(&self) -> Vec<Icon> {
            vec![drawn(!self.shown.recorded.is_empty())]
        }

        fn activate(&mut self, _: i32, _: i32, _: Option<String>) {
            self.wish(Wish::Open);
        }

        fn menu(&self) -> Vec<MenuItem<Self>> {
            let stops = self.shown.recorded.iter();
            let stops = stops.map(|(login, name)| entry(format!("Stop recording {name}"), Wish::Stop(login.clone())));
            let mut menu = vec![entry("Open".to_owned(), Wish::Open), MenuItem::Separator];
            menu.extend(stops);
            menu.push(entry("Quit".to_owned(), Wish::Quit));
            menu
        }
    }

    /// A screen with a play sign, and a red dot in its corner while something is recorded.
    fn drawn(records: bool) -> Icon {
        const SAMPLES: i32 = 3;
        let mut data = Vec::with_capacity((SIZE * SIZE * 4) as usize);
        for place in 0..SIZE * SIZE {
            let (mut white, mut red) = (0, 0);
            for sample in 0..SAMPLES * SAMPLES {
                let along = |whole: i32, part: i32| whole as f32 + (part as f32 + 0.5) / SAMPLES as f32;
                let (x, y) = (along(place % SIZE, sample % SAMPLES), along(place / SIZE, sample / SAMPLES));
                let from_dot = (x - 34.0).hypot(y - 33.0);
                if records && from_dot < 8.0 {
                    red += 1;
                } else if !(records && from_dot < 11.0) && is_on_screen(x, y) {
                    white += 1;
                }
            }
            let share = |count: i32| (count * 255 / (SAMPLES * SAMPLES)) as u8;
            let color = if red > 0 { [255, 70, 70] } else { [255, 255, 255] };
            data.push(share(white + red));
            data.extend(color);
        }
        Icon { width: SIZE, height: SIZE, data }
    }

    /// Whether a point is on the frame of the screen or on its play sign.
    fn is_on_screen(x: f32, y: f32) -> bool {
        let within = |inset: f32, round: f32| {
            let (half_width, half_height) = (19.0 - inset - round, 15.0 - inset - round);
            let (over_x, over_y) = ((x - 22.0).abs() - half_width, (y - 22.0).abs() - half_height);
            over_x.max(0.0).hypot(over_y.max(0.0)) <= round
        };
        let is_on_frame = within(0.0, 6.0) && !within(3.5, 3.0);
        let is_on_sign = (17.0..=29.0).contains(&x) && (y - 22.0).abs() <= (29.0 - x) * 0.6;
        is_on_frame || is_on_sign
    }
}

#[cfg(not(target_os = "linux"))]
pub use elsewhere::Tray;

#[cfg(not(target_os = "linux"))]
mod elsewhere {
    use futures::channel::mpsc::UnboundedSender;

    use super::{Shown, Wish};

    /// Nothing, because the system itself shows which apps run.
    pub struct Tray;

    impl Tray {
        /// Needs no preparation.
        pub fn open(_: UnboundedSender<Wish>) -> Self {
            Self
        }

        /// Shows nothing.
        pub fn tell(&mut self, _: Shown) {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icon_shows_what_could_be_overlooked() {
        let recorded = vec![("nightferry".to_owned(), "NightFerry".to_owned())];
        let hidden = Shown::default();
        let open = Shown { has_window: true, ..Shown::default() };
        assert!(hidden.matters() && !open.matters());
        assert!(Shown { recorded: recorded.clone(), ..open }.matters());
        assert_eq!(hidden.in_words(), "");
        assert_eq!(Shown { waits: true, ..Shown::default() }.in_words(), "Waiting to record");
        assert_eq!(Shown { recorded, waits: true, has_window: false }.in_words(), "Recording NightFerry");
    }
}
