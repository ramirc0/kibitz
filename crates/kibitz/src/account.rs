//! Signing in to Twitch by code, and the system keyring that holds the login.

use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use futures::channel::mpsc::UnboundedSender;
use gpui::SharedString;
use twitch::emotes::{self, EmoteScope};
use twitch::helix::{self, Helix, Token};

use crate::chat::Event;
use crate::info::{Info, about};

/// Time between two looks at who is live among the followed channels.
const FOLLOWED_INTERVAL: Duration = Duration::from_secs(60);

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
pub async fn sign_in(http: reqwest::Client, client: String, sender: UnboundedSender<Event>) {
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
            stay_signed_in(http, token, sender).await;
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
pub async fn sign_in_again(http: reqwest::Client, sender: UnboundedSender<Event>) {
    let token = async {
        let old: Token = serde_json::from_str(&aside(|| kept(LOGIN)).await.context("the keyring")?)?;
        let token = helix::ensure_valid(&http, &old).await?;
        if token.access_token != old.access_token {
            keep_login(token.clone(), &sender).await;
        }
        anyhow::Ok(token)
    };
    match token.await {
        Ok(token) => stay_signed_in(http, token, sender).await,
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

/// Says who signed in, then which emotes they own and again and again which channels they follow are live.
async fn stay_signed_in(http: reqwest::Client, mut token: Token, sender: UnboundedSender<Event>) {
    let tell = |event| sender.unbounded_send(event).is_ok();
    tell(Event::SignedIn(token.clone()));
    match Helix::new(http.clone(), token.clone()).user_emotes(None).await {
        Ok(own) => {
            let own = own.iter().map(|emote| emotes::from_helix(emote, EmoteScope::User)).collect();
            tell(Event::OwnEmotes(own));
        }
        Err(error) => log::info!("your emotes: {error:#}"),
    }
    let mut is_open = true;
    while is_open {
        match Helix::new(http.clone(), token.clone()).followed_streams().await {
            Ok(streams) => {
                let names: Vec<String> = streams.iter().take(100).map(|stream| stream.user_login.clone()).collect();
                let known = about(&http, &names).await.unwrap_or_default();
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
                is_open = tell(Event::Followed(live.collect()));
            }
            Err(error) => {
                log::info!("followed channels: {error:#}");
                match helix::ensure_valid(&http, &token).await {
                    Ok(new) if new.access_token != token.access_token => {
                        keep_login(new.clone(), &sender).await;
                        token = new;
                        is_open = tell(Event::SignedIn(token.clone()));
                    }
                    Ok(_) => is_open = !sender.is_closed(),
                    Err(error) => {
                        tell(Event::NotSignedIn(format!("{error:#}")));
                        return;
                    }
                }
            }
        }
        tokio::time::sleep(FOLLOWED_INTERVAL).await;
    }
}
