//! The folder with the files that shape the app. A saved file counts at once.

use std::path::{Path, PathBuf};
use std::{env, fs, thread};

use anyhow::{Context, Result};
use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use gpui::{FontFallbacks, SharedString};
use notify::{RecursiveMode, Watcher};

use crate::file::Mistake;
use crate::keys::Keys;
use crate::layout::Layout;
use crate::look::Look;

/// The folder for files that can be deleted at any time.
pub fn cache_folder() -> PathBuf {
    system_folder("XDG_CACHE_HOME", if cfg!(target_os = "macos") { "Library/Caches" } else { ".cache" })
}

/// The folder of this app inside the one that `variable` names, or else inside `usual` in the home folder.
fn system_folder(variable: &str, usual: &str) -> PathBuf {
    let set = env::var_os(variable).map(PathBuf::from).filter(|folder| folder.is_absolute());
    set.unwrap_or_else(|| env::home_dir().unwrap_or_default().join(usual)).join(env!("CARGO_PKG_NAME"))
}

/// The layouts, looks and keys.
#[derive(Clone)]
pub struct Setup {
    folder: PathBuf,
    fallbacks: FontFallbacks,
    /// Layouts by the name of their file.
    pub layouts: Vec<(SharedString, Layout)>,
    /// Looks by the name of their file.
    pub looks: Vec<(SharedString, Look)>,
    /// The layout of a window that fills the screen.
    pub fullscreen: Layout,
    /// The keys.
    pub keys: Keys,
    /// What is wrong with files. What they said before still counts.
    pub mistakes: Vec<SharedString>,
}

impl Setup {
    /// Reads the files in `folder`. Characters that a font lacks come from `fallbacks`.
    pub fn open(folder: &Path, fallbacks: FontFallbacks) -> Result<Self> {
        let folder = folder.canonicalize().with_context(|| folder.display().to_string())?;
        let keys = Keys::read(&fs::read_to_string(folder.join("keys.kdl"))?).context("keys.kdl")?;
        let fullscreen = Layout::read(&fs::read_to_string(folder.join("fullscreen.kdl"))?).context("fullscreen.kdl")?;
        let (layouts, looks, mistakes) = Default::default();
        let mut setup = Self { folder, fallbacks, layouts, looks, fullscreen, keys, mistakes };
        setup.reload();
        Ok(setup)
    }

    /// Reads everything again. A file with a mistake keeps what it said before.
    pub fn reload(&mut self) {
        let mut mistakes = Vec::new();
        let fallbacks = &self.fallbacks;
        self.layouts = reread(&self.folder.join("layouts"), &self.layouts, Layout::read, &mut mistakes);
        self.looks = reread(&self.folder.join("looks"), &self.looks, |text| Look::read(text, fallbacks), &mut mistakes);
        reread_one(&self.folder, "keys.kdl", &mut self.keys, Keys::read, &mut mistakes);
        reread_one(&self.folder, "fullscreen.kdl", &mut self.fullscreen, Layout::read, &mut mistakes);
        self.mistakes = mistakes;
    }

    /// Sends a message whenever a file has changed.
    pub fn changes(&self) -> Result<UnboundedReceiver<()>> {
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

/// Reads a single file. With a mistake in it, `value` stays as it is.
fn reread_one<T>(
    folder: &Path,
    name: &str,
    value: &mut T,
    read: impl Fn(&str) -> Result<T, Mistake>,
    mistakes: &mut Vec<SharedString>,
) {
    match fs::read_to_string(folder.join(name)).map(|text| read(&text)) {
        Ok(Ok(one)) => *value = one,
        Ok(Err(mistake)) => mistakes.push(format!("{name}, {mistake}").into()),
        Err(error) => mistakes.push(format!("{name}: {error}").into()),
    }
}

/// Reads all files of one kind in a folder, in the order of their names.
fn reread<T: Clone>(
    folder: &Path,
    before: &[(SharedString, T)],
    read: impl Fn(&str) -> Result<T, Mistake>,
    mistakes: &mut Vec<SharedString>,
) -> Vec<(SharedString, T)> {
    let mut files: Vec<PathBuf> =
        fs::read_dir(folder).map(|entries| entries.flatten().map(|entry| entry.path()).collect()).unwrap_or_default();
    files.retain(|file| file.extension().is_some_and(|extension| extension == "kdl"));
    files.sort();
    let mut all = Vec::new();
    for file in files {
        let name = SharedString::from(file.file_stem().unwrap_or_default().to_string_lossy().into_owned());
        let problem = match fs::read_to_string(&file).map(|text| read(&text)) {
            Ok(Ok(one)) => {
                all.push((name, one));
                continue;
            }
            Ok(Err(mistake)) => mistake.to_string(),
            Err(error) => error.to_string(),
        };
        mistakes.push(format!("{name}.kdl, {problem}").into());
        all.extend(before.iter().find(|(known, _)| *known == name).cloned());
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_with_a_mistake_keeps_what_it_said_before() {
        let folder = std::env::temp_dir().join(format!("setup-{}", std::process::id()));
        for name in ["layouts", "looks"] {
            fs::create_dir_all(folder.join(name)).expect("a folder");
        }
        fs::write(folder.join("keys.kdl"), "\"q\" \"record\"").expect("a file");
        fs::write(folder.join("fullscreen.kdl"), "about \"\"\npanes {\n  picture\n}").expect("a file");
        let layout = folder.join("layouts/mine.kdl");
        fs::write(&layout, "about \"\"\npanes {\n  tabs\n}").expect("a file");
        let mut setup = Setup::open(&folder, FontFallbacks::from_fonts(Vec::new())).expect("a setup");
        let before = setup.layouts.clone();
        assert_eq!((before.len(), setup.mistakes.len()), (1, 0));

        fs::write(&layout, "about \"\"\npanes {\n  tabz\n}").expect("a file");
        setup.reload();
        assert_eq!(setup.layouts, before);
        assert_eq!(setup.mistakes, ["mine.kdl, line 3: there is no pane tabz"]);

        fs::write(&layout, "about \"\"\npanes {\n  chat\n}").expect("a file");
        setup.reload();
        assert_ne!(setup.layouts, before);
        assert!(setup.mistakes.is_empty());
        fs::remove_dir_all(folder).expect("cleaned up");
    }
}
