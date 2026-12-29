//! What a channel says about its stream.

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use gpui::SharedString;
use player::access::WEB_CLIENT_ID;
use serde_json::{Value, json};

/// What a channel says about its stream.
#[derive(Clone, Debug, Default)]
pub struct Info {
    /// The name as the channel writes it.
    pub name: SharedString,
    /// The title of the stream. It is empty while the channel is offline.
    pub title: SharedString,
    /// The game, or what else it is about.
    pub category: SharedString,
    /// Where the cover of the game comes from.
    pub cover: Option<SharedString>,
    /// The words that the channel describes its stream with.
    pub tags: Vec<SharedString>,
    /// How many people watch.
    pub viewers: u64,
    /// When the stream began.
    pub since: Option<DateTime<Utc>>,
    /// Where the picture of the channel comes from.
    pub face: Option<SharedString>,
}

impl Info {
    /// Seconds since the stream began. Nothing while the channel is offline.
    pub fn uptime(&self) -> Option<f64> {
        self.since.map(|since| (Utc::now() - since).num_seconds() as f64)
    }
}

/// Asks Twitch about these channels, signed out. Unknown channels are left out.
pub async fn about(http: &reqwest::Client, channels: &[String]) -> Result<Vec<(String, Info)>> {
    let query = "query($logins: [String!]) { users(logins: $logins) { login displayName \
                 profileImageURL(width: 70) \
                 stream { title viewersCount createdAt freeformTags { name } \
                 game { displayName boxArtURL(width: 78, height: 104) } } } }";
    let answer = ask(http, query, json!({ "logins": channels })).await?;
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
                cover: stream["game"]["boxArtURL"].as_str().map(|url| url.to_owned().into()),
                tags: stream["freeformTags"].as_array().into_iter().flatten().map(|tag| text(&tag["name"])).collect(),
                viewers: stream["viewersCount"].as_u64().unwrap_or(0),
                since: stream["createdAt"].as_str().and_then(|time| time.parse().ok()),
                face: user["profileImageURL"].as_str().map(|url| url.to_owned().into()),
            };
            Some((user["login"].as_str()?.to_owned(), info))
        })
        .collect())
}

/// Seconds that a stream of this channel usually takes. Nothing if the channel does not keep its streams.
pub async fn usual_length(http: &reqwest::Client, channel: &str) -> Result<Option<f64>> {
    let query = "query($login: String!) { user(login: $login) { \
                 videos(first: 11, type: ARCHIVE, sort: TIME) { edges { node { lengthSeconds status } } } } }";
    let answer = ask(http, query, json!({ "login": channel })).await?;
    let videos = answer["data"]["user"]["videos"]["edges"].as_array().context("Twitch says nothing about streams")?;
    let whole = videos.iter().map(|video| &video["node"]).filter(|video| video["status"] == "RECORDED");
    Ok(median(whole.filter_map(|video| video["lengthSeconds"].as_f64()).collect()))
}

fn median(mut numbers: Vec<f64>) -> Option<f64> {
    numbers.sort_by(f64::total_cmp);
    numbers.get(numbers.len() / 2).copied()
}

/// Asks Twitch what its website asks, signed out.
async fn ask(http: &reqwest::Client, query: &str, variables: Value) -> Result<Value> {
    let body = json!({ "query": query, "variables": variables });
    let answer = http.post("https://gql.twitch.tv/gql").header("Client-ID", WEB_CLIENT_ID).json(&body).send().await?;
    Ok(answer.error_for_status()?.json().await?)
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

/// Bytes in words, such as 3.2 GB.
pub fn size(bytes: u64) -> String {
    let megabytes = bytes as f64 / 1e6;
    if megabytes < 1000.0 { format!("{megabytes:.0} MB") } else { format!("{:.1} GB", megabytes / 1e3) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_times_are_short() {
        assert_eq!((median(vec![]), median(vec![5.0, 90.0, 6.0])), (None, Some(6.0)));
        assert_eq!(short(987), "987");
        assert_eq!(short(5_430), "5.4K");
        assert_eq!(short(35_987), "35K");
        assert_eq!(duration(65.0), "1:05");
        assert_eq!(duration(3_723.0), "1:02:03");
    }
}
