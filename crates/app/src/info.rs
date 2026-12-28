//! What a channel says about its stream.

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use gpui::SharedString;
use player::access::WEB_CLIENT_ID;
use serde_json::{Value, json};

/// What a channel says about its stream.
#[derive(Clone, Debug)]
pub struct Info {
    /// The name as the channel writes it.
    pub name: SharedString,
    /// The title of the stream. It is empty while the channel is offline.
    pub title: SharedString,
    /// The game, or what else it is about.
    pub category: SharedString,
    /// How many people watch.
    pub viewers: u64,
    /// When the stream began.
    pub since: Option<DateTime<Utc>>,
}

/// Asks Twitch about these channels, signed out. Unknown channels are left out.
pub async fn about(http: &reqwest::Client, channels: &[String]) -> Result<Vec<(String, Info)>> {
    let query = "query($logins: [String!]) { users(logins: $logins) { login displayName \
                 stream { title viewersCount createdAt game { displayName } } } }";
    let body = json!({ "query": query, "variables": { "logins": channels } });
    let answer = http.post("https://gql.twitch.tv/gql").header("Client-ID", WEB_CLIENT_ID).json(&body).send().await?;
    let answer: Value = answer.error_for_status()?.json().await?;
    let users = answer["data"]["users"].as_array().context("Twitch says nothing about these channels")?;
    let text = |value: &Value| SharedString::from(value.as_str().unwrap_or_default().to_owned());
    Ok(users
        .iter()
        .filter_map(|user| {
            let stream = &user["stream"];
            let info = Info {
                name: text(&user["displayName"]),
                title: text(&stream["title"]),
                category: text(&stream["game"]["displayName"]),
                viewers: stream["viewersCount"].as_u64().unwrap_or(0),
                since: stream["createdAt"].as_str().and_then(|time| time.parse().ok()),
            };
            Some((user["login"].as_str()?.to_owned(), info))
        })
        .collect())
}

/// A number in a few characters, such as 36K.
pub fn short(number: u64) -> SharedString {
    match number {
        0..1_000 => number.to_string(),
        1_000..10_000 => format!("{:.1}K", number as f64 / 1e3),
        10_000..1_000_000 => format!("{}K", number / 1_000),
        _ => format!("{:.1}M", number as f64 / 1e6),
    }
    .into()
}

/// A length of time, such as 1:02:03.
pub fn duration(seconds: f64) -> SharedString {
    let seconds = seconds.max(0.0).round() as u64;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") }.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_times_are_short() {
        assert_eq!(short(987), "987");
        assert_eq!(short(5_430), "5.4K");
        assert_eq!(short(35_987), "35K");
        assert_eq!(duration(65.0), "1:05");
        assert_eq!(duration(3_723.0), "1:02:03");
    }
}
