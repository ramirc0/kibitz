//! Other versions of the app, and the card that says so.

use std::time::Duration;

use anyhow::Result;
use chrono::{TimeDelta, Utc};
use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Task, Window, div, px,
};
use semver::Version;

use super::App;
use super::elements::{choice, key, name};
use super::labels::{Target, clickable};
use crate::icons::{Icon, icon};
use crate::keys::Command;
use crate::program::{RUNNING, version_of};
use crate::settings::{EVERY_CHANGE, LOOK_FOR_UPDATES, UPDATE_CHANNEL};
use crate::theme::Theme;
use crate::updates::{RELEASES, Release, page_of, releases};

/// Time between two looks at the program on the disk, and at whether GitHub is to be asked.
const LOOK_INTERVAL: Duration = Duration::from_secs(60);

/// Time until GitHub is asked again.
const USUAL_PAUSE: TimeDelta = TimeDelta::days(1);

/// Time until GitHub is asked again after it gave no answer.
const PAUSE_WITHOUT_ANSWER: TimeDelta = TimeDelta::hours(1);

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
            Self::Read(version) => Some(format!("Version {version} is out").into()),
            Self::Restart(version) => Some(format!("Version {version} is ready").into()),
        }
    }
}

impl App {
    /// Notices other versions from now on.
    pub fn follow_updates(&mut self, cx: &mut Context<Self>) {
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
        let is_time = self.memory.now.next_look.is_none_or(|next| next <= now || next > now + USUAL_PAUSE);
        let is_wanted = match &*self.setup.settings.text(&LOOK_FOR_UPDATES) {
            "never" => false,
            "on startup" => self.updates.out.is_none(),
            _ => true,
        };
        if is_time && is_wanted {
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
        let pause = if out.is_ok() { USUAL_PAUSE } else { PAUSE_WITHOUT_ANSWER };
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
        match self.next_update_step() {
            Step::Look if is_by_hand => self.say(format!("Version {} is the newest", *RUNNING), cx),
            Step::Read(version) => {
                let is_news = before != Step::Read(version.clone()) && self.memory.now.put_off != Some(version);
                self.updates.is_shown |= is_news || is_by_hand;
            }
            _ => {}
        }
    }

    /// What is next until the newest version runs.
    pub(super) fn next_update_step(&self) -> Step {
        let Updates { installed, out, .. } = &self.updates;
        if *installed != *RUNNING {
            return Step::Restart(installed.clone());
        }
        let takes_every_change = self.setup.settings.text(&UPDATE_CHANNEL) == EVERY_CHANGE;
        let out = out.iter().flatten().filter(|release| takes_every_change || !release.is_change);
        let newest = out.map(|release| &release.version).max().filter(|newest| **newest > *RUNNING);
        newest.map_or(Step::Look, |newest| Step::Read(newest.clone()))
    }

    /// Does what is next until the newest version runs.
    pub(super) fn go_on_with_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.next_update_step() {
            Step::Look => self.look_for_versions(true, cx),
            Step::Read(version) => {
                cx.open_url(&page_of(&version));
                self.put_update_off();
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
        if let Step::Read(version) = self.next_update_step() {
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
        let (next, news) = match &step {
            Step::Look => return None,
            Step::Read(_) => (way(Command::Update, NEWS, cx), None),
            Step::Restart(version) => {
                let part = part(icon(Icon::Browser, theme.scaled(14.0)).into_any_element(), NEWS);
                (way(Command::Restart, "Restart", cx), Some(self.news(version, part)))
            }
        };
        let ways = div().flex().flex_wrap().ml(-theme.scaled(7.0)).mt(theme.scaled(6.0)).gap_x(theme.scaled(8.0));
        let ways = ways.child(next).children(news).child(way(Command::Normal, "Later", cx));
        let card = div()
            .debug_selector(|| "card".to_owned())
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

    /// What the settings say about the version that runs.
    pub(super) fn update_note(&self) -> Option<SharedString> {
        let is_newest = || self.updates.out.is_some().then(|| "Up to date".into());
        self.next_update_step().title().or_else(|| self.updates.problem.clone()).or_else(is_newest)
    }

    /// What the settings offer beside the version that runs.
    pub(super) fn update_control(&self, theme: &Theme) -> Div {
        let (version, next) = match self.next_update_step() {
            Step::Look if self.updates.is_looking => (RUNNING.clone(), Some("Checking")),
            Step::Look => (RUNNING.clone(), Some("Check now")),
            Step::Read(version) => (version, None),
            Step::Restart(version) => (version, Some("Restart")),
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
    use crate::program::{Program, put_script};
    use crate::settings::PAGES;
    use crate::updates::serve_releases;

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
        assert_eq!(path, Some(trial.folder.join("kibitz")));
    }

    #[gpui::test]
    fn a_broken_program_is_asked_again(cx: &mut TestAppContext) {
        let mut trial = start(&["ferry"], cx);
        let file = trial.folder.join("kibitz");
        put_script(&file, "exit 1");
        trial.pass(LOOK_INTERVAL);
        assert!(!trial.shows("card"));
        // The same file, which was not whole yet.
        std::fs::write(&file, "#!/bin/sh\necho kibitz 9.0.0\n").expect("a file");
        trial.pass(LOOK_INTERVAL);
        assert!(trial.shows("card"));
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
        assert_eq!(trial.app(|app, _, _| app.update_note()), Some("GitHub does not answer".into()));
        trial.release(&[&running, "0.1.0"]);
        assert_eq!(trial.hear(Command::Update), Some(format!("Version {running} is the newest")));
        assert_eq!(trial.app(|app, _, _| app.update_note()), Some("Up to date".into()));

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

    #[gpui::test]
    fn the_card_fits_into_every_window(cx: &mut TestAppContext) {
        for channels in [&["ferry", "wwwwwwwwwwwwwwwwwwwwwwwww"][..], &[]] {
            for is_installed in [false, true] {
                let mut trial = start(channels, cx);
                let ways: &[&'static str] = if is_installed {
                    trial.install(LONG);
                    &["way Restart", "way What's new", "way Later"]
                } else {
                    trial.app(|app, _, _| {
                        let version = LONG.parse().expect("a version");
                        app.updates.out = Some(vec![Release { version, is_change: false }]);
                        app.updates.is_shown = true;
                    });
                    &["way What's new", "way Later"]
                };
                for width in [1280.0, 700.0, 400.0, 320.0] {
                    trial.cx.simulate_resize(size(px(width), px(700.0)));
                    trial.pass(Duration::from_millis(20));
                    let card = trial.cx.debug_bounds("card").expect("a card");
                    assert!(card.left() >= px(0.0) && card.right() <= px(width), "{card:?} in {width}");
                    for way in ways {
                        let way = trial.cx.debug_bounds(way).expect("a way");
                        let is_inside = way.left() >= card.left() && way.right() <= card.right();
                        assert!(is_inside && way.bottom() <= card.bottom(), "{way:?} in {card:?} in {width}");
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
        for state in 0..4 {
            trial.app(|app, _, cx| {
                let version: Version = LONG.parse().expect("a version");
                match state {
                    0 => app.updates.is_looking = true,
                    1 => (app.updates.is_looking, app.updates.problem) = (false, Some("GitHub does not answer".into())),
                    2 => app.updates.out = Some(vec![Release { version, is_change: false }]),
                    _ => app.updates.installed = version,
                }
                cx.notify();
            });
            for width in [1280.0, 700.0, 400.0, 320.0] {
                trial.cx.simulate_resize(size(px(width), px(700.0)));
                trial.pass(Duration::from_millis(20));
                let [row, title, control] =
                    ["row 0", "title 0", "control 0"].map(|part| trial.cx.debug_bounds(part).expect("a part"));
                let seen = format!("{state}, {width}: {title:?}, {control:?} in {row:?}");
                assert!(title.left() >= row.left() && title.right() <= control.left(), "{seen}");
                assert!(control.right() <= row.right() && control.bottom() <= row.bottom(), "{seen}");
            }
        }
        let mut restart = trial.cx.expect_restart();
        trial.press("Enter");
        assert!(matches!(restart.try_recv(), Ok(Some(_))));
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
