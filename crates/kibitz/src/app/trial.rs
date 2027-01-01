//! The whole app in a test, with all its files in a folder of its own.
//!
//! What reaches the desktop, the network or the account does nothing in a test. The channel `ferry` is live.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use std::{env, fs, process};

use futures::channel::mpsc;
use gpui::{
    Context, FontFallbacks, Modifiers, MouseButton, Pixels, Point, TestAppContext, VisualTestContext, Window,
    WindowHandle, px, size,
};

use super::{App, Start};
use crate::memory::Memory;
use crate::program::Program;
use crate::room::Images;
use crate::setup::Setup;
use crate::{keystroke, stage};

/// An app in a window. Its folder goes with it.
pub struct Trial {
    /// The folder with its files. Recordings go to `recordings` in it.
    pub folder: PathBuf,
    /// The window.
    pub cx: VisualTestContext,
    window: WindowHandle<App>,
}

impl Trial {
    /// Starts the app with lines for its settings, and with these channels.
    pub fn start(settings: &str, channels: &[&str], cx: &mut TestAppContext) -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let number = COUNT.fetch_add(1, Ordering::Relaxed);
        let folder = env::temp_dir().join(format!("trial-{}-{number}", process::id()));
        let recordings = folder.join("recordings");
        fs::create_dir_all(&recordings).expect("a folder");
        let settings = format!("recording.folder {recordings:?}\n{settings}");
        fs::write(folder.join("settings.kdl"), settings).expect("a file");
        stage::open(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/files/stage")).expect("a stage");

        let setup = Setup::open(&folder, FontFallbacks::from_fonts(Vec::new())).expect("a setup");
        assert!(setup.mistakes.is_empty(), "{:?}", setup.mistakes);
        let start = start_in(&folder, channels);
        // The app has threads of its own, which wake its tasks.
        cx.executor().allow_parking();
        cx.update(gpui_component::init);
        cx.set_global(Images::default());
        let window = cx.open_window(size(px(1280.0), px(800.0)), |window, cx| {
            let mut app = App::open(setup, start, cx).expect("the app can start");
            app.attach(window, cx);
            app
        });
        let app = window.root(cx).expect("a window");
        let mut trial = Self { folder, cx: VisualTestContext::from_window(window.into(), cx), window };
        trial.cx.update(|window, _| App::follow_the_display(app, window));
        trial.cx.run_until_parked();
        trial
    }

    /// Asks or changes the app.
    pub fn app<R>(&mut self, change: impl FnOnce(&mut App, &mut Window, &mut Context<App>) -> R) -> R {
        let result = self.window.update(&mut self.cx, change).expect("a window");
        self.cx.run_until_parked();
        result
    }

    /// Arranges the window as a file with this text says.
    pub fn lay_out(&mut self, layout: &str) {
        let layouts = self.folder.join("layouts");
        fs::create_dir_all(&layouts).expect("a folder");
        fs::write(layouts.join("this.kdl"), layout).expect("a file");
        self.app(|app, _, cx| {
            app.setup.reload();
            assert!(app.setup.mistakes.is_empty(), "{:?}", app.setup.mistakes);
            app.layout = Some("this".into());
            cx.notify();
        });
    }

    /// Presses keys one after the other, such as `g R` or `Ctrl-d`.
    pub fn press(&mut self, keys: &str) {
        for key in keys.split(' ') {
            self.cx.dispatch_keystroke(self.window.into(), keystroke(key));
            self.cx.run_until_parked();
        }
    }

    /// Drags with the left button from one place to another.
    pub fn drag(&mut self, from: Point<Pixels>, to: Point<Pixels>) {
        self.cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        self.cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
        self.cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    }

    /// Lets the tasks of the app wait for this long, and then refreshes the display.
    pub fn pass(&mut self, time: Duration) {
        self.cx.executor().advance_clock(time);
        self.cx.update(|window, cx| window.simulate_next_frame(cx));
        self.cx.run_until_parked();
    }
}

/// What an app in this folder starts with.
pub fn start_in(folder: &Path, channels: &[&str]) -> Start {
    Start {
        channels: channels.iter().map(|name| (*name).to_owned()).collect(),
        layout: None,
        theme: None,
        is_muted: false,
        volume: None,
        resumes: false,
        memory: Memory::open(folder.join("remembered.kdl")),
        cache: folder.join("cache"),
        calls: mpsc::unbounded().0,
        program: Program::running(),
    }
}

