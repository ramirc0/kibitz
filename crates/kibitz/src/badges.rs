//! Badges: which ones a chatter has, and which kinds the viewer wants to see.

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Context, Result};
use player::access::WEB_CLIENT_ID;
use serde_json::{Value, json};
use twitch::badges::{self, Badge, BadgeProvider, SevenTvEvent, TwitchBadgeMap, UserBadgeMap};
use twitch::irc::BadgeRef;

use crate::settings::{
    BADGE_7TV, BADGE_BITS, BADGE_BROADCASTER, BADGE_BTTV, BADGE_CHATTERINO, BADGE_EVENTS, BADGE_FFZ, BADGE_GIFTS,
    BADGE_MODERATOR, BADGE_PARTNER, BADGE_PREDICTIONS, BADGE_PRIME, BADGE_QUIET, BADGE_STAFF, BADGE_SUBSCRIBER,
    BADGE_VIP, BADGES, Setting, Settings,
};

/// The badges that chatters can have.
#[derive(Default)]
pub struct Badges {
    /// Badges of Twitch that work in every channel.
    everywhere: TwitchBadgeMap,
    /// Badges of other services by the account that has them.
    owned: Vec<UserBadgeMap>,
    /// Badges of 7TV, which tells them while somebody chats.
    seventv: HashMap<String, Arc<Badge>>,
}

impl Badges {
    /// Asks all services. One that is down is left out.
    pub async fn load(http: &reqwest::Client) -> Self {
        let (own, ffz, bttv, chatterino) = futures::join!(
            of_twitch(http, None),
            badges::ffz_badges(http),
            badges::bttv_badges(http),
            badges::chatterino_badges(http)
        );
        let everywhere = own.inspect_err(|error| log::warn!("badges are missing: {error:#}")).unwrap_or_default();
        let owned = [ffz, bttv, chatterino]
            .into_iter()
            .filter_map(|service| service.inspect_err(|error| log::warn!("badges are missing: {error:#}")).ok());
        Self { everywhere, owned: owned.collect(), seventv: HashMap::new() }
    }

    /// Whether Twitch has not said yet which badges there are.
    pub fn is_empty(&self) -> bool {
        self.everywhere.is_empty()
    }

    /// The badges that a chatter shows in a channel, whose own ones are `here`.
    pub fn of(&self, chatter: &str, shown: &[BadgeRef], here: Option<&TwitchBadgeMap>) -> Vec<Arc<Badge>> {
        let own = shown.iter().filter_map(|badge| {
            let key = (badge.set.clone(), badge.version.clone());
            here.and_then(|here| here.get(&key)).or_else(|| self.everywhere.get(&key))
        });
        let others = self.owned.iter().flat_map(|owned| owned.get(chatter));
        own.chain(others).chain(self.seventv.get(chatter)).cloned().collect()
    }

    /// Notes what 7TV says about somebody.
    pub fn hear(&mut self, event: SevenTvEvent) {
        match event {
            SevenTvEvent::UserBadge { twitch_user_id, badge } => drop(self.seventv.insert(twitch_user_id, badge)),
            SevenTvEvent::RemoveUserBadge { twitch_user_id } => drop(self.seventv.remove(&twitch_user_id)),
        }
    }
}

/// Asks Twitch, signed out, for the badges of a channel or for those that work everywhere.
pub async fn of_twitch(http: &reqwest::Client, channel: Option<&str>) -> Result<TwitchBadgeMap> {
    const FIELDS: &str = "{ setID version title imageURL(size: QUADRUPLE) }";
    let (query, place) = match channel {
        Some(_) => (
            format!("query($login: String) {{ user(login: $login) {{ broadcastBadges {FIELDS} }} }}"),
            "/data/user/broadcastBadges",
        ),
        None => (format!("{{ badges {FIELDS} }}"), "/data/badges"),
    };
    let body = json!({ "query": query, "variables": { "login": channel } });
    let answer = http.post("https://gql.twitch.tv/gql").header("Client-ID", WEB_CLIENT_ID).json(&body).send().await?;
    let answer: Value = answer.error_for_status()?.json().await?;
    let found = answer.pointer(place).and_then(Value::as_array).context("Twitch says nothing about badges")?;
    let text = |value: &Value| value.as_str().map(str::to_owned);
    let badges = found.iter().filter_map(|badge| {
        let key = text(&badge["setID"])?;
        let found = Badge {
            provider: BadgeProvider::Twitch,
            key: key.clone(),
            title: text(&badge["title"])?,
            url: text(&badge["imageURL"])?,
            background: None,
        };
        Some(((key, text(&badge["version"])?), Arc::new(found)))
    });
    Ok(badges.collect())
}

