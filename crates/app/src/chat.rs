//! The chat of all open channels, read without an account.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context, Result};
use futures::StreamExt;
use futures::channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use gpui::{Hsla, Image, ImageFormat, Rgba, SharedString};
use tokio::runtime::Runtime;
use twitch::chat::{ChatClient, ChatEvent};
use twitch::emotes::{self, Emote};
use twitch::irc::{ChatMessage, MessageKind, TwitchEmoteRange};

use crate::info::{Info, about};

/// Time between two questions about what is on.
const INFO_INTERVAL: Duration = Duration::from_secs(60);

/// Part of a message.
#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    /// Text without spaces.
    Word(SharedString),
    /// An image that stands for a word.
    Emote {
        /// The word.
        name: SharedString,
        /// Where the image comes from.
        url: SharedString,
        /// Whether it belongs on top of the emote before it.
        is_stacked: bool,
    },
}

/// A message as chat shows it.
#[derive(Clone)]
pub struct Line {
    /// The channel, where messages of several channels show together.
    pub origin: Option<SharedString>,
    /// What Twitch calls this message.
    pub id: String,
    /// The number of the account that wrote it.
    pub chatter: String,
    /// The name as the chatter writes it.
    pub name: SharedString,
    /// The color that the chatter chose.
    pub color: Option<Hsla>,
    /// What Twitch says about it, for example that somebody subscribed.
    pub notice: Option<SharedString>,
    /// The words and emotes.
    pub pieces: Vec<Piece>,
    /// The words alone, for searching and copying.
    pub text: String,
    /// When Twitch got it, in milliseconds since 1970.
    pub sent: i64,
    /// Whether a moderator removed it.
    pub is_deleted: bool,
}

impl Line {
    /// A message that nobody wrote. Each number gives another one, of up to twenty words.
    pub fn made_up(number: u32) -> Self {
        const WORDS: [&str; 8] = ["what", "a", "run", "そんなの", "無理", "LETSGO", "ahahaha", "проверка"];
        let words = (0..1 + number * 7 % 20).map(|place| WORDS[((number + place * 3) % 8) as usize]);
        let text = words.collect::<Vec<_>>().join(" ");
        Self {
            origin: None,
            id: format!("made-up-{number}"),
            chatter: (number % 500).to_string(),
            name: format!("chatter{}", number % 500).into(),
            color: Some(gpui::hsla((number % 36) as f32 / 36.0, 0.8, 0.5, 1.0)),
            notice: None,
            pieces: text.split(' ').map(|word| Piece::Word(word.to_owned().into())).collect(),
            text,
            sent: chrono::Utc::now().timestamp_millis(),
            is_deleted: false,
        }
    }
}

/// What happens in chat.
pub enum Event {
    /// Somebody wrote in a channel.
    Message(String, Line),
    /// A moderator removed one message of a channel.
    Removed(String, String),
    /// A moderator removed everything that the account with this number wrote in a channel, or all messages.
    Cleared(String, Option<String>),
    /// What a channel says about its stream.
    Info(String, Info),
    /// An emote has arrived.
    Emote(SharedString, Arc<Image>),
}

/// Emotes by the word that stands for them.
type Emotes = HashMap<String, Emote>;

/// The addresses of images that were asked for and are still on hand.
type Asked = Arc<Mutex<HashSet<SharedString>>>;

/// The connection to Twitch's chat, and to what Twitch says about channels.
pub struct Chat {
    client: ChatClient,
    channels: Arc<Mutex<Vec<String>>>,
    http: reqwest::Client,
    sender: UnboundedSender<Event>,
    asked: Asked,
    /// Runs the connection. It ends with this struct.
    runtime: Runtime,
}

impl Chat {
    /// Connects without an account.
    pub fn open() -> Result<(Self, UnboundedReceiver<Event>)> {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
        let (client, arriving) = ChatClient::start(runtime.handle(), None);
        let (sender, receiver) = mpsc::unbounded();
        let http = reqwest::Client::builder().timeout(Duration::from_secs(20)).build()?;
        let asked = Asked::default();
        runtime.spawn(
            Reader {
                http: http.clone(),
                sender: sender.clone(),
                everywhere: Emotes::new(),
                here: HashMap::new(),
                asked: asked.clone(),
            }
            .run(arriving),
        );
        let channels = Arc::new(Mutex::new(Vec::new()));
        runtime.spawn(ask_again(http.clone(), channels.clone(), sender.clone()));
        Ok((Self { client, channels, http, sender, asked, runtime }, receiver))
    }

