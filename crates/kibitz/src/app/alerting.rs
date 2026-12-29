//! What the viewer hears about: mentions, channels that go live or change the game, and recordings.

use std::time::Instant;

use gpui::{Context, SharedString, Window};

use super::player::CARD;
use super::{App, Page};
use crate::alerts::Alert;
use crate::chat::Line;
use crate::emoji;
use crate::info::Info;
use crate::settings::{ALERT_GAME, ALERT_LIVE, ALERT_SOUND, ALWAYS, DESKTOP, MENTION_ALERTS, NONE, ONLY_AWAY};
use crate::sound::Tone;

/// How many alerts the app remembers.
const REMEMBERED: usize = 50;

/// What became of a stream since the last look.
#[derive(Debug, PartialEq)]
enum News {
    WentLive,
    ChangedGame,
}

/// What is new about a channel. The first look at one that is live is no news.
fn news(before: Option<&Info>, now: &Info) -> Option<News> {
    let before = before?;
    match (before.since, now.since) {
        (None, Some(_)) => Some(News::WentLive),
        (Some(_), Some(_)) if before.category != now.category => Some(News::ChangedGame),
        _ => None,
    }
}

impl App {
    /// Tells the viewer something, in the app and on the desktop.
    pub(super) fn tell(&mut self, alert: Alert, cx: &mut Context<Self>) {
        self.shown_alert = Some((alert.clone(), Instant::now() + CARD));
        cx.notify();
        let settings = &self.setup.settings;
        if settings.is_on(&DESKTOP) && !(self.is_active && settings.is_on(&ONLY_AWAY)) {
            self.desktop.show(alert.clone());
        }
        let tone = match settings.text(&ALERT_SOUND).as_ref() {
            "chime" => Some(Tone::Chime),
            "knock" => Some(Tone::Knock),
            _ => None,
        };
        if let Some((sound, tone)) = self.sound.as_ref().zip(tone).filter(|_| !self.is_muted) {
            sound.ring(tone);
        }
        self.alerts.push(alert);
        if self.alerts.len() > REMEMBERED {
            self.alerts.remove(0);
        }
    }

    /// Goes to the channel of the latest alert that has one.
    pub(super) fn go_to_latest_alert(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.alerts.iter().rposition(|alert| alert.channel.is_some()) {
            Some(place) => {
                let alert = self.alerts.remove(place);
                self.shown_alert = None;
                self.go_to_alert(&alert, window, cx);
            }
            None => {
                self.shown_alert = None;
                self.refuse("No notifications", cx);
            }
        }
    }

    fn go_to_alert(&mut self, alert: &Alert, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(channel) = &alert.channel {
            self.close_page(cx);
            self.go_to(channel, window, cx);
        }
    }

    /// Looks at the channels from now on that the viewer wants to hear about, to record or has recordings of.
    pub(super) fn look_at_channels(&self) {
        let settings = &self.setup.settings;
        let wanted = [&ALWAYS, &ALERT_LIVE, &ALERT_GAME].into_iter().flat_map(|setting| settings.words(setting));
        let mut channels: Vec<String> = wanted.map(|name| name.to_string()).collect();
        channels.extend(self.desk.running().map(|(name, _)| name.to_owned()));
        if let Some(Page::Recordings(page)) = &self.page {
            channels.extend(page.channels());
        }
        channels.sort();
        channels.dedup();
        self.chat.look_at(channels);
    }

    /// Fetches the images of the emoji in a title.
    pub(super) fn fetch_emoji_in(&self, title: &str) {
        if emoji::is_in(title) {
            self.chat.fetch_images_of(&[Line { pieces: emoji::apart(title), ..Line::default() }]);
        }
    }

    /// Notes what a channel says about its stream.
    pub(super) fn hear_info(&mut self, name: &str, info: Info, cx: &mut Context<Self>) {
        let settings = &self.setup.settings;
        let is_wanted = |setting| settings.words(setting).iter().any(|wanted| wanted == name);
        let news = news(self.known.get(name), &info);
        let title = match news {
            Some(News::WentLive) if is_wanted(&ALERT_LIVE) => Some(format!("{} is live", info.name)),
            Some(News::ChangedGame) if is_wanted(&ALERT_GAME) => {
                Some(format!("{} changed to {}", info.name, info.category))
            }
            _ => None,
        };
        if let Some(title) = title {
            let text = match news {
                Some(News::WentLive) => format!("{}, {}", info.category, info.title),
                _ => info.title.to_string(),
            };
            self.tell(Alert { title, text, channel: Some(name.to_owned().into()) }, cx);
        }
        self.fetch_emoji_in(&info.title);
        info.face.iter().chain(&info.cover).for_each(|image| self.chat.fetch(image));
        self.record_if_wanted(name, &info, cx);
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.name == name) {
            tab.info = Some(info.clone());
            cx.notify();
        }
        self.known.insert(name.to_owned(), info);
    }

    /// Tells the viewer that somebody mentioned them, if they want that and do not see it anyway.
    pub(super) fn tell_about_mention(&mut self, channel: &str, line: &Line, cx: &mut Context<Self>) {
        let is_current = self.tabs.get(self.current).is_some_and(|tab| tab.name == channel);
        let is_wanted = match self.setup.settings.text(&MENTION_ALERTS).as_ref() {
            NONE => false,
            "current channel" => is_current,
            _ => true,
        };
        if is_wanted && !(is_current && self.is_active) {
            let title = format!("{} in {channel}", line.name);
            let channel = Some(SharedString::from(channel.to_owned()));
            self.tell(Alert { title, text: line.text.clone(), channel }, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_change_is_news() {
        let info = |is_live: bool, category: &str| Info {
            name: "NightFerry".into(),
            title: "Maps".into(),
            category: category.to_owned().into(),
            cover: None,
            tags: Vec::new(),
            viewers: 1,
            since: is_live.then(chrono::Utc::now),
            face: None,
        };
        let (offline, chess, maps) = (info(false, ""), info(true, "Chess"), info(true, "Maps"));
        assert_eq!(news(None, &chess), None);
        assert_eq!(news(Some(&offline), &chess), Some(News::WentLive));
        assert_eq!(news(Some(&chess), &maps), Some(News::ChangedGame));
        assert_eq!(news(Some(&chess), &offline), None);
        assert_eq!(news(Some(&chess), &chess), None);
    }
}
