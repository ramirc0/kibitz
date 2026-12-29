//! Notes on the desktop, and what happens when the viewer clicks on one.

use std::thread;

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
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
pub struct Desktop(UnboundedSender<Alert>);

impl Desktop {
    /// The desktop. A click on a note calls for its channel.
    pub fn new(calls: UnboundedSender<Call>) -> Self {
        let (alerts, arriving) = unbounded();
        if !cfg!(test) {
            // The desktop may take a while to answer.
            thread::spawn(move || show_all(arriving, &calls));
        }
        Self(alerts)
    }

    /// Shows an alert. A desktop without notes stays as it is.
    pub fn show(&self, alert: Alert) {
        let _ = self.0.unbounded_send(alert);
    }
}

#[cfg(target_os = "linux")]
fn show_all(alerts: UnboundedReceiver<Alert>, calls: &UnboundedSender<Call>) {
    if let Err(error) = zbus::block_on(linux::show_all(alerts, calls)) {
        log::info!("no notes on the desktop: {error}");
    }
}

#[cfg(not(target_os = "linux"))]
fn show_all(alerts: UnboundedReceiver<Alert>, _: &UnboundedSender<Call>) {
    for alert in futures::executor::block_on_stream(alerts) {
        let mut note = notify_rust::Notification::new();
        if let Err(error) = note.appname("Kibitz").summary(&alert.title).body(&alert.text).show() {
            log::info!("no note on the desktop: {error}");
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::pin::pin;

    use futures::StreamExt;
    use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender};
    use futures::future::select;
    use zbus::{Connection, Proxy, Variant};

    use super::Alert;
    use crate::instance::Call;
    use crate::log_file::Problem;

    /// The name and the interface of whatever shows notes.
    const SERVER: &str = "org.freedesktop.Notifications";

    /// Shows alerts until no more can come.
    ///
    /// They share one connection. A note can stay for days, and a desktop allows only so many connections.
    pub async fn show_all(mut alerts: UnboundedReceiver<Alert>, calls: &UnboundedSender<Call>) -> zbus::Result<()> {
        let desktop = Connection::session().await?;
        let server = Proxy::new(&desktop, SERVER, "/org/freedesktop/Notifications", SERVER).await?;
        let mut signals = server.receive_all_signals().await?;
        // By the number of the note.
        let channels = RefCell::new(HashMap::new());
        let show = async {
            let mut problem = Problem::default();
            while let Some(alert) = alerts.next().await {
                let shown = show(&server, &alert).await.map_err(Into::into);
                if let Some(problem) = problem.if_new(&shown) {
                    log::info!("no note on the desktop: {problem}");
                }
                channels.borrow_mut().extend(shown.ok().map(|note| (note, alert.channel)));
            }
        };
        let hear = async {
            while let Some(signal) = signals.next().await {
                let (header, body) = (signal.header(), signal.body());
                match header.member().map(|name| name.as_str()) {
                    Some("ActionInvoked") => {
                        let Ok((note, _)) = body.deserialize::<(u32, String)>() else { continue };
                        // Other programs have notes too.
                        let Some(channel) = channels.borrow_mut().remove(&note) else { continue };
                        let _ = calls.unbounded_send(Call::open(channel.iter().map(ToString::to_string).collect()));
                    }
                    Some("NotificationClosed") => {
                        let closed = body.deserialize::<(u32, u32)>().ok();
                        closed.map(|(note, _)| channels.borrow_mut().remove(&note));
                    }
                    _ => {}
                }
            }
        };
        // The signals have to be read at any time. Too many of them would hold up the answers.
        select(pin!(show), pin!(hear)).await;
        Ok(())
    }

    /// Returns the number of the note.
    async fn show(server: &Proxy<'_>, alert: &Alert) -> zbus::Result<u32> {
        let abilities: Vec<String> = server.call("GetCapabilities", &()).await?;
        let takes_markup = abilities.iter().any(|ability| ability == "body-markup");
        let text = if takes_markup { escaped(&alert.text) } else { alert.text.clone() };
        let (hints, usual_time) = (HashMap::<&str, Variant>::new(), -1);
        let actions = ["default", "Open"];
        server.call("Notify", &("Kibitz", 0_u32, "", &alert.title, text, &actions[..], hints, usual_time)).await
    }

    /// A text that shows as it is although the desktop reads notes as markup. It can come from anybody in a chat.
    fn escaped(text: &str) -> String {
        text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn nobody_in_a_chat_can_shape_a_note() {
            assert_eq!(escaped("<b>hi</b> &lt; <3"), "&lt;b&gt;hi&lt;/b&gt; &amp;lt; &lt;3");
        }
    }
}
