//! The chat of all open channels: reading it, writing in it, and what belongs to its messages.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use futures::StreamExt;
use futures::channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use gpui::{Hsla, Image, ImageFormat, Rgba, SharedString};
use player::access::WEB_CLIENT_ID;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::runtime::{Builder, Runtime};
use tokio::sync::Notify;
use twitch::badges::{Badge, SevenTvEvents, TwitchBadgeMap};
use twitch::chat::{ChatAuth, ChatClient, ChatEvent, ReplyTarget, RoomState};
use twitch::emotes::{self, Emote, Provider};
use twitch::helix::Token;
use twitch::irc::{ChatMessage, IrcMessage, MessageKind, TwitchEmoteRange};

use crate::account::{self, Code};
use crate::badges::{self, Badges};
use crate::emoji;
use crate::filter::Verdict;
use crate::info::{Info, about, usual_length};
use crate::live::{self, is_unreachable};

/// Time between two questions about what is on.
const INFO_INTERVAL: Duration = Duration::from_secs(15);

/// Twitch answers about this many channels at once.
const MOST_AT_ONCE: usize = 100;

/// Twitch ignores an account for an hour that writes more messages than this in half a minute.
const MOST_MESSAGES: usize = 19;

/// The time in which that many messages are allowed, with a second to spare.
const MESSAGE_WINDOW: Duration = Duration::from_secs(31);

/// How long the messages of a channel wait for its emotes and badges.
const PATIENCE: Duration = Duration::from_secs(5);

/// Time until a service is asked again that did not answer. It doubles each time, up to an hour.
const FIRST_PAUSE: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 30 });

/// Messages from before the viewer came that a channel shows.
const PAST_MESSAGES: u32 = 200;

/// Part of a message.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Piece {
    /// Text without spaces.
    Word(SharedString),
    /// A word that names somebody.
    Name(SharedString),
    /// An address, as it was written.
    Link(SharedString),
    /// An image that stands for a word.
    Emote {
        /// The word.
        name: SharedString,
        /// Where the image comes from.
        url: SharedString,
        /// The service that has it.
        from: Provider,
        /// Whether it belongs on top of the emote before it.
        is_stacked: bool,
    },
    /// An emoji. The fonts of many systems have none that can be drawn, so it is an image too.
    Emoji {
        /// The emoji itself.
        text: SharedString,
        /// Where the image comes from.
        url: SharedString,
    },
}

/// A message as chat shows it.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Line {
    /// The channel, where messages of several channels show together.
    #[serde(skip)]
    pub origin: Option<SharedString>,
    /// What Twitch calls this message.
    pub id: String,
    /// The number of the account that wrote it.
    pub chatter: String,
    /// The name of that account in its address.
    pub login: String,
    /// The name as the chatter writes it.
    pub name: SharedString,
    /// The color that the chatter chose.
    pub color: Option<Hsla>,
    /// The badges of the chatter.
    #[serde(with = "badges::as_text")]
    pub badges: Vec<Arc<Badge>>,
    /// What Twitch says about it, for example that somebody subscribed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notice: Option<SharedString>,
    /// Who wrote the message that this one answers, and what it says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answers: Option<(SharedString, SharedString)>,
    /// The first message of that conversation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    /// The words and emotes.
    pub pieces: Vec<Piece>,
    /// The words alone, for searching and copying.
    pub text: String,
    /// When Twitch got it, in milliseconds since 1970.
    pub sent: i64,
    /// Whether it says what its author does, as after `/me`.
    pub is_action: bool,
    /// Whether it is the first message of its author in this channel.
    pub is_first: bool,
    /// Whether a moderator removed it.
    pub is_deleted: bool,
    /// What the rules of the viewer say about it.
    #[serde(skip)]
    pub verdict: Verdict,
}

impl Default for Line {
    fn default() -> Self {
        Self {
            origin: None,
            id: String::new(),
            chatter: String::new(),
            login: String::new(),
            name: SharedString::default(),
            color: None,
            badges: Vec::new(),
            notice: None,
            answers: None,
            thread: None,
            pieces: Vec::new(),
            text: String::new(),
            sent: 0,
            is_action: false,
            is_first: false,
            is_deleted: false,
            verdict: Verdict::Plain,
        }
    }
}

impl Line {
    /// A message that nobody wrote. Each number gives another one, of up to twenty words.
    pub fn made_up(number: u32) -> Self {
        const WORDS: [&str; 8] = ["what", "a", "run", "そんなの", "無理", "LETSGO", "ahahaha", "проверка"];
        let words = (0..1 + number * 7 % 20).map(|place| WORDS[((number + place * 3) % 8) as usize]);
        let text = words.collect::<Vec<_>>().join(" ");
        Self {
            id: format!("made-up-{number}"),
            chatter: (number % 500).to_string(),
            name: format!("chatter{}", number % 500).into(),
            color: Some(gpui::hsla((number % 36) as f32 / 36.0, 0.8, 0.5, 1.0)),
            pieces: text.split(' ').map(|word| Piece::Word(word.to_owned().into())).collect(),
            text,
            sent: Utc::now().timestamp_millis(),
            ..Self::default()
        }
    }

    /// Something that Twitch or the app says in a chat.
    fn note(text: String) -> Self {
        Self { notice: Some(text.into()), sent: Utc::now().timestamp_millis(), ..Self::default() }
    }

    /// Whether the viewer wrote it here, or Twitch or the app says it to the viewer alone.
    pub fn concerns_the_viewer(&self) -> bool {
        self.id.starts_with("local-") || (self.id.is_empty() && self.notice.is_some())
    }

