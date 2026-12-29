//! Signing in to Twitch by code, and the system keyring that holds the login.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use futures::channel::mpsc::UnboundedSender;
use gpui::SharedString;
use tokio::sync::Notify;
use twitch::emotes::{self, Emote, EmoteScope};
use twitch::helix::{self, Helix, Token};

use crate::chat::Event;
use crate::info::{Info, about};
use crate::live::is_unreachable;

/// Time between two looks at who is live among the followed channels.
const FOLLOWED_INTERVAL: Duration = Duration::from_secs(60);

/// Time between two tries to reach Twitch.
const RETRY: Duration = Duration::from_secs(10);

/// What the keyring calls the login by code.
const LOGIN: &str = "login";

/// What the keyring calls the token of the website.
const WEBSITE_TOKEN: &str = "website-token";

/// The code that the viewer confirms on Twitch.
#[derive(Clone, Debug)]
pub struct Code {
    /// The letters.
    pub letters: SharedString,
    /// The page to open, which knows the letters already.
    pub address: SharedString,
    /// When it lapses.
    pub until: Instant,
}

/// Keeps a text in the system keyring, or deletes it. This can wait for the viewer to unlock the keyring.
fn keep(name: &str, text: Option<&str>) -> Result<()> {
    let entry = keyring::Entry::new(env!("CARGO_BIN_NAME"), name)?;
    match text {
        Some(text) => entry.set_password(text)?,
        None => match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => {}
            Err(error) => return Err(error.into()),
        },
    }
    Ok(())
}

fn kept(name: &str) -> Result<String> {
    Ok(keyring::Entry::new(env!("CARGO_BIN_NAME"), name)?.get_password()?)
}

/// Runs work that can wait for a long time beside everything else.
async fn aside<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(work).await?
}

/// Signs in with a code that the viewer confirms in a browser. Everything on the way arrives as events.
pub async fn sign_in(http: reqwest::Client, client: String, refused: Arc<Notify>, sender: UnboundedSender<Event>) {
    let tell = |event| drop(sender.unbounded_send(event));
    let token = async {
        let code = helix::start_device_flow(&http, &client).await?;
        tell(Event::Code(Code {
            letters: code.user_code.clone().into(),
            address: code.verification_uri.clone().into(),
            until: Instant::now() + Duration::from_secs(code.expires_in),
        }));
        helix::poll_device_flow(&http, &client, &code).await
    };
    match token.await {
        Ok(token) => {
            keep_login(token.clone(), &sender).await;
            stay_signed_in(http, token, refused, sender).await;
        }
        Err(error) => tell(Event::NotSignedIn(format!("{error:#}"))),
    }
}

async fn keep_login(token: Token, sender: &UnboundedSender<Event>) {
    let saved = aside(move || keep(LOGIN, Some(&serde_json::to_string(&token)?))).await;
    if let Err(error) = saved {
        log::warn!("the login lasts until the app ends: {error:#}");
        let _ = sender.unbounded_send(Event::Note("No keyring here. The login lasts until the app ends".to_owned()));
    }
}

/// Signs in with what the keyring holds.
pub async fn sign_in_again(http: reqwest::Client, refused: Arc<Notify>, sender: UnboundedSender<Event>) {
    let token = async {
        let old: Token = serde_json::from_str(&aside(|| kept(LOGIN)).await.context("the keyring")?)?;
        let token = renewed(&http, &old).await?;
        if token.access_token != old.access_token {
            keep_login(token.clone(), &sender).await;
        }
        anyhow::Ok(token)
    };
    match token.await {
        Ok(token) => stay_signed_in(http, token, refused, sender).await,
        Err(error) => drop(sender.unbounded_send(Event::NotSignedIn(format!("{error:#}")))),
    }
}

/// Forgets the login.
pub async fn forget_login() {
    if let Err(error) = aside(|| keep(LOGIN, None)).await {
        log::warn!("the login is still in the keyring: {error:#}");
    }
}

/// Keeps the token of the website, or deletes it.
pub async fn keep_website_token(token: Option<String>) {
    if let Err(error) = aside(move || keep(WEBSITE_TOKEN, token.as_deref())).await {
        log::warn!("the website token is not in the keyring: {error:#}");
    }
}

/// The token of the website, if the keyring has it.
pub async fn website_token() -> Option<String> {
    aside(|| kept(WEBSITE_TOKEN)).await.inspect_err(|error| log::warn!("the website token: {error:#}")).ok()
}

