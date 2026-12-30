//! The folder with the files that shape the app. A saved file counts at once.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::{env, fs, thread};

use anyhow::{Context, Result, anyhow};
use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use gpui::{FontFallbacks, SharedString};
use notify::{RecursiveMode, Watcher};

use crate::file::{Mistake, text_of};
use crate::filter::{self, Filters, USUAL};
use crate::keys::{Command, Keys};
use crate::layout::Layout;
use crate::settings::{self, KEY_SET, Setting, Settings, Value};
use crate::theme::Theme;

/// The layouts that ship, by name.
const LAYOUTS: [(&str, &str); 1] = [("rail", include_str!("../files/layouts/rail.kdl"))];

/// The themes that ship, by name.
const THEMES: [(&str, &str); 1] = [("quiet", include_str!("../files/themes/quiet.kdl"))];

/// The layout of a window that fills the screen.
const FULLSCREEN: &str = include_str!("../files/fullscreen.kdl");

/// The name of the file with the choices of the viewer.
const SETTINGS: &str = "settings.kdl";

/// The name of the file with the rules for messages.
const FILTERS: &str = "filters.kdl";

/// The file with the keys that the viewer changed.
const KEYS: &str = "keys.kdl";

/// The folder for files that can be deleted at any time.
pub fn cache_folder() -> PathBuf {
    system_folder("XDG_CACHE_HOME", if cfg!(target_os = "macos") { "Library/Caches" } else { ".cache" })
}

/// The folder for what the app remembers by itself, such as the tabs of last time.
pub fn state_folder() -> PathBuf {
    let usual = if cfg!(target_os = "macos") { "Library/Application Support" } else { ".local/state" };
    system_folder("XDG_STATE_HOME", usual)
}

/// The file for the log.
pub fn log_path() -> PathBuf {
    let usual = if cfg!(target_os = "macos") { "Library/Logs" } else { ".local/state" };
    system_folder("XDG_STATE_HOME", usual).join("app.log")
}

/// The folder for the files of the viewer.
pub fn config_folder() -> PathBuf {
    system_folder("XDG_CONFIG_HOME", ".config")
}

/// The folder of this app inside the one that `variable` names, or else inside `usual` in the home folder.
fn system_folder(variable: &str, usual: &str) -> PathBuf {
    let set = env::var_os(variable).map(PathBuf::from).filter(|folder| folder.is_absolute());
    set.unwrap_or_else(|| env::home_dir().unwrap_or_default().join(usual)).join(env!("CARGO_BIN_NAME"))
}

/// The path that `~/` begins in the home folder.
pub fn expanded(path: &str) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => env::home_dir().unwrap_or_default().join(rest),
        None => path.into(),
    }
}

/// The layouts, themes, keys and choices. What ships is part of the program, and the files of the viewer win over it.
#[derive(Clone)]
pub struct Setup {
    /// Where the files of the viewer are.
    pub folder: PathBuf,
    fallbacks: FontFallbacks,
    /// Layouts by the name of their file.
    pub layouts: Vec<(SharedString, Layout)>,
    /// Themes by the name of their file.
    pub themes: Vec<(SharedString, Theme)>,
    /// The layout of a window that fills the screen.
    pub fullscreen: Layout,
    /// The keys.
    pub keys: Keys,
    /// The set of keys that the settings name, without the changes of the viewer.
    pub usual_keys: Keys,
    /// Keys that the viewer changed.
    own_keys: Keys,
    /// What the viewer chose.
    pub settings: Settings,
    /// The rules for messages.
    pub filters: Filters,
    /// What is wrong with files. What they said before still counts.
    pub mistakes: Vec<SharedString>,
}

impl Setup {
    /// Reads the files in `folder`. Characters that a font lacks come from `fallbacks`.
    pub fn open(folder: &Path, fallbacks: FontFallbacks) -> Result<Self> {
        let mut setup = Self {
            folder: folder.to_owned(),
            layouts: Vec::new(),
            themes: Vec::new(),
            fullscreen: Layout::read(FULLSCREEN).context("fullscreen")?,
            keys: Keys::default(),
            usual_keys: Keys::default(),
            own_keys: Keys::default(),
            settings: Settings::default(),
            filters: Filters::read(USUAL)?,
            mistakes: Vec::new(),
            fallbacks,
        };
        setup.reload();
        Ok(setup)
    }

