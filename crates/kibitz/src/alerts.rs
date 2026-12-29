//! Notes on the desktop, and what happens when the viewer clicks on one.

use std::thread;

use futures::channel::mpsc::UnboundedSender;
use gpui::SharedString;

use crate::instance::Call;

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
    calls: UnboundedSender<Call>,
}

impl Desktop {
    /// The desktop. A click on a note calls for its channel.
    pub fn new(calls: UnboundedSender<Call>) -> Self {
        Self { calls }
    }

    /// Shows an alert. A desktop without notes stays as it is.
    pub fn show(&self, alert: Alert) {
        if cfg!(test) {
            return;
        }
        let calls = self.calls.clone();
        // It waits until the note is gone.
        thread::spawn(move || {
            let mut note = notify_rust::Notification::new();
            note.appname("Kibitz").summary(&alert.title).body(&alert.text);
            #[cfg(target_os = "linux")]
            note.action("default", "Open");
            match note.show() {
                #[cfg(target_os = "linux")]
                Ok(shown) => shown.wait_for_action(|action| {
                    if action == "default" {
                        let channel = alert.channel.iter().map(SharedString::to_string);
                        let _ = calls.unbounded_send(Call::open(channel.collect()));
                    }
                }),
                #[cfg(not(target_os = "linux"))]
                Ok(_) => drop(calls),
                Err(error) => log::info!("no note on the desktop: {error}"),
            }
        });
    }
}
