//! Other versions of the app, and the card that says so.

use std::time::Duration;

use gpui::{AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString, Styled, Task, div, px};
use semver::Version;

use super::App;
use super::elements::{key, name};
use crate::keys::Command;
use crate::program::{RUNNING, version_of};
use crate::theme::Theme;

/// Time between two looks at the program on the disk.
const LOOK_INTERVAL: Duration = Duration::from_secs(60);

/// What the app knows about other versions of itself.
pub(super) struct Updates {
    /// The version that the next start runs.
    installed: Version,
    /// Whether the card waits for an answer.
    is_shown: bool,
}

impl Updates {
    /// Nothing is known yet.
    pub fn new() -> Self {
        Self { installed: RUNNING.clone(), is_shown: false }
    }

    /// The version that a restart brings, if it is another one.
    pub fn waiting(&self) -> Option<&Version> {
        Some(&self.installed).filter(|installed| **installed != *RUNNING)
    }

    /// What there is to say, in a few words.
    pub fn title(&self) -> Option<SharedString> {
        self.waiting().map(|version| format!("Version {version} is ready").into())
    }
}

impl App {
    /// Notices other versions from now on.
    pub fn follow_updates(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |app, cx| {
            loop {
                cx.background_executor().timer(LOOK_INTERVAL).await;
                if app.update(cx, |app, cx| app.look_at_program(cx).detach()).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// Finds out whether the next start runs another version. Anybody can have put it there, such as a package manager.
    pub fn look_at_program(&mut self, cx: &mut Context<Self>) -> Task<()> {
        let Some(successor) = self.program.successor() else { return Task::ready(()) };
        cx.spawn(async move |app, cx| {
            let path = successor.path().to_owned();
            let version = cx.background_executor().spawn(async move { version_of(&path) }).await;
            let _ = app.update(cx, |app, cx| match version {
                Ok(version) => {
                    app.program = successor;
                    app.hear_installed(version, cx);
                }
                Err(error) => log::info!("which version is installed: {error:#}"),
            });
        })
    }

    fn hear_installed(&mut self, version: Version, cx: &mut Context<Self>) {
        if version != self.updates.installed {
            log::info!("version {version} is installed");
            self.updates.installed = version;
            self.updates.is_shown = self.updates.waiting().is_some();
            cx.notify();
        }
    }

    /// Lets the version that is installed now take over, if it is another one and nothing would be lost. Returns
    /// whether it does, and then goes to these channels.
    pub fn give_way(&mut self, channels: &[String], cx: &mut Context<Self>) -> bool {
        if self.has_window || self.updates.waiting().is_none() {
            return false;
        }
        let restarted = self.restart(channels, cx);
        if let Err(problem) = &restarted {
            log::info!("this version goes on: {problem}");
        }
        restarted.is_ok()
    }

    /// Whether the card about another version shows.
    pub(super) fn shows_update(&self) -> bool {
        let is_covered = self.shown_alert.is_some() || self.recorded_lately.is_some();
        self.updates.is_shown && !is_covered && !self.is_fullscreen && !self.shows_page()
    }

    /// Takes the card away until there is something new.
    pub(super) fn put_update_off(&mut self) {
        self.updates.is_shown = false;
    }

    /// Says that there is another version, and what can be done about it.
    pub(super) fn update_card(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let title = self.updates.title().filter(|_| self.shows_update())?;
        let way = |does: Command, text: &'static str, cx: &mut Context<Self>| {
            let way = div().flex().flex_none().items_center().gap(theme.scaled(7.0)).rounded(theme.radius);
            let way = way.px(theme.scaled(7.0)).py(px(3.0)).child(key(self.key_of(&does), theme)).child(text);
            let way = self.button(text, way, does, cx).hover(|way| way.bg(theme.over_text.opacity(0.15)));
            way.debug_selector(move || format!("way {text}"))
        };
        let ways = div().flex().flex_wrap().ml(-theme.scaled(7.0)).mt(theme.scaled(6.0)).gap_x(theme.scaled(8.0));
        let ways = ways.child(way(Command::Restart, "Restart", cx)).child(way(Command::Normal, "Later", cx));
        let card = div()
            .debug_selector(|| "update".to_owned())
            .occlude()
            .px(theme.scaled(16.0))
            .py(theme.scaled(14.0))
            .bg(theme.over)
            .text_color(theme.over_text)
            .text_size(theme.size)
            .line_height(theme.line_height)
            .border_l(px(3.0))
            .border_color(theme.alert);
        Some(card.child(name(title, theme).truncate()).child(ways).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, size};

    use super::*;
    use crate::app::trial::Trial;
    use crate::program::{Program, put_script};

    /// An app that follows a program in its folder.
    fn start(channels: &[&str], cx: &mut TestAppContext) -> Trial {
        let mut trial = Trial::start("", channels, cx);
        let file = trial.folder.join("kibitz");
        put_script(&file, "exit 1");
        trial.app(|app, _, cx| {
            app.program = Program::at(file);
            app.follow_updates(cx);
        });
        trial
    }

    impl Trial {
        /// Installs another version, and waits until the app has noticed.
        fn install(&mut self, version: &str) {
            put_script(&self.folder.join("kibitz"), &format!("echo kibitz {version}"));
            self.pass(LOOK_INTERVAL);
        }

        fn shows(&mut self, part: &'static str) -> bool {
            self.cx.debug_bounds(part).is_some()
        }
    }

    #[gpui::test]
    fn another_version_on_the_disk_is_offered_once(cx: &mut TestAppContext) {
        let mut trial = start(&["ferry"], cx);
        trial.install(env!("CARGO_PKG_VERSION"));
        assert!(!trial.shows("update") && !trial.shows("restart"), "the same version again is no news");

        trial.install("9.0.0");
        assert!(trial.shows("update") && trial.shows("restart"));
        trial.press("Escape");
        trial.pass(LOOK_INTERVAL);
        assert!(!trial.shows("update") && trial.shows("restart"), "the icon stays");

        trial.install("9.1.0");
        assert!(trial.shows("update"));
        let mut restart = trial.cx.expect_restart();
        trial.app(|app, window, cx| app.do_now(Command::Restart, window, cx));
        let (path, _) = restart.try_recv().expect("an app").expect("a restart");
        assert_eq!(path, Some(trial.folder.join("kibitz")));
    }

    #[gpui::test]
    fn a_broken_program_is_asked_again(cx: &mut TestAppContext) {
        let mut trial = start(&["ferry"], cx);
        let file = trial.folder.join("kibitz");
        put_script(&file, "exit 1");
        trial.pass(LOOK_INTERVAL);
        assert!(!trial.shows("update"));
        // The same file, which was not whole yet.
        std::fs::write(&file, "#!/bin/sh\necho kibitz 9.0.0\n").expect("a file");
        trial.pass(LOOK_INTERVAL);
        assert!(trial.shows("update"));
    }

    #[gpui::test]
    fn the_card_waits_behind_everything_else(cx: &mut TestAppContext) {
        let mut trial = start(&["ferry"], cx);
        trial.install("9.0.0");
        for (open, close) in [("f", "f"), ("Space ,", "Escape"), ("R", "R")] {
            trial.press(open);
            trial.pass(Duration::from_millis(20));
            assert!(!trial.shows("update"), "after {open}");
            trial.press(close);
            trial.app(|app, _, cx| {
                (app.recorded_lately, app.shown_alert) = (None, None);
                cx.notify();
            });
            trial.pass(Duration::from_millis(20));
            assert!(trial.shows("update"), "after {open} {close}");
        }
        for key in ["f", "Escape"] {
            trial.press(key);
            trial.pass(Duration::from_millis(20));
        }
        assert!(trial.app(|app, _, _| !app.is_fullscreen));
        assert!(trial.shows("update"), "Escape has left the full screen, and the card was not there");
    }

    #[gpui::test]
    fn the_card_fits_into_every_window(cx: &mut TestAppContext) {
        for channels in [&["ferry", "wwwwwwwwwwwwwwwwwwwwwwwww"][..], &[]] {
            let mut trial = start(channels, cx);
            trial.install("100.200.300-dev.12345678901234567");
            for width in [1280.0, 700.0, 400.0, 320.0] {
                trial.cx.simulate_resize(size(px(width), px(700.0)));
                trial.pass(Duration::from_millis(20));
                let card = trial.cx.debug_bounds("update").expect("a card");
                assert!(card.left() >= px(0.0) && card.right() <= px(width), "{card:?} in {width}");
                for way in ["way Restart", "way Later"] {
                    let way = trial.cx.debug_bounds(way).expect("a way");
                    let is_inside = way.left() >= card.left() && way.right() <= card.right();
                    assert!(is_inside && way.bottom() <= card.bottom(), "{way:?} in {card:?} in {width}");
                }
            }
        }
    }

    #[gpui::test]
    async fn a_closed_window_opens_in_the_installed_version(cx: &mut TestAppContext) {
        let mut trial = start(&["ferry"], cx);
        put_script(&trial.folder.join("kibitz"), "echo kibitz 9.0.0");
        let app = trial.app(|app, _, cx| {
            app.detach(cx);
            cx.entity()
        });
        let mut restart = trial.cx.expect_restart();
        let mut window = None;
        let channels = ["tide".to_owned()];
        crate::open(&channels, &app, &mut window, &mut trial.cx.to_async()).await.expect("an app");
        let (_, arguments) = restart.try_recv().expect("an app").expect("a restart");
        assert!(window.is_none() && arguments.ends_with(&["--".into(), "tide".into()]), "{arguments:?}");

        // A recording goes on, and its version shows the window.
        let mut restart = trial.cx.expect_restart();
        trial.app(|app, _, cx| app.record("ferry", cx).expect("a recording"));
        crate::open(&channels, &app, &mut window, &mut trial.cx.to_async()).await.expect("a window");
        assert!(window.is_some() && matches!(restart.try_recv(), Ok(None)));
    }
}
