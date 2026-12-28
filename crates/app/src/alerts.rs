//! Notes on the desktop, and what happens when the viewer clicks on one.

use std::thread;

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use gpui::SharedString;

/// Something that the viewer wants to know.
#[derive(Clone, Debug, PartialEq)]
pub struct Alert {
    /// What happened, in a few words.
    pub title: String,
    /// The rest.
    pub text: String,
    /// The channel that it is about.
    pub channel: Option<SharedString>,
}

/// Shows notes on the desktop.
pub struct Desktop {
    clicked: UnboundedSender<Alert>,
}

impl Desktop {
    /// The desktop, and the alerts that the viewer clicks on.
    pub fn new() -> (Self, UnboundedReceiver<Alert>) {
        let (clicked, clicks) = unbounded();
        (Self { clicked }, clicks)
    }

    /// Shows an alert. A desktop without notes stays as it is.
    pub fn show(&self, alert: Alert) {
        let clicked = self.clicked.clone();
        // It waits until the note is gone.
        thread::spawn(move || {
            let mut note = notify_rust::Notification::new();
            note.appname("Twitch").summary(&alert.title).body(&alert.text);
            #[cfg(target_os = "linux")]
            note.action("default", "Open");
            match note.show() {
                #[cfg(target_os = "linux")]
                Ok(shown) => shown.wait_for_action(|action| {
                    if action == "default" {
                        let _ = clicked.unbounded_send(alert.clone());
                    }
                }),
                #[cfg(not(target_os = "linux"))]
                Ok(_) => drop(clicked),
                Err(error) => log::info!("no note on the desktop: {error}"),
            }
        });
    }
}