/// A token that works. Without a connection it waits for one, because only Twitch can refuse a login.
async fn renewed(http: &reqwest::Client, token: &Token) -> Result<Token> {
    loop {
        match helix::ensure_valid(http, token).await {
            Err(error) if is_unreachable(&error) => log::info!("the login has to wait: {error:#}"),
            answer => return answer,
        }
        tokio::time::sleep(RETRY).await;
    }
}

/// Says who signed in, then which emotes they own and again and again which channels they follow are live.
///
/// Chat calls `refused` when it does not take the token, which lapses while a computer sleeps.
async fn stay_signed_in(http: reqwest::Client, mut token: Token, refused: Arc<Notify>, sender: UnboundedSender<Event>) {
    let tell = |event| sender.unbounded_send(event).is_ok();
    tell(Event::SignedIn(token.clone()));
    let (mut has_emotes, mut is_refused) = (false, false);
    // The token that chat got after it had refused one.
    let mut second_try = None;
    while !sender.is_closed() {
        if !has_emotes {
            match own_emotes(&http, &token).await {
                Ok(own) => has_emotes = tell(Event::OwnEmotes(own)),
                Err(error) => log::info!("your emotes: {error:#}"),
            }
        }
        let live = followed(&http, &token).await;
        let is_good = live.is_ok() && !is_refused;
        match live {
            Ok(live) => _ = tell(Event::Followed(live)),
            Err(error) => log::info!("followed channels: {error:#}"),
        }
        if !is_good {
            let new = match renewed(&http, &token).await {
                Ok(new) if is_refused && second_try.as_ref() == Some(&new.access_token) => {
                    tell(Event::NotSignedIn("Twitch refused the login".to_owned()));
                    return;
                }
                Ok(new) => new,
                Err(error) => {
                    tell(Event::NotSignedIn(format!("{error:#}")));
                    return;
                }
            };
            let is_new = new.access_token != token.access_token;
            token = new;
            if is_new {
                keep_login(token.clone(), &sender).await;
            }
            if is_refused {
                second_try = Some(token.access_token.clone());
            }
            if is_new || is_refused {
                tell(Event::SignedIn(token.clone()));
            }
        }
        is_refused = tokio::select! {
            () = tokio::time::sleep(FOLLOWED_INTERVAL) => false,
            () = refused.notified() => true,
        };
    }
}

/// The emotes of Twitch that the viewer owns.
async fn own_emotes(http: &reqwest::Client, token: &Token) -> Result<Vec<Emote>> {
    let own = Helix::new(http.clone(), token.clone()).user_emotes(None).await?;
    Ok(own.iter().map(|emote| emotes::from_helix(emote, EmoteScope::User)).collect())
}

/// The channels that the viewer follows and that are live.
async fn followed(http: &reqwest::Client, token: &Token) -> Result<Vec<(String, Info)>> {
    let streams = Helix::new(http.clone(), token.clone()).followed_streams().await?;
    let names: Vec<String> = streams.iter().take(100).map(|stream| stream.user_login.clone()).collect();
    let known = about(http, &names).await.unwrap_or_default();
    let live = streams.into_iter().map(|stream| {
        let known = known.iter().find(|(login, _)| *login == stream.user_login);
        let info = Info {
            name: stream.user_name.into(),
            title: stream.title.into(),
            category: stream.game_name.into(),
            cover: known.and_then(|(_, info)| info.cover.clone()),
            tags: known.map(|(_, info)| info.tags.clone()).unwrap_or_default(),
            viewers: stream.viewer_count,
            since: stream.started_at.parse().ok(),
            face: known.and_then(|(_, info)| info.face.clone()),
        };
        (stream.user_login, info)
    });
    Ok(live.collect())
}

#[cfg(test)]
mod tests {
    use futures::channel::mpsc;

    use super::*;

    #[test]
    fn a_lost_connection_signs_nobody_out() {
        // Nothing listens on this port.
        let nowhere = reqwest::Proxy::all("http://127.0.0.1:9").expect("an address");
        let http = reqwest::Client::builder().proxy(nowhere).build().expect("a client");
        let token = Token {
            client_id: "app".to_owned(),
            access_token: "old".to_owned(),
            refresh_token: Some("new".to_owned()),
            user_id: "1".to_owned(),
            login: "viewer".to_owned(),
            scopes: Vec::new(),
        };
        let (sender, mut events) = mpsc::unbounded();
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a runtime");
        let login = stay_signed_in(http, token, Arc::default(), sender);
        let ended = runtime.block_on(async { tokio::time::timeout(Duration::from_millis(500), login).await });
        assert!(matches!(events.try_recv(), Ok(Event::SignedIn(_))));
        assert!(events.try_recv().is_err() && ended.is_err(), "it waits for the connection");
    }
}
