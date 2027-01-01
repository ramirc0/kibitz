//! Other versions of the app, and the card that says so.

use std::time::Duration;

use anyhow::{Context as _, Result};
use chrono::{TimeDelta, Utc};
use futures::StreamExt;
use futures::channel::mpsc;
use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Task, Window, div, px,
};
use semver::Version;

use super::elements::{bar, card_over, choice, key, name};
use super::labels::{Target, clickable};
use super::{App, rules};
use crate::icons::{Icon, icon};
use crate::keys::Command;
use crate::place::Place;
use crate::program::{RUNNING, version_of};
use crate::settings::{EVERY_CHANGE, LOOK_FOR_UPDATES, UPDATE_CHANNEL, UPDATE_ITSELF};
use crate::theme::Theme;
use crate::updates::{RELEASES, Release, newest, page_of, releases};

/// Time between two looks at the program on the disk, and at whether GitHub is to be asked.
const LOOK_INTERVAL: Duration = Duration::from_secs(60);

/// Time until GitHub is asked again.
const USUAL_PAUSE: TimeDelta = TimeDelta::days(1);

/// Time until GitHub is asked again if something broke off.
const SHORT_PAUSE: TimeDelta = TimeDelta::hours(1);

/// What leads to the page about a version.
const NEWS: &str = "What's new";

/// What the app knows about other versions of itself.
pub(super) struct Updates {
    /// The version that the next start runs.
    installed: Version,
    /// What is out, once GitHub has answered.
    out: Option<Vec<Release>>,
    /// Whether the answer of GitHub is on its way.
    is_looking: bool,
    /// What the app replaces when it installs another version. A copy from a package manager has none.
    place: Option<Place>,
    /// The version that is being installed, and the share of it that has arrived.
    arriving: Option<(Version, f32)>,
    /// Why nothing came of the last attempt.
    problem: Option<SharedString>,
    /// Whether the card waits for an answer.
    is_shown: bool,
    /// Where the versions are listed.
    address: String,
}

/// What is next until the newest version runs.
#[derive(Debug, PartialEq)]
pub(super) enum Step {
    /// To ask which one that is.
    Look,
    /// To read about it. Somebody else has to install it.
    Read(Version),
    /// To install it.
    Install(Version),
    /// To wait until it is installed. This share has arrived.
    Wait(Version, f32),
    /// To start it.
    Restart(Version),
}

impl Updates {
    /// Nothing is known yet.
    pub fn new() -> Self {
        Self {
            installed: RUNNING.clone(),
            out: None,
            is_looking: false,
            place: None,
            arriving: None,
            problem: None,
            is_shown: false,
            address: RELEASES.to_owned(),
        }
    }
}

impl Step {
    /// What there is to say, in a few words.
    pub fn title(&self) -> Option<SharedString> {
        match self {
            Self::Look => None,
            Self::Read(version) | Self::Install(version) => Some(format!("Version {version} is out").into()),
            Self::Wait(version, _) => Some(format!("Installing version {version}").into()),
            Self::Restart(version) => Some(format!("Version {version} is ready").into()),
        }
    }
}

impl App {
    /// Whether the app can install another version by itself.
    pub(super) fn can_update_itself(&self) -> bool {
        self.updates.place.is_some()
    }