    /// What was written, or what Twitch says where nobody wrote anything.
    pub fn content(&self) -> &str {
        match &self.notice {
            Some(notice) if self.text.is_empty() => notice,
            _ => &self.text,
        }
    }

    /// The message to answer when somebody replies to this one.
    pub fn as_target(&self) -> ReplyTarget {
        ReplyTarget {
            id: self.id.clone(),
            thread_id: self.thread.clone(),
            name: self.name.to_string(),
            body: self.text.clone(),
        }
    }
}

/// What Twitch says about somebody.
#[derive(Clone, Debug)]
pub struct Person {
    /// When the account was made.
    pub since: Option<DateTime<Utc>>,
    /// Where the picture of the account is.
    pub face: Option<SharedString>,
}

/// What happens in chat.
pub enum Event {
    /// Somebody wrote in a channel.
    Message(String, Line),
    /// How many seconds a stream of a channel usually takes.
    UsualLength(String, f64),
    /// What was written in a channel before the viewer came.
    Past(String, Vec<Line>),
    /// A moderator removed one message of a channel.
    Removed(String, String),
    /// A moderator removed everything that the account with this number wrote in a channel, or all messages.
    Cleared(String, Option<String>),
    /// Who may write in a channel, in words. Nothing if everybody may.
    Limits(String, Option<SharedString>),
    /// What a channel says about its stream.
    Info(String, Info),
    /// An image has arrived.
    Image(SharedString, Arc<Image>),
    /// The emotes of a channel, or those that work everywhere.
    Emotes(Option<String>, Vec<Emote>),
    /// What Twitch says about the account with this name.
    Person(String, Person),
    /// The code that the viewer has to confirm on Twitch.
    Code(Code),
    /// The viewer is signed in, or has a new token.
    SignedIn(Token),
    /// The viewer is signed out, and why.
    NotSignedIn(String),
    /// The emotes of Twitch that the viewer owns.
    OwnEmotes(Vec<Emote>),
    /// The channels that the viewer follows and that are live.
    Followed(Vec<(String, Info)>),
    /// Something to say to the viewer.
    Note(String),
}

/// Emotes by the word that stands for them.
type Emotes = HashMap<String, Emote>;

/// The addresses of images that were asked for and are still on hand.
type Asked = Arc<Mutex<HashSet<SharedString>>>;

/// The connection to Twitch's chat, and to what Twitch says about channels.
pub struct Chat {
    client: ChatClient,
    /// Speaks to the reader.
    words: UnboundedSender<Word>,
    /// Channels that are joined.
    channels: Arc<Mutex<Vec<String>>>,
    /// Channels to look at that may not be joined.
    looked_at: Arc<Mutex<Vec<String>>>,
    http: reqwest::Client,
    sender: UnboundedSender<Event>,
    asked: Asked,
    /// The service that tells new channels what was written before, if the viewer wants that.
    past_from: Arc<Mutex<Option<SharedString>>>,
    /// When the last messages were sent.
    sent: VecDeque<Instant>,
    /// Follows the account of the viewer.
    login: Option<AbortOnDrop>,
    /// Hears when chat does not take the token of that account.
    refused: Arc<Notify>,
    /// Runs the connection. It ends with this struct.
    runtime: Runtime,
}

impl Chat {
    /// Connects without an account. Channels show what was written before if there is an address for that.
    pub fn open(past_from: Option<SharedString>) -> Result<(Self, UnboundedReceiver<Event>)> {
        // In a test, nothing runs on it, so that nobody asks Twitch.
        let mut runtime = if cfg!(test) { Builder::new_current_thread() } else { Builder::new_multi_thread() };
        let runtime = runtime.worker_threads(2).enable_all().build()?;
        let (client, arriving) = ChatClient::start(runtime.handle(), None);
        let (sender, receiver) = mpsc::unbounded();
        let http = reqwest::Client::builder().timeout(Duration::from_secs(20)).build()?;
        let services = reqwest::Client::builder().timeout(PATIENCE).build()?;
        let asked = Asked::default();
        let past_from = Arc::new(Mutex::new(past_from));
        let (seventv, badges_arriving) = SevenTvEvents::start(runtime.handle());
        let (words, spoken) = mpsc::unbounded();
        let refused = Arc::new(Notify::new());
        let channels = Arc::new(Mutex::new(Vec::new()));
        let reader = Reader {
            images: Images { http: http.clone(), sender: sender.clone(), asked: asked.clone() },
            services,
            everywhere: Emotes::new(),
            badges: Badges::default(),
            here: HashMap::new(),
            joined: channels.clone(),
            past_from: past_from.clone(),
            seventv,
            words: words.clone(),
            refused: refused.clone(),
            fetching: HashMap::new(),
        };
        runtime.spawn(reader.run(arriving, spoken, badges_arriving));
        let looked_at = Arc::new(Mutex::new(Vec::new()));
        runtime.spawn(ask_again(http.clone(), [channels.clone(), looked_at.clone()], sender.clone()));
        Ok((
            Self {
                client,
                words,
                channels,
                looked_at,
                http,
                sender,
                asked,
                past_from,
                sent: VecDeque::new(),
                login: None,
                refused,
                runtime,
            },
            receiver,
        ))
    }

    /// Joins one more channel.
    pub fn join(&self, channel: &str) {
        self.client.join(channel);
        self.channels.lock().unwrap_or_else(PoisonError::into_inner).push(channel.to_owned());
        let (http, channel, sender) = (self.http.clone(), channel.to_owned(), self.sender.clone());
        self.runtime.spawn(async move { ask(&http, &[channel], &sender).await });
    }