/// Whether the viewer wants to see this badge.
pub fn is_shown(badge: &Badge, settings: &Settings) -> bool {
    settings.is_on(&BADGES) && settings.is_on(switch_for(badge))
}

fn switch_for(badge: &Badge) -> &'static Setting {
    match badge.provider {
        BadgeProvider::SevenTv => &BADGE_7TV,
        BadgeProvider::Ffz => &BADGE_FFZ,
        BadgeProvider::Bttv => &BADGE_BTTV,
        BadgeProvider::Chatterino => &BADGE_CHATTERINO,
        BadgeProvider::Twitch | BadgeProvider::Channel => match badge.key.as_str() {
            "broadcaster" => &BADGE_BROADCASTER,
            "moderator" | "lead_moderator" => &BADGE_MODERATOR,
            "vip" => &BADGE_VIP,
            "subscriber" | "founder" => &BADGE_SUBSCRIBER,
            "bits" | "bits-leader" => &BADGE_BITS,
            "sub-gifter" | "sub-gift-leader" => &BADGE_GIFTS,
            "predictions" => &BADGE_PREDICTIONS,
            "partner" | "ambassador" => &BADGE_PARTNER,
            "premium" | "turbo" => &BADGE_PRIME,
            "no_audio" | "no_video" => &BADGE_QUIET,
            "staff" | "admin" | "global_mod" => &BADGE_STAFF,
            _ => &BADGE_EVENTS,
        },
    }
}

/// Writes badges into a recording, and reads them again.
pub mod as_text {
    use std::sync::Arc;

    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use twitch::badges::{Badge, BadgeProvider};

    #[derive(Serialize, Deserialize)]
    struct Written {
        from: BadgeProvider,
        key: String,
        title: String,
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        background: Option<String>,
    }

    /// Writes badges.
    pub fn serialize<S: Serializer>(badges: &[Arc<Badge>], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(badges.iter().map(|badge| Written {
            from: badge.provider,
            key: badge.key.clone(),
            title: badge.title.clone(),
            url: badge.url.clone(),
            background: badge.background.clone(),
        }))
    }

    /// Reads badges.
    pub fn deserialize<'a, D: Deserializer<'a>>(deserializer: D) -> Result<Vec<Arc<Badge>>, D::Error> {
        let written = Vec::<Written>::deserialize(deserializer)?.into_iter();
        let badge = |Written { from: provider, key, title, url, background }| {
            Arc::new(Badge { provider, key, title, url, background })
        };
        Ok(written.map(badge).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Value as Choice;

    #[test]
    fn a_kind_of_badge_can_be_hidden() {
        let badge = |key: &str| Badge {
            provider: BadgeProvider::Twitch,
            key: key.to_owned(),
            title: String::new(),
            url: String::new(),
            background: None,
        };
        let mut settings = Settings::default();
        assert!(is_shown(&badge("founder"), &settings));
        settings.choose(&BADGE_SUBSCRIBER, Some(Choice::Switch(false)));
        assert!(!is_shown(&badge("founder"), &settings));
        assert!(is_shown(&badge("bits"), &settings));
        settings.choose(&BADGES, Some(Choice::Switch(false)));
        assert!(!is_shown(&badge("bits"), &settings));
    }
}