    /// Notices other versions from now on.
    pub fn follow_updates(&mut self, cx: &mut Context<Self>) {
        // Only the releases have FFmpeg inside. Whoever built another copy can do that again.
        self.updates.place = if cfg!(feature = "static-ffmpeg") { Place::of(self.program.path()) } else { None };
        if let Some(place) = self.updates.place.clone() {
            cx.background_executor().spawn(async move { place.tidy() }).detach();
        }
        if self.setup.settings.text(&LOOK_FOR_UPDATES) == "on startup" {
            self.memory.now.next_look = None;
        }
        cx.spawn(async move |app, cx| {
            loop {
                cx.background_executor().timer(LOOK_INTERVAL).await;
                let look = |app: &mut Self, cx: &mut Context<Self>| {
                    app.look_at_program(cx).detach();
                    app.look_if_due(cx);
                };
                if app.update(cx, look).is_err() {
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
            self.updates.is_shown = self.next_update_step() != Step::Look;
            cx.notify();
        }
    }

    /// Asks GitHub for versions if it is time for that.
    fn look_if_due(&mut self, cx: &mut Context<Self>) {
        let now = Utc::now();
        // A clock that was wrong can have left a time far ahead.
        if self.memory.now.next_look.is_some_and(|next| next > now && next <= now + USUAL_PAUSE) {
            return;
        }
        // Only a window follows the files of the viewer.
        if !self.has_window {
            self.setup.reload();
        }
        let is_wanted = match &*self.setup.settings.text(&LOOK_FOR_UPDATES) {
            "never" => false,
            "on startup" => self.updates.out.is_none(),
            _ => true,
        };
        if is_wanted {
            self.look_for_versions(false, cx);
        }
    }

    /// Asks GitHub which versions are out. Whoever asked by hand hears the answer in any case.
    fn look_for_versions(&mut self, is_by_hand: bool, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.updates.is_looking, true) {
            return;
        }
        let address = self.updates.address.clone();
        cx.spawn(async move |app, cx| {
            let out = cx.background_executor().spawn(async move { releases(&address) }).await;
            let _ = app.update(cx, |app, cx| app.hear_releases(out, is_by_hand, cx));
        })
        .detach();
        cx.notify();
    }

    fn hear_releases(&mut self, out: Result<Vec<Release>>, is_by_hand: bool, cx: &mut Context<Self>) {
        let pause = if out.is_ok() { USUAL_PAUSE } else { SHORT_PAUSE };
        self.memory.now.next_look = Some(Utc::now() + pause);
        self.updates.is_looking = false;
        cx.notify();
        let before = self.next_update_step();
        match out {
            Ok(out) => (self.updates.out, self.updates.problem) = (Some(out), None),
            Err(error) => {
                log::warn!("no new versions: {error:#}");
                let problem = SharedString::from(error.to_string());
                self.updates.problem = Some(problem.clone());
                if is_by_hand {
                    self.refuse(problem, cx);
                }
                return;
            }
        }
        let is_missing = self.newest_release().is_some_and(|newest| newest.version > *self.newest_here());
        if is_missing && self.setup.settings.is_on(&UPDATE_ITSELF) && self.install_newest(cx) {
            self.updates.is_shown |= is_by_hand;
            return;
        }
        let step = self.next_update_step();
        let is_other = step != before;
        match step {
            Step::Look if is_by_hand => self.say_it_is_the_newest(cx),
            Step::Read(version) | Step::Install(version) => {
                let is_news = is_other && self.memory.now.put_off != Some(version);
                self.updates.is_shown |= is_news || is_by_hand;
            }
            _ => {}
        }
    }

    fn say_it_is_the_newest(&mut self, cx: &mut Context<Self>) {
        self.say(format!("Version {} is the newest", *RUNNING), cx);
    }

    fn takes_every_change(&self) -> bool {
        self.setup.settings.text(&UPDATE_CHANNEL) == EVERY_CHANGE
    }

    /// The newest version on the channel that the viewer follows.
    fn newest_release(&self) -> Option<&Release> {
        newest(self.updates.out.as_deref()?, self.takes_every_change())
    }

    /// The newest version on this computer.
    fn newest_here(&self) -> &Version {
        (&self.updates.installed).max(&RUNNING)
    }

    /// What is next until the newest version runs.
    pub(super) fn next_update_step(&self) -> Step {
        let Updates { installed, arriving, .. } = &self.updates;
        if let Some((version, share)) = arriving {
            return Step::Wait(version.clone(), *share);
        }
        if *installed != *RUNNING {
            return Step::Restart(installed.clone());
        }
        match self.newest_release() {
            Some(Release { version, package, .. }) if *version > *RUNNING => match package {
                Some(_) if self.can_update_itself() => Step::Install(version.clone()),
                _ => Step::Read(version.clone()),
            },
            _ => Step::Look,
        }
    }

    /// Puts the newest version in the place of this one. Returns whether that begins.
    fn install_newest(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(version) = self.newest_release().filter(|newest| newest.package.is_some()) else { return false };
        let version = version.version.clone();
        let Some(place) = self.updates.place.clone().filter(|_| self.updates.arriving.is_none()) else {
            return false;
        };
        (self.updates.arriving, self.updates.problem) = (Some((version, 0.0)), None);
        // If the app quits before the end, it asks again soon.
        self.memory.now.next_look = Some(Utc::now() + SHORT_PAUSE);
        let (address, takes_every_change) = (self.updates.address.clone(), self.takes_every_change());
        let (newest_here, floor) = (self.newest_here().clone(), rules(&self.setup.settings).floor);
        let (sender, mut shares) = mpsc::unbounded();
        let installing = cx.background_executor().spawn(async move {
            // What was out at the last look can be gone by now, because another version has replaced it.
            let out = releases(&address)?;
            if let Some(release) = newest(&out, takes_every_change).filter(|newest| newest.version > newest_here) {
                let package = release.package.as_ref();
                let package = package.with_context(|| format!("Version {} has no package", release.version))?;
                place.install(package, &release.version, floor, |share| {
                    let _ = sender.unbounded_send(share);
                })?;
            }
            Ok(out)
        });
        cx.spawn(async move |app, cx| {
            while let Some(share) = shares.next().await {
                let _ = app.update(cx, |app, cx| {
                    app.updates.arriving.iter_mut().for_each(|(_, arrived)| *arrived = share);
                    cx.notify();
                });
            }
            let installed = installing.await;
            if let Ok(look) = app.update(cx, |app, cx| app.look_at_program(cx)) {
                look.await;
            }
            let _ = app.update(cx, |app, cx| app.end_installation(installed, cx));
        })
        .detach();
        cx.notify();
        true
    }

    /// Goes on with what was out when the installation began.
    fn end_installation(&mut self, out: Result<Vec<Release>>, cx: &mut Context<Self>) {
        self.updates.arriving = None;
        self.memory.now.next_look = Some(Utc::now() + USUAL_PAUSE);
        match out {
            Ok(out) => {
                self.updates.out = Some(out);
                if self.next_update_step() == Step::Look {
                    self.say_it_is_the_newest(cx);
                }
            }
            Err(error) => {
                log::warn!("not updated: {error:#}");
                self.updates.problem = Some(error.to_string().into());
                self.updates.is_shown = true;
            }
        }
        cx.notify();
    }

    /// Does what is next until the newest version runs.
    pub(super) fn go_on_with_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.next_update_step() {
            Step::Look => self.look_for_versions(true, cx),
            Step::Read(version) => {
                cx.open_url(&page_of(&version));
                self.put_update_off();
            }
            Step::Install(_) => {
                self.install_newest(cx);
            }
            Step::Wait(version, share) => {
                self.say(format!("Installing version {version}, {:.0}%", share * 100.0), cx);
            }
            Step::Restart(_) => self.do_now(Command::Restart, window, cx),
        }
    }

    /// Lets the version that is installed now take over, if it is another one and nothing would be lost. Returns
    /// whether it does, and then goes to these channels.
    pub fn give_way(&mut self, channels: &[String], cx: &mut Context<Self>) -> bool {
        if self.has_window || !matches!(self.next_update_step(), Step::Restart(_)) {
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
        if let Step::Read(version) | Step::Install(version) = self.next_update_step() {
            self.memory.now.put_off = Some(version);
        }
    }

    /// Says that there is another version, and what can be done about it.
    pub(super) fn update_card(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let step = self.next_update_step();
        let title = step.title().filter(|_| self.shows_update())?;
        let part = |sign: AnyElement, text: &'static str| {
            let part = div().flex().flex_none().items_center().gap(theme.scaled(7.0)).rounded(theme.radius);
            let part = part.px(theme.scaled(7.0)).py(px(3.0)).child(sign).child(text);
            part.hover(|part| part.bg(theme.over_text.opacity(0.15)))
        };
        let way = |does: Command, text: &'static str, cx: &mut Context<Self>| {
            let part = part(key(self.key_of(&does), theme).into_any_element(), text);
            self.button(text, part, does, cx).debug_selector(move || format!("way {text}"))
        };
        let news = |version: &Version| {
            self.news(version, part(icon(Icon::Browser, theme.scaled(14.0)).into_any_element(), NEWS))
        };
        let ways = div().flex().flex_wrap().ml(-theme.scaled(7.0)).mt(theme.scaled(6.0)).gap_x(theme.scaled(8.0));
        let later = |ways: Div, cx: &mut Context<Self>| ways.child(way(Command::Normal, "Later", cx));
        let ways = match &step {
            Step::Look => return None,
            Step::Read(_) => later(ways.child(way(Command::Update, NEWS, cx)), cx),
            Step::Install(version) => later(ways.child(way(Command::Update, "Install", cx)).child(news(version)), cx),
            Step::Wait(_, share) => {
                div().w(theme.scaled(220.0)).max_w_full().mt(theme.scaled(12.0)).child(bar(*share, theme))
            }
            Step::Restart(version) => later(ways.child(way(Command::Restart, "Restart", cx)).child(news(version)), cx),
        };
        let problem = self.updates.problem.clone().filter(|_| matches!(step, Step::Install(_)));
        let problem = problem.map(|problem| div().text_color(theme.over_dim).child(problem));
        let card = card_over(theme)
            .debug_selector(|| "card".to_owned())
            .occlude()
            .px(theme.scaled(16.0))
            .py(theme.scaled(14.0))
            .border_l(px(3.0))
            .border_color(theme.alert);
        Some(card.child(name(title, theme).truncate()).children(problem).child(ways).into_any_element())
    }