    /// Reads everything again. A file with a mistake keeps what it said before.
    pub fn reload(&mut self) {
        let mut mistakes = Vec::new();
        let fallbacks = &self.fallbacks;
        let read_theme = |text: &str| Theme::read(text, fallbacks);
        reread(&self.folder.join("layouts"), &LAYOUTS, &mut self.layouts, Layout::read, &mut mistakes);
        reread(&self.folder.join("themes"), &THEMES, &mut self.themes, read_theme, &mut mistakes);
        reread_one(&self.folder, "fullscreen.kdl", FULLSCREEN, &mut self.fullscreen, Layout::read, &mut mistakes);
        reread_one(&self.folder, KEYS, "", &mut self.own_keys, Keys::read, &mut mistakes);
        reread_one(&self.folder, SETTINGS, "", &mut self.settings, Settings::read, &mut mistakes);
        reread_one(&self.folder, FILTERS, USUAL, &mut self.filters, Filters::read, &mut mistakes);
        self.mistakes = mistakes;
        self.follow_settings();
    }

    fn follow_settings(&mut self) {
        let set = match self.settings.text(&KEY_SET).as_ref() {
            "twitch" => include_str!("../files/keys/twitch.kdl"),
            _ => include_str!("../files/keys/vim.kdl"),
        };
        self.usual_keys = Keys::read(set).unwrap_or_else(|mistake| {
            log::error!("the keys that ship: {mistake}");
            Keys::default()
        });
        self.keys = self.usual_keys.changed_by(&self.own_keys);
    }

    /// Lets exactly these keys lead to a command, and writes that down.
    pub fn give_keys(&mut self, command: &Command, wanted: &[String]) -> Result<()> {
        let file = self.folder.join(KEYS);
        let text = text_of(&file, "").context(KEYS)?;
        let text = self.usual_keys.give(&text, command, wanted).map_err(|mistake| anyhow!(mistake.problem))?;
        self.own_keys = Keys::read(&text)?;
        self.follow_settings();
        settings::replace(&file, &text).context(KEYS)
    }

    /// Lets the keys of the preset count again. The file with the viewer's own keys stays beside it as a backup.
    pub fn restore_keys(&mut self) -> Result<()> {
        let file = self.folder.join(KEYS);
        match fs::rename(&file, file.with_extension("kdl.bak")) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error).context(KEYS),
            _ => {}
        }
        self.own_keys = Keys::default();
        self.follow_settings();
        Ok(())
    }

    /// Changes an option and writes it down. Without a value, it is as usual again.
    ///
    /// If the file cannot be written, the change lasts until the app ends, and the line for the file comes back.
    pub fn choose(&mut self, setting: &Setting, value: Option<Value>) -> Result<(), String> {
        let goes_on = value.as_ref().unwrap_or(&setting.usual()) == &Value::Switch(true);
        if let Some(rival) = settings::rival_of(setting).filter(|_| goes_on) {
            self.choose(rival, Some(Value::Switch(false)))?;
        }
        self.settings.choose(setting, value.clone());
        self.follow_settings();
        settings::write(&self.folder.join(SETTINGS), setting, value.as_ref()).map_err(|error| {
            log::warn!("{}: {error:#}", self.folder.join(SETTINGS).display());
            value.map_or_else(|| format!("remove {}", setting.path), |value| setting.line(&value))
        })
    }

    /// Adds a rule for messages and writes it down.
    pub fn add_filter(&mut self, line: &str) -> Result<()> {
        Filters::read(line).map_err(|mistake| anyhow!(mistake.problem))?;
        let mut text = self.filters_text()?;
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        self.write_filters(&format!("{text}{}\n", line.trim()))
    }

    /// Removes the rule at `place` and writes it down.
    pub fn remove_filter(&mut self, place: usize) -> Result<()> {
        let text = filter::without(&self.filters_text()?, place)?;
        self.write_filters(&text)
    }

    fn filters_text(&self) -> Result<String> {
        text_of(&self.folder.join(FILTERS), USUAL).context(FILTERS)
    }

    fn write_filters(&mut self, text: &str) -> Result<()> {
        self.filters = Filters::read(text)?;
        settings::replace(&self.folder.join(FILTERS), text).context(FILTERS)
    }

    /// Writes the layouts, themes and filters that ship into the folder of the viewer, except those that are there.
    pub fn write_examples(&self) -> Result<()> {
        let named = |folder: &'static str, files: &'static [(&str, &str)]| {
            files.iter().map(move |(name, text)| (format!("{folder}/{name}.kdl"), *text))
        };
        let single = [("fullscreen.kdl".to_owned(), FULLSCREEN), (FILTERS.to_owned(), USUAL)];
        for (name, text) in named("layouts", &LAYOUTS).chain(named("themes", &THEMES)).chain(single) {
            let file = self.folder.join(name);
            if !file.exists() {
                settings::replace(&file, text).with_context(|| file.display().to_string())?;
            }
        }
        Ok(())
    }

    /// Sends a message whenever a file has changed.
    pub fn changes(&self) -> Result<UnboundedReceiver<()>> {
        fs::create_dir_all(&self.folder).with_context(|| self.folder.display().to_string())?;
        let (sender, receiver) = unbounded();
        let (events, arriving) = std::sync::mpsc::channel();
        let mut watcher = notify::recommended_watcher(events)?;
        watcher.watch(&self.folder, RecursiveMode::Recursive)?;
        thread::spawn(move || {
            let _watcher = watcher;
            for event in arriving {
                let is_change = event.is_ok_and(|event: notify::Event| !event.kind.is_access());
                if is_change && sender.unbounded_send(()).is_err() {
                    return;
                }
            }
        });
        Ok(receiver)
    }
}