    /// Asks Twitch how long the streams of a channel usually are.
    pub fn ask_for_usual_length(&self, channel: &str) {
        let (http, channel, sender) = (self.http.clone(), channel.to_owned(), self.sender.clone());
        self.runtime.spawn(async move {
            match usual_length(&http, &channel).await {
                Ok(Some(seconds)) => drop(sender.unbounded_send(Event::UsualLength(channel, seconds))),
                Ok(None) => {}
                Err(error) => log::info!("how long {channel} streams: {error:#}"),
            }
        });
    }

    /// Leaves a channel.
    pub fn leave(&self, channel: &str) {
        self.client.part(channel);
        self.channels.lock().unwrap_or_else(PoisonError::into_inner).retain(|joined| joined != channel);
        let _ = self.words.unbounded_send(Word::Left(channel.to_owned()));
    }

    /// From where channels that are joined from now on get what was written before.
    pub fn want_past(&self, from: Option<SharedString>) {
        *self.past_from.lock().unwrap_or_else(PoisonError::into_inner) = from;
    }

    /// Reads and writes with this account.
    pub fn sign_in(&self, account: ChatAuth) {
        self.client.set_auth(Some(account));
    }

    /// Goes on without an account, and forgets the login.
    pub fn sign_out(&mut self) {
        self.client.set_auth(None);
        self.login = None;
        self.runtime.spawn(account::forget_login());
    }

    /// Asks Twitch for a code, and waits until the viewer has confirmed it. `client` is the number of this app.
    pub fn ask_for_code(&mut self, client: &str) {
        let (http, refused, sender) = (self.http.clone(), self.refused.clone(), self.sender.clone());
        self.follow_login(account::sign_in(http, client.to_owned(), refused, sender));
    }

    /// Signs in with the login in the keyring.
    pub fn sign_in_again(&mut self) {
        self.follow_login(account::sign_in_again(self.http.clone(), self.refused.clone(), self.sender.clone()));
    }

    /// Lets new streams use the token of the website that the keyring has.
    pub fn use_kept_website_token(&self) {
        live::expect_website_token();
        self.runtime.spawn(async { live::use_website_token(account::website_token().await) });
    }

    /// Lets new streams use this token of the website, and keeps it in the keyring. Without one, both forget it.
    pub fn keep_website_token(&self, token: Option<String>) {
        live::use_website_token(token.clone());
        self.runtime.spawn(account::keep_website_token(token));
    }

    /// Follows one login. The one before ends.
    fn follow_login(&mut self, login: impl Future<Output = ()> + Send + 'static) {
        self.login = Some(AbortOnDrop(self.runtime.spawn(login)));
    }

    /// Writes a message. Says how many seconds to wait if there were too many.
    pub fn send(&mut self, channel: &str, text: &str, answers: Option<ReplyTarget>) -> Result<(), u64> {
        room_for_one(&mut self.sent, Instant::now())?;
        self.client.send(channel, text, answers);
        Ok(())
    }

    /// Fetches the images of messages that come from a recording.
    pub fn fetch_images_of(&self, lines: &[Line]) {
        let _runtime = self.runtime.enter();
        let images = Images { http: self.http.clone(), sender: self.sender.clone(), asked: self.asked.clone() };
        lines.iter().for_each(|line| images.fetch_all(line));
    }

    /// Looks again and again at what is on in these channels too, joined or not.
    pub fn look_at(&self, channels: Vec<String>) {
        let mut looked_at = self.looked_at.lock().unwrap_or_else(PoisonError::into_inner);
        let new: Vec<String> = channels.iter().filter(|channel| !looked_at.contains(channel)).cloned().collect();
        *looked_at = channels;
        if !new.is_empty() {
            let (http, sender) = (self.http.clone(), self.sender.clone());
            self.runtime.spawn(async move { ask(&http, &new, &sender).await });
        }
    }

    /// Fetches an image that belongs to no message.
    pub fn fetch(&self, url: &SharedString) {
        let _runtime = self.runtime.enter();
        Images { http: self.http.clone(), sender: self.sender.clone(), asked: self.asked.clone() }.fetch(url);
    }

    /// Asks what Twitch says about the account with this name.
    pub fn ask_about(&self, login: &str) {
        let (http, login, sender) = (self.http.clone(), login.to_owned(), self.sender.clone());
        self.runtime.spawn(async move {
            match person(&http, &login).await {
                Ok(person) => drop(sender.unbounded_send(Event::Person(login, person))),
                Err(error) => log::info!("somebody in chat: {error:#}"),
            }
        });
    }

    /// Forgets that the image at `url` was here, so the next message with it fetches it again.
    pub fn forget(&self, url: &SharedString) {
        self.asked.lock().unwrap_or_else(PoisonError::into_inner).remove(url);
    }
}

/// The image of an emote at twice its usual size, which stays sharp on screens with small pixels.
pub fn image_of(emote: &Emote) -> SharedString {
    match emote.provider {
        Provider::Twitch => emotes::twitch_emote_url(&emote.id, "2.0").into(),
        // Not every one of these has a second size.
        Provider::Ffz => emote.url_large.clone().into(),
        _ => emote.url.replace("/1x.", "/2x.").into(),
    }
}