    /// Lets this part open the page about a version.
    fn news(&self, version: &Version, part: Div) -> Stateful<Div> {
        let page = page_of(version);
        part.relative()
            .child(clickable(&self.areas.clickable, Target::Link(page.clone())))
            .id(NEWS)
            .debug_selector(|| format!("way {NEWS}"))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                cx.open_url(&page);
            })
    }

    /// What the settings say below the version that runs.
    pub(super) fn update_notes(&self) -> Vec<SharedString> {
        let notes: Vec<_> = self.next_update_step().title().into_iter().chain(self.updates.problem.clone()).collect();
        let is_newest = notes.is_empty() && self.updates.out.is_some();
        if is_newest { vec!["Up to date".into()] } else { notes }
    }

    /// What the settings offer beside the version that runs.
    pub(super) fn update_control(&self, theme: &Theme) -> Div {
        let (version, next): (Version, Option<SharedString>) = match self.next_update_step() {
            Step::Look if self.updates.is_looking => (RUNNING.clone(), Some("Checking".into())),
            Step::Look => (RUNNING.clone(), Some("Check now".into())),
            Step::Read(version) => (version, None),
            Step::Install(version) => (version, Some("Install".into())),
            Step::Wait(version, share) => (version, Some(format!("{:.0}%", share * 100.0).into())),
            Step::Restart(version) => (version, Some("Restart".into())),
        };
        let news = self.news(&version, choice(NEWS, next.is_none(), theme));
        let control = div().flex().flex_wrap().items_center().justify_end().gap(theme.scaled(4.0)).child(news);
        control.children(next.map(|next| choice(next, true, theme)))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, size};

    use super::*;
    use crate::app::trial::Trial;
    use crate::place::pack;
    use crate::program::{Program, put_script};
    use crate::settings::PAGES;
    use crate::updates::{Package, serve_packages, serve_releases};

    /// An app that follows a program in its folder.
    fn start(channels: &[&str], cx: &mut TestAppContext) -> Trial {
        let mut trial = Trial::start("recording.min-free 5", channels, cx);
        let file = trial.program();
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("a folder");
        put_script(&file, "exit 1");
        trial.app(|app, _, cx| {
            app.program = Program::at(file);
            app.follow_updates(cx);
        });
        trial
    }

    /// Like [`start`]. GitHub has version 9.0.0 with this script as its program, and the app may install it.
    fn start_with_package(script: &str, cx: &mut TestAppContext) -> Trial {
        let mut trial = start(&["ferry"], cx);
        trial.app(|app, _, _| {
            app.updates.place = Place::of(app.program.path());
            app.updates.address = serve_packages(&[("9.0.0", Some(pack("9.0.0", script)))]);
        });
        trial
    }

    impl Trial {
        /// The program that the app follows. It is in a bundle, as on a Mac.
        fn program(&self) -> std::path::PathBuf {
            self.folder.join("Kibitz.app/Contents/MacOS/kibitz")
        }

        /// Installs another version, and waits until the app has noticed.
        fn install(&mut self, version: &str) {
            put_script(&self.program(), &format!("echo kibitz {version}"));
            self.pass(LOOK_INTERVAL);
        }

        /// Lets GitHub list these versions from now on.
        fn release(&mut self, versions: &[&str]) {
            self.app(|app, _, _| app.updates.address = serve_releases(versions));
        }

        /// Does this command, and returns what the app says then.
        fn hear(&mut self, command: Command) -> Option<String> {
            self.app(|app, window, cx| {
                app.note = None;
                app.do_now(command, window, cx);
            });
            self.app(|app, _, _| app.note.as_ref().map(|(note, _)| note.to_string()))
        }

        fn shows(&mut self, part: &'static str) -> bool {
            self.cx.debug_bounds(part).is_some()
        }
    }

    #[gpui::test]
    fn another_version_on_the_disk_is_offered_once(cx: &mut TestAppContext) {
        let mut trial = start(&["ferry"], cx);
        trial.install(env!("CARGO_PKG_VERSION"));
        assert!(!trial.shows("card") && !trial.shows("update"), "the same version again is no news");

        trial.install("9.0.0");
        assert!(trial.shows("card") && trial.shows("update"));
        trial.press("Escape");
        trial.pass(LOOK_INTERVAL);
        assert!(!trial.shows("card") && trial.shows("update"), "the icon stays");

        trial.install("9.1.0");
        assert!(trial.shows("card"));
        let mut restart = trial.cx.expect_restart();
        trial.app(|app, window, cx| app.do_now(Command::Restart, window, cx));
        let (path, _) = restart.try_recv().expect("an app").expect("a restart");
        assert_eq!(path, Some(trial.app(|app, _, _| app.program.to_open())));
    }

    #[gpui::test]
    fn a_broken_program_is_asked_again(cx: &mut TestAppContext) {
        let mut trial = start(&["ferry"], cx);
        let file = trial.program();
        put_script(&file, "exit 1");
        trial.pass(LOOK_INTERVAL);
        assert!(!trial.shows("card"));
        // The same file, which was not whole yet.
        std::fs::write(&file, "#!/bin/sh\necho kibitz 9.0.0\n").expect("a file");
        trial.pass(LOOK_INTERVAL);
        assert!(trial.shows("card"));
    }

    #[gpui::test]
    fn the_app_installs_a_version_on_demand(cx: &mut TestAppContext) {
        let mut trial = start_with_package("echo kibitz 9.0.0", cx);
        trial.pass(LOOK_INTERVAL);
        assert_eq!(trial.app(|app, _, _| app.next_update_step()), Step::Install(Version::new(9, 0, 0)));
        assert!(trial.shows("way Install") && !trial.shows("way Restart"));
        trial.hear(Command::Update);
        assert_eq!(trial.app(|app, _, _| app.next_update_step()), Step::Restart(Version::new(9, 0, 0)));
        assert!(!trial.shows("way Install") && trial.shows("way Restart"));
        let mut restart = trial.cx.expect_restart();
        trial.hear(Command::Update);
        assert!(matches!(restart.try_recv(), Ok(Some(_))));
    }

    #[gpui::test]
    fn the_app_installs_a_version_by_itself_if_it_may(cx: &mut TestAppContext) {
        let mut trial = start_with_package("echo kibitz 9.0.0", cx);
        trial.app(|app, window, cx| {
            app.choose(&UPDATE_ITSELF, Some(crate::settings::Value::Switch(true)), window, cx);
        });
        trial.pass(LOOK_INTERVAL);
        assert_eq!(trial.app(|app, _, _| app.next_update_step()), Step::Restart(Version::new(9, 0, 0)));
        assert!(trial.shows("way Restart"));

        // The next one takes its place, although nobody has started it.
        trial.app(|app, _, _| {
            app.updates.address = serve_packages(&[("9.1.0", Some(pack("9.1.0", "echo kibitz 9.1.0")))]);
            app.memory.now.next_look = None;
        });
        trial.pass(LOOK_INTERVAL);
        assert_eq!(trial.app(|app, _, _| app.next_update_step()), Step::Restart(Version::new(9, 1, 0)));
    }

    #[gpui::test]
    fn a_version_that_is_gone_is_no_obstacle(cx: &mut TestAppContext) {
        let mut trial = start_with_package("echo kibitz 9.0.0", cx);
        trial.pass(LOOK_INTERVAL);
        assert_eq!(trial.app(|app, _, _| app.next_update_step()), Step::Install(Version::new(9, 0, 0)));
        trial.app(|app, _, _| {
            app.updates.address = serve_packages(&[("9.0.1", Some(pack("9.0.1", "echo kibitz 9.0.1")))]);
        });
        trial.hear(Command::Update);
        assert_eq!(trial.app(|app, _, _| app.next_update_step()), Step::Restart(Version::new(9, 0, 1)));
    }

    #[gpui::test]
    fn no_older_version_takes_the_place_of_this_one(cx: &mut TestAppContext) {
        let mut trial = start_with_package("echo kibitz 9.0.0", cx);
        trial.pass(LOOK_INTERVAL);
        assert!(trial.shows("way Install"));
        // That one had a flaw, so its release is gone.
        trial.app(|app, _, _| {
            app.updates.address = serve_packages(&[("0.1.0", Some(pack("0.1.0", "echo kibitz 0.1.0")))]);
        });
        let before = std::fs::read(trial.program()).expect("a program");
        assert_eq!(trial.hear(Command::Update), Some(format!("Version {} is the newest", *RUNNING)));
        assert_eq!(trial.app(|app, _, _| app.next_update_step()), Step::Look);
        assert_eq!(std::fs::read(trial.program()).expect("a program"), before);
        assert_eq!(trial.app(|app, _, _| app.update_notes()), ["Up to date"]);
        assert!(!trial.shows("card"));
    }

    #[gpui::test]
    fn the_settings_count_without_a_window_too(cx: &mut TestAppContext) {
        let mut trial = start(&["ferry"], cx);
        trial.release(&["9.0.0"]);
        let file = trial.folder.join("settings.kdl");
        let mut asks_after = |line: &str| {
            std::fs::write(&file, line).expect("a file");
            trial.app(|app, _, cx| {
                app.has_window = false;
                app.memory.now.next_look = None;
                app.look_if_due(cx);
                std::mem::take(&mut app.updates.is_looking)
            })
        };
        assert!(!asks_after("updates.check \"never\""));
        assert!(asks_after("updates.check \"daily\""));
    }

    #[gpui::test]
    fn the_card_says_why_a_version_is_not_installed(cx: &mut TestAppContext) {
        let mut trial = start_with_package("exit 1", cx);
        trial.hear(Command::Update);
        trial.press("Escape");
        trial.hear(Command::Update);
        let problem = "Version 9.0.0 does not run on this system";
        assert_eq!(trial.app(|app, _, _| app.update_notes()), ["Version 9.0.0 is out", problem]);
        assert!(trial.shows("way Install"), "the viewer can try again");
        trial.app(|app, _, _| app.updates.place = None);
        assert_eq!(trial.hear(Command::Update), None);
        assert!(trial.cx.opened_url().is_some(), "a managed copy only leads to the page");
    }

    #[gpui::test]
    fn the_card_waits_behind_everything_else(cx: &mut TestAppContext) {
        let mut trial = start(&["ferry"], cx);
        trial.install("9.0.0");
        for (open, close) in [("f", "f"), ("Space ,", "Escape"), ("R", "R")] {
            trial.press(open);
            trial.pass(Duration::from_millis(20));
            assert!(!trial.shows("card"), "after {open}");
            trial.press(close);
            trial.app(|app, _, cx| {
                (app.recorded_lately, app.shown_alert) = (None, None);
                cx.notify();
            });
            trial.pass(Duration::from_millis(20));
            assert!(trial.shows("card"), "after {open} {close}");
        }
        for key in ["f", "Escape"] {
            trial.press(key);
            trial.pass(Duration::from_millis(20));
        }
        assert!(trial.app(|app, _, _| !app.is_fullscreen));
        assert!(trial.shows("card"), "Escape has left the full screen, and the card was not there");
    }

    #[gpui::test]
    fn a_new_version_shows_once(cx: &mut TestAppContext) {
        let mut trial = start(&["ferry"], cx);
        trial.release(&["9.1.0-dev.3", "9.0.0", "0.1.0"]);
        trial.pass(LOOK_INTERVAL);
        assert!(trial.shows("card") && trial.shows("update"));
        assert_eq!(trial.app(|app, _, _| app.next_update_step()), Step::Read(Version::new(9, 0, 0)));
        trial.press("Escape");
        assert!(!trial.shows("card") && trial.shows("update"));

        let look_again = |trial: &mut Trial| {
            trial.app(|app, _, _| app.memory.now.next_look = None);
            trial.pass(LOOK_INTERVAL);
            trial.shows("card")
        };
        assert!(!look_again(&mut trial), "the same version");
        trial.app(|app, _, _| app.updates.out = None);
        assert!(!look_again(&mut trial), "the same version after another start");
        trial.release(&["9.0.1", "9.0.0"]);
        assert!(look_again(&mut trial));

        trial.hear(Command::Update);
        assert_eq!(trial.cx.opened_url().as_deref(), Some("https://github.com/ramirc0/kibitz/releases/tag/v9.0.1"));
        assert!(!trial.shows("card"), "the viewer has read about it");
    }

    #[gpui::test]
    fn whoever_asks_gets_an_answer(cx: &mut TestAppContext) {
        let mut trial = start(&["ferry"], cx);
        let running = RUNNING.to_string();
        assert_eq!(trial.hear(Command::Update).as_deref(), Some("GitHub does not answer"));
        assert_eq!(trial.app(|app, _, _| app.update_notes()), ["GitHub does not answer"]);
        trial.release(&[&running, "0.1.0"]);
        assert_eq!(trial.hear(Command::Update), Some(format!("Version {running} is the newest")));
        assert_eq!(trial.app(|app, _, _| app.update_notes()), ["Up to date"]);

        trial.release(&["9.0.0"]);
        trial.app(|app, _, _| app.memory.now.put_off = Some(Version::new(9, 0, 0)));
        assert_eq!(trial.hear(Command::Update), None);
        assert!(trial.shows("card"), "it was put off before, but now the viewer wants to know");
    }

    #[gpui::test]
    fn the_channel_decides_which_version_is_the_newest(cx: &mut TestAppContext) {
        let mut trial = start(&["ferry"], cx);
        trial.release(&["9.1.0-dev.10", "9.1.0-dev.9", "9.0.0"]);
        trial.hear(Command::Update);
        let mut newest_on = |channel: &'static str| {
            trial.app(|app, window, cx| {
                app.choose(&UPDATE_CHANNEL, Some(crate::settings::Value::Text(channel.into())), window, cx);
                app.next_update_step()
            })
        };
        assert_eq!(newest_on(EVERY_CHANGE), Step::Read("9.1.0-dev.10".parse().expect("a version")));
        assert_eq!(newest_on("releases"), Step::Read(Version::new(9, 0, 0)));
    }

    #[gpui::test]
    fn github_is_asked_when_the_viewer_wants_that(cx: &mut TestAppContext) {
        let mut trial = start(&["ferry"], cx);
        trial.release(&["0.1.0"]);
        let mut asks = |when: &'static str, next_look: TimeDelta, was_answered: bool| {
            trial.app(|app, window, cx| {
                app.choose(&LOOK_FOR_UPDATES, Some(crate::settings::Value::Text(when.into())), window, cx);
                app.updates.out = was_answered.then(Vec::new);
                app.memory.now.next_look = Some(Utc::now() + next_look);
                app.look_if_due(cx);
                app.updates.is_looking
            })
        };
        let (past, soon, far) = (-TimeDelta::minutes(1), TimeDelta::hours(5), TimeDelta::days(30));
        assert!(asks("daily", past, true) && !asks("daily", soon, true));
        assert!(asks("daily", far, true), "the clock was wrong");
        assert!(asks("on startup", past, false) && !asks("on startup", past, true) && !asks("on startup", soon, false));
        assert!(!asks("never", past, false));
    }

    #[gpui::test]
    fn a_silent_github_is_asked_again_after_an_hour(cx: &mut TestAppContext) {
        let mut trial = start(&["ferry"], cx);
        let mut pause_after = |versions: Option<&[&str]>| {
            if let Some(versions) = versions {
                trial.release(versions);
            }
            trial.app(|app, _, _| app.memory.now.next_look = None);
            trial.pass(LOOK_INTERVAL);
            trial.app(|app, _, _| (app.memory.now.next_look.expect("a time") - Utc::now()).num_minutes())
        };
        assert_eq!(pause_after(None), 59);
        assert_eq!(pause_after(Some(&["0.1.0"])), 24 * 60 - 1);
        assert!(!trial.shows("card") && !trial.shows("update"));
    }

    /// The longest version that there can be.
    const LONG: &str = "100.200.300-dev.12345678901234567";

    /// Brings the app to this step, with the longest texts.
    fn take_to(trial: &mut Trial, step: &Step) {
        trial.app(|app, _, cx| {
            let version: Version = LONG.parse().expect("a version");
            let package = Package { address: String::new(), size: 1, hash: String::new() };
            let updates = &mut app.updates;
            (updates.installed, updates.out, updates.arriving) = (RUNNING.clone(), None, None);
            (updates.place, updates.problem, updates.is_shown) = (None, None, true);
            match step {
                Step::Look => updates.problem = Some("GitHub does not answer".into()),
                Step::Read(_) => {
                    updates.out = Some(vec![Release { version, is_change: false, package: None }]);
                }
                Step::Install(_) => {
                    updates.out = Some(vec![Release { version, is_change: false, package: Some(package) }]);
                    updates.place = Place::of(app.program.path());
                    updates.problem = Some(format!("Version {LONG} does not run on this system").into());
                }
                Step::Wait(..) => updates.arriving = Some((version, 1.0)),
                Step::Restart(_) => updates.installed = version,
            }
            cx.notify();
        });
        let is_there = trial.app(|app, _, _| app.next_update_step());
        assert_eq!(std::mem::discriminant(&is_there), std::mem::discriminant(step));
    }

    /// All steps, which [`take_to`] understands.
    fn steps() -> [Step; 5] {
        let version = || Version::new(9, 0, 0);
        [
            Step::Look,
            Step::Read(version()),
            Step::Install(version()),
            Step::Wait(version(), 0.5),
            Step::Restart(version()),
        ]
    }

    #[gpui::test]
    fn the_card_fits_into_every_window(cx: &mut TestAppContext) {
        for channels in [&["ferry", "wwwwwwwwwwwwwwwwwwwwwwwww"][..], &[]] {
            let mut trial = start(channels, cx);
            for step in steps() {
                take_to(&mut trial, &step);
                let ways: &[&'static str] = match step {
                    Step::Look | Step::Wait(..) => &[],
                    Step::Read(_) => &["way What's new", "way Later"],
                    Step::Install(_) => &["way Install", "way What's new", "way Later"],
                    Step::Restart(_) => &["way Restart", "way What's new", "way Later"],
                };
                for width in [1280.0, 700.0, 400.0, 320.0] {
                    trial.cx.simulate_resize(size(px(width), px(700.0)));
                    trial.pass(Duration::from_millis(20));
                    let Some(card) = trial.cx.debug_bounds("card") else {
                        assert_eq!(step, Step::Look);
                        continue;
                    };
                    assert!(card.left() >= px(0.0) && card.right() <= px(width), "{step:?}: {card:?} in {width}");
                    for way in ways {
                        let way = trial.cx.debug_bounds(way).expect("a way");
                        let is_inside = way.left() >= card.left() && way.right() <= card.right();
                        let seen = format!("{step:?}: {way:?} in {card:?} in {width}");
                        assert!(is_inside && way.bottom() <= card.bottom(), "{seen}");
                    }
                }
            }
        }
    }

    #[gpui::test]
    fn the_settings_say_what_is_next(cx: &mut TestAppContext) {
        let mut trial = start(&["ferry"], cx);
        trial.app(|app, _, _| app.show_options());
        let page = PAGES.iter().position(|(name, _)| *name == "Updates").expect("a page");
        (0..page).for_each(|_| trial.press("J"));
        for step in steps() {
            take_to(&mut trial, &step);
            for width in [1280.0, 700.0, 400.0, 320.0] {
                trial.cx.simulate_resize(size(px(width), px(700.0)));
                trial.pass(Duration::from_millis(20));
                let [row, title, control] =
                    ["row 0", "title 0", "control 0"].map(|part| trial.cx.debug_bounds(part).expect("a part"));
                let seen = format!("{step:?}, {width}: {title:?}, {control:?} in {row:?}");
                assert!(title.left() >= row.left() && title.right() <= control.left(), "{seen}");
                assert!(control.right() <= row.right() && control.bottom() <= row.bottom(), "{seen}");
            }
        }
        let mut restart = trial.cx.expect_restart();
        trial.press("Enter");
        assert!(matches!(restart.try_recv(), Ok(Some(_))));
    }

    #[gpui::test]
    fn a_managed_copy_does_not_offer_to_install(cx: &mut TestAppContext) {
        let mut trial = start(&["ferry"], cx);
        let page = PAGES.iter().position(|(name, _)| *name == "Updates").expect("a page");
        for (can_install, rows) in [(true, 4), (false, 3)] {
            trial.app(|app, _, _| {
                app.updates.place = Place::of(app.program.path()).filter(|_| can_install);
                app.show_options();
            });
            (0..page).for_each(|_| trial.press("J"));
            let shown = ["row 0", "row 1", "row 2", "row 3"].map(|row| trial.shows(row));
            assert_eq!(shown.into_iter().filter(|shows| *shows).count(), rows);
            trial.app(|app, _, _| app.show_options());
        }
    }

    #[gpui::test]
    async fn a_closed_window_opens_in_the_installed_version(cx: &mut TestAppContext) {
        let mut trial = start(&["ferry"], cx);
        put_script(&trial.program(), "echo kibitz 9.0.0");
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