    /// Joins one more channel.
    pub fn join(&self, channel: &str) {
        self.client.join(channel);
        self.channels.lock().unwrap_or_else(PoisonError::into_inner).push(channel.to_owned());
        let (http, channel, sender) = (self.http.clone(), channel.to_owned(), self.sender.clone());
        self.runtime.spawn(async move { ask(&http, &[channel], &sender).await });
    }

    /// Leaves a channel.
    pub fn leave(&self, channel: &str) {
        self.client.part(channel);
        self.channels.lock().unwrap_or_else(PoisonError::into_inner).retain(|joined| joined != channel);
    }

    /// Forgets that the image at `url` was here, so the next message with it fetches it again.
    pub fn forget(&self, url: &SharedString) {
        self.asked.lock().unwrap_or_else(PoisonError::into_inner).remove(url);
    }
}

/// Asks again and again what is on.
async fn ask_again(http: reqwest::Client, channels: Arc<Mutex<Vec<String>>>, sender: UnboundedSender<Event>) {
    while !sender.is_closed() {
        tokio::time::sleep(INFO_INTERVAL).await;
        let channels = channels.lock().unwrap_or_else(PoisonError::into_inner).clone();
        ask(&http, &channels, &sender).await;
    }
}

async fn ask(http: &reqwest::Client, channels: &[String], sender: &UnboundedSender<Event>) {
    match about(http, channels).await {
        Ok(found) => {
            for (channel, info) in found {
                let _ = sender.unbounded_send(Event::Info(channel, info));
            }
        }
        Err(error) => log::info!("what is on: {error:#}"),
    }
}

/// Turns what Twitch sends into events, and fetches the emotes in it.
struct Reader {
    http: reqwest::Client,
    sender: UnboundedSender<Event>,
    /// Emotes that work in every channel.
    everywhere: Emotes,
    /// Emotes of single channels.
    here: HashMap<String, Emotes>,
    asked: Asked,
}

impl Reader {
    async fn run(mut self, mut arriving: UnboundedReceiver<ChatEvent>) {
        self.everywhere = emotes_everywhere(&self.http).await;
        while let Some(event) = arriving.next().await {
            let event = match event {
                ChatEvent::Message(message) => {
                    if let Some(room) = &message.room_id
                        && !self.here.contains_key(&message.channel)
                    {
                        let found = emotes_of_channel(&self.http, room).await;
                        self.here.insert(message.channel.clone(), found);
                    }
                    let line = self.line(&message);
                    self.fetch_images(&line.pieces);
                    Event::Message(message.channel, line)
                }
                ChatEvent::ClearMessage { channel, message_id } => Event::Removed(channel, message_id),
                ChatEvent::ClearChat { channel, user_id, .. } => Event::Cleared(channel, user_id),
                ChatEvent::Disconnected(reason) => {
                    log::info!("chat is disconnected: {reason}");
                    continue;
                }
                _ => continue,
            };
            if self.sender.unbounded_send(event).is_err() {
                return;
            }
        }
    }

    fn line(&self, message: &ChatMessage) -> Line {
        let here = self.here.get(&message.channel);
        let known = |word: &str| here.and_then(|here| here.get(word)).or_else(|| self.everywhere.get(word));
        Line {
            origin: None,
            id: message.id.clone(),
            chatter: message.user_id.clone(),
            name: message.display_name.clone().into(),
            color: message.color.as_deref().and_then(|color| Rgba::try_from(color).ok()).map(Hsla::from),
            notice: message.system_text.clone().filter(|_| message.kind == MessageKind::UserNotice).map(Into::into),
            pieces: pieces(&message.text, &message.emotes, known),
            text: message.text.clone(),
            sent: message.timestamp_ms,
            is_deleted: false,
        }
    }

    /// Fetches the images that nobody has asked for yet.
    fn fetch_images(&mut self, pieces: &[Piece]) {
        for piece in pieces {
            let Piece::Emote { url, .. } = piece else { continue };
            if !self.asked.lock().unwrap_or_else(PoisonError::into_inner).insert(url.clone()) {
                continue;
            }
            let (http, url, sender) = (self.http.clone(), url.clone(), self.sender.clone());
            tokio::spawn(async move {
                match image(&http, &url).await {
                    Ok(image) => drop(sender.unbounded_send(Event::Emote(url, Arc::new(image)))),
                    Err(error) => log::info!("{url}: {error:#}"),
                }
            });
        }
    }
}