/// Reads a single file. Without one, `usual` counts. With a mistake in it, `value` stays as it is.
fn reread_one<T>(
    folder: &Path,
    name: &str,
    usual: &str,
    value: &mut T,
    read: impl Fn(&str) -> Result<T, Mistake>,
    mistakes: &mut Vec<SharedString>,
) {
    match text_of(&folder.join(name), usual).map(|text| read(&text)) {
        Ok(Ok(one)) => *value = one,
        Ok(Err(mistake)) => mistakes.push(format!("{name}, {mistake}").into()),
        Err(error) => mistakes.push(format!("{name}: {error}").into()),
    }
}

/// Reads all of one kind: what ships, and the files in a folder, which win over it. With a mistake in one, `all` keeps
/// what that one said before.
fn reread<T>(
    folder: &Path,
    shipped: &[(&str, &str)],
    all: &mut Vec<(SharedString, T)>,
    read: impl Fn(&str) -> Result<T, Mistake>,
    mistakes: &mut Vec<SharedString>,
) {
    let mut files: Vec<PathBuf> =
        fs::read_dir(folder).map(|entries| entries.flatten().map(|entry| entry.path()).collect()).unwrap_or_default();
    files.retain(|file| file.extension().is_some_and(|extension| extension == "kdl"));
    files.sort();
    let shipped = shipped.iter().map(|(name, text)| ((*name).to_owned(), Ok((*text).to_owned())));
    let own = files.iter().map(|file| {
        let name = file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        (name, fs::read_to_string(file))
    });
    let mut before = std::mem::take(all);
    for (name, text) in shipped.chain(own) {
        let text = text.map_err(|error| error.to_string());
        let one = match text.and_then(|text| read(&text).map_err(|mistake| mistake.to_string())) {
            Ok(one) => Some(one),
            Err(problem) => {
                mistakes.push(format!("{name}.kdl, {problem}").into());
                let place = before.iter().position(|(known, _)| *known == name);
                place.map(|place| before.swap_remove(place).1)
            }
        };
        let Some(one) = one else { continue };
        match all.iter_mut().find(|(known, _)| *known == name) {
            Some((_, shipped)) => *shipped = one,
            None => all.push((name.into(), one)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn low_latency_and_blocked_ads_are_never_on_together() {
        use crate::settings::{BLOCK_ADS, LOW_LATENCY};
        let folder = std::env::temp_dir().join(format!("rivals-{}", std::process::id()));
        fs::create_dir_all(&folder).expect("a folder");
        fs::write(folder.join(SETTINGS), "video.low-latency #true\n").expect("a file");
        let mut setup = setup_in(&folder);
        let on = |setup: &Setup| (setup.settings.is_on(&LOW_LATENCY), setup.settings.is_on(&BLOCK_ADS));
        assert_eq!(on(&setup), (false, true), "the buffer for ad breaks counts more");
        for (setting, value, wanted) in [
            (&LOW_LATENCY, Some(Value::Switch(true)), (true, false)),
            (&BLOCK_ADS, Some(Value::Switch(true)), (false, true)),
            (&LOW_LATENCY, Some(Value::Switch(true)), (true, false)),
            (&BLOCK_ADS, None, (false, true)),
        ] {
            setup.choose(setting, value).expect("a file");
            assert_eq!(on(&setup), wanted, "{}", setting.path);
            assert_eq!(on(&setup_in(&folder)), wanted, "the file says the same");
        }
        fs::remove_dir_all(folder).ok();
    }

    fn setup_in(folder: &Path) -> Setup {
        Setup::open(folder, FontFallbacks::from_fonts(Vec::new())).expect("a setup")
    }

    #[test]
    fn a_file_with_a_mistake_keeps_what_it_said_before() {
        let folder = std::env::temp_dir().join(format!("setup-{}", std::process::id()));
        let mut setup = setup_in(&folder);
        assert_eq!((setup.layouts.len(), setup.themes.len(), setup.mistakes.len()), (1, 1, 0));

        let layout = folder.join("layouts/rail.kdl");
        settings::replace(&layout, "panes {\n  tabs\n}").expect("a file");
        setup.reload();
        let before = setup.layouts.clone();
        assert_eq!((before.len(), setup.mistakes.len()), (1, 0));

        fs::write(&layout, "panes {\n  tabz\n}").expect("a file");
        setup.reload();
        assert_eq!(setup.layouts, before);
        assert_eq!(setup.mistakes, ["rail.kdl, line 2: there is no pane tabz"]);
        fs::remove_dir_all(folder).expect("cleaned up");
    }

    #[test]
    fn a_deleted_file_changes_nothing_any_more() {
        let folder = std::env::temp_dir().join(format!("deleted-{}", std::process::id()));
        let mut setup = setup_in(&folder);
        let usual = setup.clone();
        settings::replace(&folder.join(KEYS), "k nothing").expect("a file");
        settings::replace(&folder.join(SETTINGS), "video.delay 19").expect("a file");
        settings::replace(&folder.join("fullscreen.kdl"), "panes {\n  tabs\n}").expect("a file");
        setup.reload();
        assert_eq!(setup.keys.key_for(&crate::keys::Command::MessageUp), None);
        for file in [KEYS, SETTINGS, "fullscreen.kdl"] {
            fs::remove_file(folder.join(file)).expect("a file");
        }
        setup.reload();
        assert_eq!(setup.keys.key_for(&crate::keys::Command::MessageUp).as_deref(), Some("k"));
        assert_eq!((setup.settings, setup.fullscreen), (usual.settings, usual.fullscreen));
        fs::remove_dir_all(folder).expect("cleaned up");
    }

    #[test]
    fn a_deleted_layout_or_theme_is_gone() {
        let folder = std::env::temp_dir().join(format!("gone-{}", std::process::id()));
        let mut setup = setup_in(&folder);
        let usual = setup.clone();
        for name in ["rail", "mine"] {
            settings::replace(&folder.join(format!("layouts/{name}.kdl")), "panes {\n  tabs\n}").expect("a file");
        }
        settings::replace(&folder.join("themes/mine.kdl"), THEMES[0].1).expect("a file");
        setup.reload();
        assert_eq!((setup.layouts.len(), setup.themes.len()), (2, 2), "{:?}", setup.mistakes);
        assert_ne!(setup.layouts[0], usual.layouts[0]);

        fs::remove_dir_all(&folder).expect("deleted");
        setup.reload();
        assert_eq!((setup.layouts, setup.themes.len()), (usual.layouts, 1));
    }

    #[test]
    fn a_new_rule_never_replaces_a_file_that_cannot_be_read() {
        let folder = std::env::temp_dir().join(format!("unreadable-{}", std::process::id()));
        let mut setup = setup_in(&folder);
        let file = folder.join(FILTERS);
        fs::create_dir_all(&folder).expect("a folder");
        fs::write(&file, b"hide word \"\xff\"\n").expect("a file");
        assert!(setup.add_filter("hide chatter bot").is_err());
        assert!(setup.remove_filter(0).is_err());
        assert_eq!(fs::read(&file).expect("a file"), b"hide word \"\xff\"\n");
        fs::remove_dir_all(folder).expect("cleaned up");
    }

    #[test]
    fn restored_keys_leave_a_backup() {
        let folder = std::env::temp_dir().join(format!("restored-{}", std::process::id()));
        let mut setup = setup_in(&folder);
        let usual = setup.keys.key_for(&crate::keys::Command::Chatter);
        setup.give_keys(&crate::keys::Command::Chatter, &["Z".to_owned()]).expect("a file");
        assert_ne!(setup.keys.key_for(&crate::keys::Command::Chatter), usual);
        for _ in 0..2 {
            setup.restore_keys().expect("the usual keys");
            assert_eq!(setup.keys.key_for(&crate::keys::Command::Chatter), usual);
        }
        assert!(fs::read_to_string(folder.join("keys.kdl.bak")).expect("a backup").contains('Z'));
        assert_eq!(setup_in(&folder).keys.key_for(&crate::keys::Command::Chatter), usual);
        fs::remove_dir_all(folder).expect("cleaned up");
    }

    #[test]
    fn choices_are_written_down() {
        let folder = std::env::temp_dir().join(format!("choices-{}", std::process::id()));
        let mut setup = setup_in(&folder);
        assert!(setup.keys.key_for(&crate::keys::Command::Chatter).is_some());
        setup.choose(&KEY_SET, Some(Value::Text("twitch".into()))).expect("a file");
        assert!(setup.keys.key_for(&crate::keys::Command::Chatter).is_none());
        setup.add_filter("hide chatter bot").expect("a rule");
        assert!(setup.add_filter("hide nothing").is_err());

        let mut again = setup_in(&folder);
        assert_eq!((again.settings.clone(), again.filters.0.len()), (setup.settings, 2));
        again.remove_filter(1).expect("one rule less");
        assert_eq!(setup_in(&folder).filters.0.len(), 1);
        fs::remove_dir_all(folder).expect("cleaned up");
    }
}
