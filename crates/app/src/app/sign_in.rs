//! The page for signing in, and what changes once the viewer has.

use std::time::Instant;

use gpui::{
    Context, Div, InteractiveElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use twitch::chat::ChatAuth;
use twitch::helix::Token;

use super::{App, Ask, Page};
use crate::account::Code;
use crate::info::duration;
use crate::look::Look;
use crate::settings::CLIENT;

/// Where the viewer registers an app of their own.
const REGISTER: &str = "https://dev.twitch.tv/console/apps/create";

/// Where signing in is.
pub enum SignIn {
    /// Twitch wants to know which app asks, and nobody has said it.
    NeedsClient,
    /// The code is on its way.
    Asking,
    /// Twitch waits for the viewer.
    Waiting(Code),
    /// It did not work.
    Failed(SharedString),
}

/// Who is signed in.
pub struct Account {
    /// The name in the address of the account.
    pub login: String,
}

impl App {
    /// Opens the page for signing in, or signs out.
    pub(super) fn sign_in_or_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.account.take().is_some() {
            self.chat.sign_out();
            self.memory.now.is_signed_in = false;
            self.followed.clear();
            self.judge_again(cx);
            return self.say("Signed out", cx);
        }
        self.start_to_sign_in(window, cx);
    }

    /// Takes the login and the token of the website from the keyring, if they are there.
    pub(super) fn use_keyring(&mut self, cx: &mut Context<Self>) {
        if self.memory.now.is_signed_in {
            self.chat.sign_in_again();
        }
        if self.memory.now.has_website_token {
            self.chat.use_kept_website_token();
        }
        cx.notify();
    }

    /// Keeps the token of the website in the keyring, or deletes it. New sessions use it.
    pub(super) fn use_website_token(&mut self, token: &str, cx: &mut Context<Self>) {
        let is_token = token.len() >= 20 && token.bytes().all(|byte| byte.is_ascii_alphanumeric());
        match token {
            "" => {
                self.chat.keep_website_token(None);
                self.say("The website token is gone", cx);
            }
            _ if is_token => {
                self.chat.keep_website_token(Some(token.to_owned()));
                self.say("The keyring holds the token. Channels that open from now on use it", cx);
            }
            _ => return self.say("This is no token of the website", cx),
        }
        self.memory.now.has_website_token = !token.is_empty();
    }

    pub(super) fn start_to_sign_in(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let client = self.setup.settings.text(&CLIENT);
        self.page = Some(Page::SignIn(if client.is_empty() {
            SignIn::NeedsClient
        } else {
            self.chat.ask_for_code(&client);
            SignIn::Asking
        }));
        cx.notify();
    }

    /// Reads a key while the page for signing in is open.
    pub(super) fn press_on_sign_in(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Page::SignIn(state)) = &self.page else { return };
        match (key, state) {
            ("Enter", SignIn::Waiting(code)) => cx.open_url(&code.address),
            ("Enter", SignIn::NeedsClient) => {
                self.ask(Ask::Client, self.setup.settings.text(&CLIENT), window, cx);
            }
            ("o", SignIn::NeedsClient) => cx.open_url(REGISTER),
            ("Enter", SignIn::Failed(_)) => self.start_to_sign_in(window, cx),
            ("c", SignIn::Failed(_)) => {
                self.ask(Ask::Client, self.setup.settings.text(&CLIENT), window, cx);
            }
            _ => {}
        }
    }

    pub(super) fn hear_code(&mut self, code: Code, cx: &mut Context<Self>) {
        if let Some(Page::SignIn(state)) = &mut self.page {
            *state = SignIn::Waiting(code);
            cx.notify();
        }
    }

    pub(super) fn hear_signed_in(&mut self, token: Token, cx: &mut Context<Self>) {
        let is_new = self.account.is_none();
        self.chat.sign_in(ChatAuth { login: token.login.clone(), token: token.access_token });
        self.account = Some(Account { login: token.login });
        self.memory.now.is_signed_in = true;
        self.judge_again(cx);
        if matches!(self.page, Some(Page::SignIn(_))) {
            self.page = None;
        }
        if let Some(account) = self.account.as_ref().filter(|_| is_new) {
            self.say(format!("Signed in as {}", account.login), cx);
        }
    }

    pub(super) fn hear_not_signed_in(&mut self, problem: String, cx: &mut Context<Self>) {
        self.account = None;
        match &mut self.page {
            Some(Page::SignIn(state)) => *state = SignIn::Failed(problem.into()),
            _ => self.say(format!("Signed out: {problem}"), cx),
        }
        cx.notify();
    }

    pub(super) fn sign_in_page(&self, state: &SignIn, look: &Look, cx: &mut Context<Self>) -> Div {
        let line = |text: &'static str| div().text_color(look.dim).child(text);
        let button = |key: &'static str, text: &'static str| {
            div()
                .id(key)
                .px_3()
                .py_1()
                .border_1()
                .border_color(look.line)
                .cursor_pointer()
                .hover(|button| button.bg(look.picked))
                .child(text)
                .on_click(cx.listener(move |app, _, window, cx| app.press_on_sign_in(key, window, cx)))
        };
        let title = div().font(look.name_font.clone()).text_size(look.size * 1.4).pb_2().child("Sign in to Twitch");
        let page = self.page(look).w(px(560.0)).gap_2().child(title);
        let page = match state {
            SignIn::NeedsClient => page
                .child("Twitch wants to know which app asks. This app has no public registration yet, so it needs one of yours.")
                .child(line("1. Open Twitch's page for developers. Any name will do, and http://localhost as the address."))
                .child(line("2. Choose the client type Public, then copy the client ID."))
                .child(line("3. Paste it here. It is no secret."))
                .child(div().pt_2().flex().gap_2().child(button("o", "o  Open Twitch")).child(button("Enter", "Enter  Paste the client ID"))),
            SignIn::Asking => page.child("Asking Twitch for a code …"),
            SignIn::Waiting(code) => {
                let left = code.until.saturating_duration_since(Instant::now()).as_secs_f64();
                let letters = div()
                    .py_3()
                    .text_size(look.size * 2.6)
                    .line_height(look.line_height * 2.6)
                    .font(look.name_font.clone())
                    .child(code.letters.clone());
                page.child("Confirm this code on Twitch. On a phone, go to twitch.tv/activate and type it.")
                    .child(letters)
                    .child(line("The code opens your account to this app, so never type one that somebody else gave you."))
                    .child(button("Enter", "Enter  Open Twitch with the code"))
                    .child(div().text_color(look.dim).child(format!("Waiting for you. The code lasts another {}.", duration(left))))
            }
            SignIn::Failed(problem) => page
                .child(div().text_color(look.alert).child(problem.clone()))
                .child(div().flex().gap_2().child(button("Enter", "Enter  Try again")).child(button("c", "c  Another client ID"))),
        };
        page.child(div().pt_3().child("The app can then"))
            .child(line("read chat, write as you, and see who you follow and which emotes you own."))
            .child(div().pt_1().child("It cannot"))
            .child(line("see your password or mail address, or follow a channel for you."))
            .child(
                div()
                    .pt_2()
                    .text_color(look.faint)
                    .child("Escape stays signed out. Watching, reading, rewinding and recording work without."),
            )
    }
}