impl Drop for Trial {
    fn drop(&mut self) {
        // The threads of the channels go on for a moment, and would create folders again.
        let _ = self.window.update(&mut self.cx, |app, window, _| {
            app.past.delete();
            window.remove_window();
        });
        let _ = fs::remove_dir_all(&self.folder).or_else(|_| fs::remove_dir_all(&self.folder));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    use crate::app::Mode;
    use crate::chat::Line;
    use crate::info::Info;
    use crate::keys::Command;

    #[gpui::test]
    fn boxes_stay_inside_small_windows(cx: &mut TestAppContext) {
        let names: Vec<String> = (1..=30).map(|number| format!("channel_{number}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut trial = Trial::start("", &names, cx);
        trial.app(|app, _, _| app.shows_chat = false);
        let mut cut = Vec::new();
        for (width, height) in [(640.0, 480.0), (400.0, 800.0), (1280.0, 320.0)] {
            trial.cx.simulate_resize(size(px(width), px(height)));
            trial.pass(Duration::from_millis(20));
            for keys in ["Space Space", ":", "Space ?", "Space m", "Space s", "g"] {
                trial.press(keys);
                trial.app(|app, _, cx| {
                    app.typed_at -= Duration::from_secs(5);
                    cx.notify();
                });
                trial.pass(Duration::from_millis(20));
                let area = trial.cx.debug_bounds("box").unwrap_or_else(|| panic!("a box after {keys}"));
                let is_inside = area.left() >= px(0.0)
                    && area.top() >= px(0.0)
                    && area.right() <= px(width)
                    && area.bottom() <= px(height);
                if !is_inside {
                    cut.push(format!("{keys} in {width} x {height}: {area:?}"));
                }
                trial.press("Escape");
                assert!(trial.app(|app, _, _| app.page.is_none() && app.mode == Mode::Normal), "{keys} is still open");
            }
        }
        assert!(cut.is_empty(), "{cut:#?}");
    }

    #[gpui::test]
    fn low_latency_works_without_a_login_and_says_what_it_shows(cx: &mut TestAppContext) {
        let mut trial = Trial::start("video.low-latency #true\nvideo.block-ads #true", &["ferry"], cx);
        trial.app(|app, _, _| {
            assert_eq!(app.delay(), 5.0);
            assert!(app.low_latency_shows_ads() && app.low_latency_note().contains("Shows the ads"));
            app.memory.now.has_website_token = true;
            assert_eq!(app.delay(), 5.0);
            assert!(!app.low_latency_shows_ads() && app.low_latency_note().contains("with your Twitch login"));
        });
        let mut trial = Trial::start("video.low-latency #true\nvideo.block-ads #false", &["ferry"], cx);
        trial.app(|app, _, _| assert_eq!(app.delay(), 5.0));
    }

    #[gpui::test]
    fn long_categories_and_names_leave_the_viewers_in_sight(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry"], cx);
        trial.app(|app, window, cx| {
            let info = Info {
                name: "W".repeat(25).into(),
                category: "The Extremely Long Name of a Category: Definitive Anniversary Edition".repeat(2).into(),
                since: Some(Utc::now()),
                ..Info::default()
            };
            app.hear_info("ferry", info, cx);
            app.do_now(Command::PickChannel, window, cx);
        });
        trial.pass(Duration::from_millis(20));
        let viewers = trial.cx.debug_bounds("viewers").expect("how many watch");
        let list = trial.cx.debug_bounds("box").expect("the picker");
        assert!(viewers.right() < list.right(), "{viewers:?} in {list:?}");
    }

    #[gpui::test]
    fn boxes_fit_into_a_narrow_window(cx: &mut TestAppContext) {
        const LONG: &str = "wwwwwwwwwwwwwwwwwwwwwwwww";
        let mut trial = Trial::start("", &[LONG], cx);
        trial.app(|app, _, cx| {
            app.hear_info(LONG, Info { name: LONG.into(), since: Some(Utc::now()), ..Info::default() }, cx);
        });
        for width in [700.0, 400.0, 320.0] {
            trial.cx.simulate_resize(size(px(width), px(640.0)));
            for (command, end) in [(Command::PickChannel, "end of a row"), (Command::Help, "what a key does")] {
                trial.app(|app, window, cx| app.do_now(command, window, cx));
                trial.pass(Duration::from_millis(20));
                let (outer, end) = (trial.cx.debug_bounds("box"), trial.cx.debug_bounds(end));
                let (outer, end) = (outer.expect("a box"), end.expect("the end of a row"));
                assert!(outer.left() >= px(0.0) && outer.right() <= px(width), "{outer:?} in {width}");
                assert!(end.right() <= outer.right(), "{end:?} in {outer:?} in {width}");
                trial.press("Escape");
            }
            let line = Line { login: LONG.into(), name: LONG.into(), text: LONG.repeat(9), ..Line::default() };
            trial.app(|app, _, cx| app.show_card(Some(line), cx));
            trial.pass(Duration::from_millis(20));
            let card = trial.cx.debug_bounds("box").expect("a card");
            assert!(card.left() > px(0.0) && card.right() < px(width), "{card:?} in {width}");
            trial.press("Escape");
        }
    }

    #[gpui::test]
    fn the_card_of_a_chatter_fits_into_a_low_window(cx: &mut TestAppContext) {
        let mut trial = Trial::start("keys.preset \"vim\"", &["ferry"], cx);
        let line =
            Line { chatter: "1".into(), login: "bob".into(), name: "Bob".into(), text: "ok".into(), ..Line::default() };
        trial.app(|app, _, cx| {
            app.room().expect("a chat").update(cx, |room, _| (0..30).for_each(|_| room.add(line.clone(), 100)));
        });
        for height in [1000.0, 640.0, 385.0, 340.0] {
            trial.cx.simulate_resize(size(px(640.0), px(height)));
            trial.pass(Duration::from_millis(20));
            trial.app(|app, _, cx| app.show_card(Some(line.clone()), cx));
            trial.pass(Duration::from_millis(20));
            let mut bounds = |part| trial.cx.debug_bounds(part).unwrap_or_else(|| panic!("no {part} in {height}"));
            let (card, messages, keys) = (bounds("box"), bounds("messages"), bounds("tips"));
            let seen = format!("{messages:?} and {keys:?} in {card:?} in {height}");
            assert!(card.top() > px(0.0) && card.bottom() < px(height), "{seen}");
            assert!(messages.bottom() <= keys.top() && keys.bottom() <= card.bottom(), "{seen}");
            assert!(messages.size.height > px(20.0), "{seen}");
            trial.press("Escape");
        }
    }

    #[gpui::test]
    fn what_is_typed_arrives_in_windows_of_every_size(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry"], cx);
        let mut lost = Vec::new();
        for (width, height) in [(1280.0, 800.0), (640.0, 480.0), (400.0, 640.0), (1280.0, 320.0), (320.0, 240.0)] {
            trial.cx.simulate_resize(size(px(width), px(height)));
            trial.pass(Duration::from_millis(20));
            for keys in ["/", ":", "Space Space", "Space , /", "Space r /"] {
                // On a page, these letters are keys too.
                trial.press(&format!("{keys} a d r"));
                let typed = trial.app(|app, _, cx| app.input().read(cx).value());
                if typed != "adr" {
                    lost.push(format!("{keys} in {width} x {height}: {typed:?}"));
                }
                trial.press("Escape Escape Escape");
            }
        }
        assert!(lost.is_empty(), "{lost:#?}");
    }

    #[gpui::test]
    fn everything_can_be_drawn(cx: &mut TestAppContext) {
        for channels in [&[][..], &["ferry", "offline"]] {
            let mut trial = Trial::start("", channels, cx);
            for command in [
                Command::Help,
                Command::Settings,
                Command::Mentions,
                Command::Recordings,
                Command::SignIn,
                Command::ByName,
                Command::PickChannel,
                Command::Search,
                Command::Labels,
                Command::Chatter,
                Command::Stats,
                Command::SecondPicture,
                Command::ChannelList,
                Command::Chat,
            ] {
                trial.app(|app, window, cx| app.do_now(command, window, cx));
                trial.pass(Duration::from_millis(50));
                trial.press("Escape");
            }
        }
    }
}