/// A task that ends when this is dropped.
struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Books one more message, or says how many seconds it has to wait.
fn room_for_one(sent: &mut VecDeque<Instant>, now: Instant) -> Result<(), u64> {
    while sent.front().is_some_and(|first| now - *first >= MESSAGE_WINDOW) {
        sent.pop_front();
    }
    if sent.len() >= MOST_MESSAGES {
        return Err((MESSAGE_WINDOW - (now - sent[0])).as_secs() + 1);
    }
    sent.push_back(now);
    Ok(())
}

async fn person(http: &reqwest::Client, login: &str) -> Result<Person> {
    let query = "query($login: String) { user(login: $login) { createdAt profileImageURL(width: 70) } }";
    let body = json!({ "query": query, "variables": { "login": login } });
    let answer = http.post("https://gql.twitch.tv/gql").header("Client-ID", WEB_CLIENT_ID).json(&body).send().await?;
    let answer: Value = answer.error_for_status()?.json().await?;
    let user = &answer["data"]["user"];
    Ok(Person {
        since: user["createdAt"].as_str().and_then(|time| time.parse().ok()),
        face: user["profileImageURL"].as_str().map(|url| url.to_owned().into()),
    })
}

/// Asks again and again what is on.
async fn ask_again(http: reqwest::Client, lists: [Arc<Mutex<Vec<String>>>; 2], sender: UnboundedSender<Event>) {
    while !sender.is_closed() {
        tokio::time::sleep(INFO_INTERVAL).await;
        let mut channels: Vec<String> =
            lists.iter().flat_map(|list| list.lock().unwrap_or_else(PoisonError::into_inner).clone()).collect();
        channels.sort();
        channels.dedup();
        for some in channels.chunks(MOST_AT_ONCE) {
            ask(&http, some, &sender).await;
        }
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

/// Fetches images, each one once.
#[derive(Clone)]
struct Images {
    http: reqwest::Client,
    sender: UnboundedSender<Event>,
    asked: Asked,
}

impl Images {
    /// Fetches the images in a message that nobody has asked for yet.
    fn fetch_all(&self, line: &Line) {
        let emotes = line.pieces.iter().filter_map(|piece| match piece {
            Piece::Emote { url, .. } | Piece::Emoji { url, .. } => Some(url.clone()),
            _ => None,
        });
        emotes.chain(line.badges.iter().map(|badge| badge.url.clone().into())).for_each(|url| self.fetch(&url));
    }

    fn fetch(&self, url: &SharedString) {
        if !self.asked.lock().unwrap_or_else(PoisonError::into_inner).insert(url.clone()) {
            return;
        }
        let (images, url) = (self.clone(), url.clone());
        tokio::spawn(async move {
            match image(&images.http, &url).await {
                Ok(image) => drop(images.sender.unbounded_send(Event::Image(url, Arc::new(image)))),
                Err(error) => {
                    log::info!("{url}: {error:#}");
                    if is_unreachable(&error) {
                        images.asked.lock().unwrap_or_else(PoisonError::into_inner).remove(&url);
                    }
                }
            }
        });
    }
}

/// What belongs to one channel.
enum Here {
    /// It is on its way. These messages wait for it.
    Loading(Vec<ChatMessage>),
    /// It is here.
    Loaded { emotes: Emotes, badges: TwitchBadgeMap },
}

/// What the reader hears besides chat.
enum Word {
    /// What belongs to a channel is here.
    Loaded(Load),
    /// Nobody reads this channel any more.
    Left(String),
    /// A service that was down has emotes for a channel, or for all.
    More(Option<String>, Emotes),
}

/// What was fetched for a channel.
struct Load {
    channel: String,
    emotes: Emotes,
    badges: TwitchBadgeMap,
    past: Vec<ChatMessage>,
}

/// Turns what Twitch sends into events, and fetches what belongs to it.
struct Reader {
    images: Images,
    /// Asks for emotes and badges. Chat waits for the answers, so it gives up early.
    services: reqwest::Client,
    /// Emotes that work in every channel.
    everywhere: Emotes,
    badges: Badges,
    here: HashMap<String, Here>,
    /// The names of the channels that somebody reads.
    joined: Arc<Mutex<Vec<String>>>,
    past_from: Arc<Mutex<Option<SharedString>>>,
    seventv: SevenTvEvents,
    words: UnboundedSender<Word>,
    refused: Arc<Notify>,
    /// Fetches what belongs to a channel, or to all. While a service is down, it goes on.
    fetching: HashMap<Option<String>, AbortOnDrop>,
}

impl Reader {
    async fn run(
        mut self,
        mut arriving: UnboundedReceiver<ChatEvent>,
        mut spoken: UnboundedReceiver<Word>,
        mut worn: UnboundedReceiver<twitch::badges::SevenTvEvent>,
    ) {
        self.load_everywhere().await;
        while !self.images.sender.is_closed() {
            tokio::select! {
                Some(event) = arriving.next() => {
                    // The app may have started without a connection.
                    if matches!(event, ChatEvent::Connected) && (self.everywhere.is_empty() || self.badges.is_empty()) {
                        self.load_everywhere().await;
                    }
                    self.hear(event);
                }
                Some(word) = spoken.next() => match word {
                    Word::Loaded(load) => self.settle(load),
                    Word::Left(channel) => {
                        self.here.remove(&channel);
                        self.fetching.remove(&Some(channel));
                    }
                    Word::More(channel, emotes) => self.add(channel, emotes),
                },
                Some(event) = worn.next() => self.badges.hear(event),
                else => return,
            }
        }
    }

    /// Fetches what works in every channel.
    async fn load_everywhere(&mut self) {
        let (emotes, badges) = futures::join!(emotes_of(&self.services, None), Badges::load(&self.services));
        self.badges = badges;
        self.everywhere = emotes.by_name;
        self.tell(Event::Emotes(None, self.everywhere.values().cloned().collect()));
        if !emotes.is_complete {
            let asking = ask_for_more(self.images.http.clone(), None, self.words.clone());
            self.fetching.insert(None, AbortOnDrop(tokio::spawn(asking)));
        }
    }

    /// Adds emotes of a service that was down before. They show from the next message on.
    fn add(&mut self, channel: Option<String>, more: Emotes) {
        let emotes = match &channel {
            None => &mut self.everywhere,
            Some(channel) => match self.here.get_mut(channel) {
                Some(Here::Loaded { emotes, .. }) => emotes,
                _ => return,
            },
        };
        emotes.extend(more);
        let all = emotes.values().cloned().collect();
        self.tell(Event::Emotes(channel, all));
    }

    fn tell(&self, event: Event) {
        let _ = self.images.sender.unbounded_send(event);
    }

    fn hear(&mut self, event: ChatEvent) {
        match event {
            ChatEvent::Message(message) => self.receive(message),
            ChatEvent::ClearMessage { channel, message_id } => self.tell(Event::Removed(channel, message_id)),
            ChatEvent::ClearChat { channel, user_id, .. } => self.tell(Event::Cleared(channel, user_id)),
            ChatEvent::RoomState { channel, state } => {
                if let Some(room) = &state.room_id {
                    self.load(&channel, room);
                }
                self.tell(Event::Limits(channel, limits(&state)));
            }
            ChatEvent::Notice { channel: Some(channel), text } => {
                self.tell(Event::Message(channel, Line::note(text)));
            }
            ChatEvent::AuthFailed => self.refused.notify_one(),
            ChatEvent::Disconnected(reason) => log::info!("chat is disconnected: {reason}"),
            _ => {}
        }
    }

    /// Hands a message on, or lets it wait until the emotes of its channel are here.
    fn receive(&mut self, message: ChatMessage) {
        if let Some(room) = message.room_id.clone() {
            self.load(&message.channel, &room);
        }
        if let Some(Here::Loading(waiting)) = self.here.get_mut(&message.channel) {
            return waiting.push(message);
        }
        let line = self.line(&message);
        self.images.fetch_all(&line);
        self.tell(Event::Message(message.channel, line));
    }

    /// Fetches what belongs to a channel, unless that has begun.
    fn load(&mut self, channel: &str, room: &str) {
        let is_joined = || {
            let joined = self.joined.lock().unwrap_or_else(PoisonError::into_inner);
            joined.iter().any(|joined| joined == channel)
        };
        // Messages still arrive for a moment after a channel was left.
        if self.here.contains_key(channel) || !is_joined() {
            return;
        }
        self.here.insert(channel.to_owned(), Here::Loading(Vec::new()));
        self.seventv.subscribe_channel(room);
        let (http, patient, words) = (self.services.clone(), self.images.http.clone(), self.words.clone());
        let (place, channel, room) = (Some(channel.to_owned()), channel.to_owned(), room.to_owned());
        let past_from = self.past_from.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let fetching = tokio::spawn(async move {
            let past = async {
                match &past_from {
                    Some(address) => past_messages(&http, address, &channel).await,
                    None => Ok(Vec::new()),
                }
            };
            let (emotes, badges, past) =
                futures::join!(emotes_of(&http, Some(&room)), badges::of_twitch(&http, Some(&channel)), past);
            let badges = badges.inspect_err(|error| log::info!("badges of {channel}: {error:#}")).unwrap_or_default();
            let past = past.inspect_err(|error| log::info!("the past of {channel}: {error:#}")).unwrap_or_default();
            let load = Load { channel: channel.clone(), emotes: emotes.by_name, badges, past };
            let _ = words.unbounded_send(Word::Loaded(load));
            if !emotes.is_complete {
                ask_for_more(patient, Some((channel, room)), words).await;
            }
        });
        self.fetching.insert(place, AbortOnDrop(fetching));
    }

    fn settle(&mut self, load: Load) {
        let Load { channel, emotes, badges, past } = load;
        if !self.here.contains_key(&channel) {
            return;
        }
        self.tell(Event::Emotes(Some(channel.clone()), emotes.values().cloned().collect()));
        let before = self.here.insert(channel.clone(), Here::Loaded { emotes, badges });
        if !past.is_empty() {
            let lines: Vec<Line> = past.iter().map(|message| self.line(message)).collect();
            lines.iter().for_each(|line| self.images.fetch_all(line));
            self.tell(Event::Past(channel, lines));
        }
        if let Some(Here::Loading(waiting)) = before {
            missing_in(&past, waiting).into_iter().for_each(|message| self.receive(message));
        }
    }

    fn line(&self, message: &ChatMessage) -> Line {
        let (emotes, badges) = match self.here.get(&message.channel) {
            Some(Here::Loaded { emotes, badges }) => (Some(emotes), Some(badges)),
            _ => (None, None),
        };
        let known = |word: &str| emotes.and_then(|here| here.get(word)).or_else(|| self.everywhere.get(word));
        // Twitch puts the name of who is answered first. The line above the message says it already.
        let answered = message.reply_to.as_ref().map(|(name, _)| format!("@{name} "));
        let skipped = answered.filter(|start| message.text.starts_with(start.as_str())).map_or(0, |start| start.len());
        let own = message.emotes.iter().map(|emote| TwitchEmoteRange {
            start: emote.start.saturating_sub(message.text[..skipped].chars().count()),
            ..emote.clone()
        });
        let text = &message.text[skipped..];
        Line {
            origin: None,
            id: message.id.clone(),
            chatter: message.user_id.clone(),
            login: message.login.clone(),
            name: message.display_name.clone().into(),
            color: message.color.as_deref().and_then(|color| Rgba::try_from(color).ok()).map(Hsla::from),
            badges: self.badges.of(&message.user_id, &message.badges, badges),
            notice: message.system_text.clone().filter(|_| message.kind == MessageKind::UserNotice).map(Into::into),
            answers: message.reply_to.clone().map(|(name, text)| (name.into(), text.into())),
            thread: message.thread_id.clone(),
            pieces: pieces(text, &own.collect::<Vec<_>>(), known),
            text: text.to_owned(),
            sent: message.timestamp_ms,
            is_action: message.kind == MessageKind::Action,
            is_first: message.first_message,
            is_deleted: false,
            verdict: Verdict::Plain,
        }
    }
}

/// The messages that arrived but are not part of the past, which may reach up to now.
fn missing_in(past: &[ChatMessage], arrived: Vec<ChatMessage>) -> Vec<ChatMessage> {
    let known: HashSet<&str> = past.iter().map(|message| message.id.as_str()).collect();
    arrived.into_iter().filter(|message| !known.contains(message.id.as_str())).collect()
}

/// Who may write, in words.
fn limits(state: &RoomState) -> Option<SharedString> {
    let mut limits = Vec::new();
    if state.subs_only {
        limits.push("subscribers only".to_owned());
    }
    match state.followers_only {
        Some(0) => limits.push("followers only".to_owned()),
        Some(minutes) => limits.push(format!("followers of {minutes} min only")),
        None => {}
    }
    if state.emote_only {
        limits.push("emotes only".to_owned());
    }
    if state.slow > 0 {
        limits.push(format!("one message in {} s", state.slow));
    }
    (!limits.is_empty()).then(|| limits.join(", ").into())
}

/// Asks the service at `address`, which is outside Twitch, for the last messages of a channel, without those that a moderator removed.
async fn past_messages(http: &reqwest::Client, address: &str, channel: &str) -> Result<Vec<ChatMessage>> {
    let scheme = if address.contains("://") { "" } else { "https://" };
    let url = format!(
        "{scheme}{address}/api/v2/recent-messages/{channel}?limit={PAST_MESSAGES}\
         &hide_moderation_messages=true&hide_moderated_messages=true"
    );
    let answer: Value = http.get(url).send().await?.error_for_status()?.json().await?;
    let lines = answer["messages"].as_array().context("no messages")?.iter().filter_map(Value::as_str);
    let messages = lines.filter_map(IrcMessage::parse).filter(|message| message.command != "NOTICE");
    Ok(messages.filter_map(|message| ChatMessage::from_irc(&message)).collect())
}

async fn image(http: &reqwest::Client, url: &str) -> Result<Image> {
    let bytes = http.get(url).send().await?.error_for_status()?.bytes().await?;
    let format = match &bytes[..bytes.len().min(12)] {
        [b'G', b'I', b'F', ..] => ImageFormat::Gif,
        [0x89, b'P', b'N', b'G', ..] => ImageFormat::Png,
        [b'R', b'I', b'F', b'F', ..] => ImageFormat::Webp,
        [0xff, 0xd8, ..] => ImageFormat::Jpeg,
        [b'<', ..] => ImageFormat::Svg,
        _ => return Err(anyhow::anyhow!("unknown image format")).context(url.to_owned()),
    };
    Ok(Image::from_bytes(format, bytes.to_vec()))
}

/// What the services for emotes have said.
struct Answers {
    by_name: Emotes,
    /// Whether all of them have answered.
    is_complete: bool,
}

/// The emotes of 7TV, BTTV and FFZ that work in every channel, or those that the channel `room` added there.
async fn emotes_of(http: &reqwest::Client, room: Option<&str>) -> Answers {
    let (ffz, bttv, seventv) = match room {
        Some(room) => {
            let ffz = async { emotes::ffz_channel(http, room).await.map(|room| room.emotes) };
            futures::join!(ffz, emotes::bttv_channel(http, room), emotes::seventv_channel(http, room))
        }
        None => futures::join!(emotes::ffz_global(http), emotes::bttv_global(http), emotes::seventv_global(http)),
    };
    let mut answers = Answers { by_name: Emotes::new(), is_complete: true };
    // Later services win where two of them use the same word.
    for service in [ffz, bttv, seventv] {
        match service {
            Ok(found) => answers.by_name.extend(found.into_iter().map(|emote| (emote.name.clone(), emote))),
            Err(error) => {
                log::warn!("emotes are missing: {error:#}");
                answers.is_complete = false;
            }
        }
    }
    answers
}

/// Asks the services again until all of them have answered. `place` is a channel and its room, or every channel.
async fn ask_for_more(http: reqwest::Client, place: Option<(String, String)>, words: UnboundedSender<Word>) {
    let (channel, room) = place.unzip();
    let mut pause = FIRST_PAUSE;
    loop {
        tokio::time::sleep(pause).await;
        let Answers { by_name, is_complete } = emotes_of(&http, room.as_deref()).await;
        if words.unbounded_send(Word::More(channel.clone(), by_name)).is_err() || is_complete {
            return;
        }
        pause = (pause * 2).min(Duration::from_secs(3600));
    }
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
        if own.is_none() && emoji::is_in(word) {
            pieces.extend(emoji::apart(word));
            continue;
        }
        let name = SharedString::from(word.to_owned());
        pieces.push(if let Some(emote) = own {
            let url = emotes::twitch_emote_url(&emote.id, "2.0").into();
            Piece::Emote { name, url, from: Provider::Twitch, is_stacked: false }
        } else if let Some(emote) = known(word) {
            let is_stacked = emote.zero_width && matches!(pieces.last(), Some(Piece::Emote { .. }));
            Piece::Emote { name, url: image_of(emote), from: emote.provider, is_stacked }
        } else if address(word).is_some() {
            Piece::Link(name)
        } else if word.len() > 1 && word.starts_with('@') {
            Piece::Name(name)
        } else {
            Piece::Word(name)
        });
    }
    pieces
}

/// The address that a word stands for, if it is one.
pub fn address(word: &str) -> Option<String> {
    /// Endings that make a word an address even without anything around it. Many sentences lack the space after a dot.
    const ENDINGS: [&str; 22] = [
        "com", "net", "org", "tv", "gg", "io", "co", "me", "dev", "app", "be", "ly", "uk", "de", "fr", "ca", "au",
        "jp", "eu", "nl", "se", "wiki",
    ];
    let mut word = word.trim_start_matches(['(', '"']);
    // A parenthesis that opens in the address closes there too.
    while let Some(rest) = word.strip_suffix(['.', ',', '!', '?', ')', '"'])
        && (!word.ends_with(')') || word.matches(')').count() > word.matches('(').count())
    {
        word = rest;
    }
    if word.starts_with("https://") || word.starts_with("http://") {
        return Some(word.to_owned());
    }
    let (host, _) = word.split_once('/').unwrap_or((word, ""));
    let (name, ending) = host.rsplit_once('.')?;
    let is_name = !name.is_empty()
        && name
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'));
    (is_name && ENDINGS.contains(&ending.to_ascii_lowercase().as_str())).then(|| format!("https://{word}"))
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::thread;

    use twitch::emotes::EmoteScope;

    use super::*;

    /// A chat whose requests all end at a proxy, which notes what they were for.
    struct Trial {
        runtime: Runtime,
        images: Images,
        arriving: UnboundedSender<ChatEvent>,
        words: UnboundedSender<Word>,
        hosts: Arc<Mutex<Vec<String>>>,
        events: UnboundedReceiver<Event>,
        /// 7TV has a connection of its own, which nothing drives.
        _idle: Runtime,
    }

    impl Trial {
        fn start(past_from: &str, joined: &str) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
            let proxy = format!("http://{}", listener.local_addr().expect("an address"));
            let hosts = Arc::new(Mutex::new(Vec::new()));
            thread::spawn({
                let hosts = hosts.clone();
                move || {
                    for asking in listener.incoming().flatten() {
                        let mut line = String::new();
                        BufReader::new(asking).read_line(&mut line).expect("a line such as CONNECT example.com:443");
                        let host = line.split([' ', ':']).nth(1).unwrap_or_default().to_owned();
                        hosts.lock().expect("a list").push(host);
                    }
                }
            });
            let http = reqwest::Client::builder().proxy(reqwest::Proxy::all(proxy).expect("a proxy"));
            let http = http.build().expect("a client");
            let [runtime, idle] =
                [(); 2].map(|()| Builder::new_current_thread().enable_all().build().expect("a runtime"));
            let (arriving, arrived) = mpsc::unbounded();
            let (words, spoken) = mpsc::unbounded();
            let (seventv, worn) = SevenTvEvents::start(idle.handle());
            let (sender, events) = mpsc::unbounded();
            let images = Images { http, sender, asked: Asked::default() };
            let reader = Reader {
                images: images.clone(),
                services: images.http.clone(),
                everywhere: Emotes::new(),
                badges: Badges::default(),
                here: HashMap::new(),
                joined: Arc::new(Mutex::new(vec![joined.to_owned()])),
                past_from: Arc::new(Mutex::new(Some(past_from.to_owned().into()))),
                seventv,
                words: words.clone(),
                refused: Arc::default(),
                fetching: HashMap::new(),
            };
            runtime.spawn(reader.run(arrived, spoken, worn));
            let trial = Self { runtime, images, arriving, words, hosts, events, _idle: idle };
            trial.wait();
            trial
        }

        fn wait(&self) {
            self.runtime.block_on(async { tokio::time::sleep(Duration::from_millis(100)).await });
        }

        fn arrive(&self, event: ChatEvent) {
            self.arriving.unbounded_send(event).expect("a reader");
            self.wait();
        }

        /// Lets Twitch say which room a channel is.
        fn open(&self, channel: &str) {
            let state = RoomState { room_id: Some("1".to_owned()), ..RoomState::default() };
            self.arrive(ChatEvent::RoomState { channel: channel.to_owned(), state });
        }

        /// How often something was asked of a host.
        fn asked(&self, wanted: &str) -> usize {
            self.hosts.lock().expect("a list").iter().filter(|host| *host == wanted).count()
        }
    }

    #[test]
    fn what_works_everywhere_is_fetched_once_there_is_a_connection() {
        let trial = Trial::start("history.example", "a");
        assert_eq!(trial.asked("7tv.io"), 1);
        trial.arrive(ChatEvent::Connected);
        assert_eq!(trial.asked("7tv.io"), 2);
    }

    #[test]
    fn a_service_that_was_down_is_asked_again() {
        let trial = Trial::start("history.example", "a");
        trial.open("a");
        assert_eq!(trial.asked("7tv.io"), 2, "for all channels, and for this one");
        (0..11).for_each(|_| trial.wait());
        assert_eq!(trial.asked("7tv.io"), 4);
        assert_eq!(trial.asked("history.example"), 1);
    }

    #[test]
    fn nobody_asks_again_for_a_channel_that_was_left() {
        let trial = Trial::start("history.example", "a");
        trial.open("a");
        trial.words.unbounded_send(Word::Left("a".to_owned())).expect("a reader");
        (0..11).for_each(|_| trial.wait());
        assert_eq!(trial.asked("7tv.io"), 3, "for all channels, for this one, and again for all");
    }

    #[test]
    fn emotes_that_come_late_show_in_the_next_message() {
        let mut trial = Trial::start("history.example", "a");
        trial.open("a");
        for (channel, name) in [(None, "Everywhere"), (Some("a".to_owned()), "Here"), (Some("b".to_owned()), "There")] {
            let emote = emotes::twitch_emote("1", name, EmoteScope::Channel, None);
            let more = Word::More(channel, Emotes::from([(name.to_owned(), emote)]));
            trial.words.unbounded_send(more).expect("a reader");
        }
        trial.wait();
        let message = IrcMessage::parse(":b!b@b.tmi.twitch.tv PRIVMSG #a :Everywhere Here There").expect("a line");
        trial.arrive(ChatEvent::Message(ChatMessage::from_irc(&message).expect("a message")));
        let shown = std::iter::from_fn(|| trial.events.try_recv().ok()).find_map(|event| match event {
            Event::Message(_, line) => Some(line.pieces),
            _ => None,
        });
        let is_emote = |piece: &Piece| matches!(piece, Piece::Emote { .. });
        assert_eq!(shown.expect("a message").iter().map(is_emote).collect::<Vec<_>>(), [true, true, false]);
    }

    #[test]
    fn a_channel_that_comes_back_starts_over() {
        let trial = Trial::start("history.example", "a");
        let join = |channel: &str| {
            trial.open(channel);
        };
        join("a");
        join("a");
        assert_eq!(trial.asked("history.example"), 1);
        trial.words.unbounded_send(Word::Left("a".to_owned())).expect("a reader");
        trial.wait();
        join("a");
        assert_eq!(trial.asked("history.example"), 2);
        // Twitch still sends something for a moment after a channel was left.
        join("left");
        assert_eq!(trial.asked("history.example"), 2);
    }

    #[test]
    fn an_image_that_did_not_arrive_is_fetched_again() {
        let trial = Trial::start("history.example", "a");
        for times in 1..3 {
            let _runtime = trial.runtime.enter();
            trial.images.fetch(&"https://images.example/1.png".into());
            trial.wait();
            assert_eq!(trial.asked("images.example"), times);
        }
    }

    fn word(text: &str) -> Piece {
        Piece::Word(text.to_owned().into())
    }

    #[test]
    fn twitch_counts_characters_and_not_bytes() {
        let twitch = [TwitchEmoteRange { id: "25".to_owned(), start: 4, end: 8 }];
        let pieces = pieces("日本🎉 Kappa ok", &twitch, |_| None);
        assert_eq!(pieces.len(), 4);
        assert_eq!(pieces[0], word("日本"));
        assert!(matches!(&pieces[1], Piece::Emoji { text, .. } if text == "🎉"));
        assert!(matches!(&pieces[2], Piece::Emote { name, .. } if name == "Kappa"));
        assert_eq!(pieces[3], word("ok"));
    }

    #[test]
    fn an_address_is_told_from_a_sentence() {
        assert_eq!(address("https://example.com/a?b=c").as_deref(), Some("https://example.com/a?b=c"));
        assert_eq!(address("(clips.twitch.tv/Some-Clip)").as_deref(), Some("https://clips.twitch.tv/Some-Clip"));
        let wiki = "https://en.wikipedia.org/wiki/Rust_(programming_language)";
        for text in [wiki.to_owned(), format!("({wiki})"), format!("{wiki},"), format!("{wiki}).")] {
            assert_eq!(address(&text).as_deref(), Some(wiki), "{text}");
        }
        for word in ["ok.so", "3.5", "wait...what", ".com", "and/or", "a@b.com"] {
            assert_eq!(address(word), None, "{word}");
        }
    }

    #[test]
    fn a_message_that_the_past_has_too_shows_once() {
        let message = |id: &str| {
            let line = format!("@id={id};room-id=1;user-id=2 :a!a@a.tmi.twitch.tv PRIVMSG #a :hello");
            ChatMessage::from_irc(&IrcMessage::parse(&line).expect("a line")).expect("a message")
        };
        let left = missing_in(&[message("one"), message("two")], vec![message("two"), message("three")]);
        assert_eq!(left.iter().map(|message| message.id.as_str()).collect::<Vec<_>>(), ["three"]);
    }

    #[test]
    fn too_many_messages_have_to_wait() {
        let start = Instant::now();
        let mut sent = VecDeque::new();
        for second in 0..19 {
            assert_eq!(room_for_one(&mut sent, start + Duration::from_secs(second)), Ok(()));
        }
        assert_eq!(room_for_one(&mut sent, start + Duration::from_secs(20)), Err(12));
        assert_eq!(room_for_one(&mut sent, start + Duration::from_secs(31)), Ok(()));
        assert_eq!(room_for_one(&mut sent, start + Duration::from_secs(31)), Err(2));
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
