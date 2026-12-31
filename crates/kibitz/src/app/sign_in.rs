//! The page for signing in, and what changes once the viewer has.

use std::time::Instant;

use gpui::{
    ClipboardItem, Context, Div, FontWeight, InteractiveElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, relative,
};
use twitch::chat::ChatAuth;
use twitch::helix::Token;

use super::elements::{action, heading, over_window, raised};
use super::{App, Page};
use crate::account::Code;
use crate::icons::Icon;
use crate::info::duration;
use crate::settings::CLIENT;
use crate::theme::Theme;

/// Where signing in is.
pub enum SignIn {
    /// This build has no number under which Twitch knows it.
    NoClient,
    /// The code is on its way.
    Asking,
    /// Twitch waits for the viewer.
    Waiting {
        /// What the viewer types there.
        code: Code,
        /// Whether the clipboard has it.
        is_copied: bool,
    },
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
                self.say("Token deleted", cx);
            }
            _ if is_token => {
                self.chat.keep_website_token(Some(token.to_owned()));
                self.say("Token saved", cx);
            }
            _ => return self.say("Not a website token", cx),
        }
        self.memory.now.has_website_token = !token.is_empty();
        self.follow_delay();
    }

    pub(super) fn start_to_sign_in(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let client = self.setup.settings.text(&CLIENT);
        self.page = Some(Page::SignIn(if client.is_empty() {
            SignIn::NoClient
        } else {
            self.chat.ask_for_code(&client);
            SignIn::Asking
        }));
        cx.notify();
    }

    /// Reads a key while the page for signing in is open.
    pub(super) fn press_on_sign_in(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Page::SignIn(state)) = &mut self.page else { return };
        match (key, state) {
            ("Enter", SignIn::Waiting { code, .. }) => cx.open_url(&code.address),
            ("y" | "c" | "Ctrl-c" | "Cmd-c", SignIn::Waiting { code, is_copied }) => {
                cx.write_to_clipboard(ClipboardItem::new_string(code.letters.to_string()));
                *is_copied = true;
                cx.notify();
            }
            ("Enter", SignIn::Failed(_)) => self.start_to_sign_in(window, cx),
            _ => {}
        }
    }

    pub(super) fn hear_code(&mut self, code: Code, cx: &mut Context<Self>) {
        if let Some(Page::SignIn(state)) = &mut self.page {
            *state = SignIn::Waiting { code, is_copied: false };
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
        self.followed.clear();
        match &mut self.page {
            Some(Page::SignIn(state)) => *state = SignIn::Failed(in_short(&problem).into()),
            _ => self.say(format!("Signed out: {}", in_short(&problem)), cx),
        }
        cx.notify();
    }

    pub(super) fn sign_in_box(&self, state: &SignIn, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let close = Self::close_page_button(theme, cx);
        let button = |text: &'static str| {
            div()
                .id("sign-in-enter")
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .py(theme.scaled(9.0))
                .rounded(theme.radius)
                .bg(theme.current)
                .text_color(theme.on_current)
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .hover(|button| button.opacity(0.85))
                .child(text)
                .on_click(cx.listener(|app, _, window, cx| app.press_on_sign_in("Enter", window, cx)))
        };
        let code = |letters: SharedString| {
            div()
                .py(theme.scaled(16.0))
                .flex()
                .justify_center()
                .font(theme.code_font.clone())
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(theme.scaled(58.0))
                .line_height(theme.scaled(64.0))
                .bg(theme.picked)
                .rounded(theme.radius)
                .child(letters)
        };
        let page =
            raised(theme).w(theme.scaled(640.0)).max_w(relative(0.92)).px(theme.scaled(30.0)).py(theme.scaled(26.0));
        let page = page.flex().flex_col().gap(theme.scaled(15.0));
        let head = div().flex().items_center().justify_between().child(heading("Sign in to Twitch", 22.0, theme));
        let page = page.child(head.child(close));
        let page = match state {
            SignIn::NoClient => page.child(div().text_color(theme.dim).child("This build has no client ID.")),
            SignIn::Asking => page.child(code("····  ····".into()).text_color(theme.faint)),
            SignIn::Waiting { code: shown, is_copied } => {
                let left = shown.until.saturating_duration_since(Instant::now()).as_secs_f64();
                let left = div().text_color(theme.dim).child(duration(left));
                let copy = cx.listener(|app, _, window, cx| app.press_on_sign_in("y", window, cx));
                let (sign, does) = if *is_copied { (Icon::Save, "Copied") } else { (Icon::Copy, "Copy") };
                let letters = code(shown.letters.clone()).id("sign-in-code").cursor_pointer().on_click(copy);
                let copy = cx.listener(|app, _, window, cx| app.press_on_sign_in("y", window, cx));
                let copy = action(sign, "y", does, theme).text_color(theme.dim).on_click(copy);
                let row = div().flex().items_center().gap(theme.scaled(16.0));
                page.child(letters).child(row.child(button("Open Twitch")).child(copy).child(left))
            }
            SignIn::Failed(problem) => page
                .child(div().text_color(theme.alert).child(problem.clone()))
                .child(div().flex().child(button("Try again"))),
        };
        let page = page.on_mouse_down_out(cx.listener(|app, _, _, cx| app.close_page(cx)));
        over_window().flex().items_center().justify_center().child(page)
    }
}

/// The part that a viewer needs: what Twitch says, or why there is no connection. Otherwise the whole text.
fn in_short(problem: &str) -> String {
    if problem.contains("error sending request") {
        let reason = problem.rsplit(": ").next().unwrap_or_default();
        return format!("No connection: {}", reason.split(" (os error").next().unwrap_or_default());
    }
    let answer = problem.find('{').and_then(|start| serde_json::from_str::<serde_json::Value>(&problem[start..]).ok());
    let message = answer.as_ref().and_then(|answer| answer["message"].as_str());
    message.map_or_else(|| problem.to_owned(), |message| format!("Twitch: {message}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_for_programs_is_shortened() {
        let problem = r#"device authorization failed: {"status":400,"message":"invalid client"}"#;
        assert_eq!(in_short(problem), "Twitch: invalid client");
        assert_eq!(in_short("no connection"), "no connection");
        let problem = "error sending request for url (https://id.twitch.tv/oauth2/device): client error (Connect): \
                       tcp connect error: Network is unreachable (os error 101)";
        assert_eq!(in_short(problem), "No connection: Network is unreachable");
    }
}