async fn image(http: &reqwest::Client, url: &str) -> Result<Image> {
    let bytes = http.get(url).send().await?.error_for_status()?.bytes().await?;
    let format = match &bytes[..bytes.len().min(12)] {
        [b'G', b'I', b'F', ..] => ImageFormat::Gif,
        [0x89, b'P', b'N', b'G', ..] => ImageFormat::Png,
        [b'R', b'I', b'F', b'F', ..] => ImageFormat::Webp,
        _ => return Err(anyhow::anyhow!("unknown image format")).context(url.to_owned()),
    };
    Ok(Image::from_bytes(format, bytes.to_vec()))
}

/// The emotes of 7TV, BTTV and FFZ that work in every channel. A service that is down is left out.
async fn emotes_everywhere(http: &reqwest::Client) -> Emotes {
    let (seventv, bttv, ffz) =
        futures::join!(emotes::seventv_global(http), emotes::bttv_global(http), emotes::ffz_global(http));
    by_name([ffz, bttv, seventv])
}

/// The emotes that a channel added at 7TV, BTTV and FFZ.
async fn emotes_of_channel(http: &reqwest::Client, room: &str) -> Emotes {
    let (seventv, bttv, ffz) = futures::join!(
        emotes::seventv_channel(http, room),
        emotes::bttv_channel(http, room),
        emotes::ffz_channel(http, room)
    );
    by_name([ffz.map(|room| room.emotes), bttv, seventv])
}

/// Later services win where two of them use the same word.
fn by_name(services: [Result<Vec<Emote>>; 3]) -> Emotes {
    let mut emotes = Emotes::new();
    for service in services {
        match service {
            Ok(found) => emotes.extend(found.into_iter().map(|emote| (emote.name.clone(), emote))),
            Err(error) => log::warn!("emotes are missing: {error:#}"),
        }
    }
    emotes
}

/// Splits a message into words and emotes. `twitch` holds the places of Twitch's own emotes, counted in characters.
fn pieces<'a>(text: &str, twitch: &[TwitchEmoteRange], known: impl Fn(&str) -> Option<&'a Emote>) -> Vec<Piece> {
    let mut place = 0;
    let mut pieces = Vec::new();
    for word in text.split(' ') {
        let start = place;
        place += word.chars().count() + 1;
        if word.is_empty() {
            continue;
        }
        let own = twitch.iter().find(|emote| emote.start == start);
        pieces.push(if let Some(emote) = own {
            let url = emotes::twitch_emote_url(&emote.id, "2.0").into();
            Piece::Emote { name: word.to_owned().into(), url, is_stacked: false }
        } else if let Some(emote) = known(word) {
            let is_stacked = emote.zero_width && matches!(pieces.last(), Some(Piece::Emote { .. }));
            Piece::Emote { name: word.to_owned().into(), url: emote.url.clone().into(), is_stacked }
        } else {
            Piece::Word(word.to_owned().into())
        });
    }
    pieces
}

#[cfg(test)]
mod tests {
    use twitch::emotes::EmoteScope;

    use super::*;

    fn word(text: &str) -> Piece {
        Piece::Word(text.to_owned().into())
    }

    #[test]
    fn twitch_counts_characters_and_not_bytes() {
        let twitch = [TwitchEmoteRange { id: "25".to_owned(), start: 4, end: 8 }];
        let pieces = pieces("日本🎉 Kappa ok", &twitch, |_| None);
        assert_eq!(pieces.len(), 3);
        assert_eq!(pieces[0], word("日本🎉"));
        assert!(matches!(&pieces[1], Piece::Emote { name, .. } if name == "Kappa"));
        assert_eq!(pieces[2], word("ok"));
    }

    #[test]
    fn an_emote_without_width_goes_on_top_of_another_one_only() {
        let mut hat = emotes::twitch_emote("1", "Hat", EmoteScope::Channel, None);
        hat.zero_width = true;
        let cat = emotes::twitch_emote("2", "Cat", EmoteScope::Channel, None);
        let known = |word: &str| [&hat, &cat].into_iter().find(|emote| emote.name == word);
        let stacked = |text: &str| -> Vec<bool> {
            pieces(text, &[], known)
                .iter()
                .map(|piece| matches!(piece, Piece::Emote { is_stacked: true, .. }))
                .collect()
        };
        assert_eq!(stacked("Cat Hat"), [false, true]);
        assert_eq!(stacked("a Hat"), [false, false]);
    }
}
