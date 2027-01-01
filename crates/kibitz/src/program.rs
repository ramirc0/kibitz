//! The file that runs, and how to start the app again.

use std::env;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// Tells a file from all others on this computer, whatever leads to it.
type FileId = (u64, u64);

/// The program that runs.
pub struct Program {
    path: PathBuf,
}

impl Program {
    /// The one that runs now. An update may replace its file later, so the start is the time to ask.
    pub fn running() -> Self {
        let name = PathBuf::from(env::args_os().next().unwrap_or_default());
        let running = env::current_exe().unwrap_or_else(|_| name.clone());
        let searched = env::var_os("PATH").unwrap_or_default();
        let folders = env::split_paths(&searched).chain(env::current_dir());
        let path = start_path(&name, folders, &running).unwrap_or(running);
        Self { path }
    }

    /// What starts the app, also after an update.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// The path that `name` was found at when it started the program that runs.
///
/// The system names the file itself. With Nix, that file belongs to one version, and a link leads to the newest one.
fn start_path(name: &Path, mut folders: impl Iterator<Item = PathBuf>, running: &Path) -> Option<PathBuf> {
    let running = id_of(running)?;
    folders.find_map(|folder| Some(folder.join(name)).filter(|path| id_of(path) == Some(running)))
}

fn id_of(file: &Path) -> Option<FileId> {
    fs::metadata(file).ok().map(|about| (about.dev(), about.ino()))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn the_path_outlives_an_update() {
        let folder = env::temp_dir().join(format!("program-{}", std::process::id()));
        let (old, new, profile) = (folder.join("store/old"), folder.join("store/new"), folder.join("profile"));
        for version in [&old, &new] {
            fs::create_dir_all(version).expect("a folder");
            fs::write(version.join("kibitz"), "").expect("a file");
        }
        symlink(&old, &profile).expect("a link");
        let running = old.join("kibitz");

        // A shell finds the name in a folder, and a launcher may use the whole path.
        let folders = || [folder.join("gone"), new.clone(), profile.clone()].into_iter();
        for name in [PathBuf::from("kibitz"), profile.join("kibitz")] {
            let path = start_path(&name, folders(), &running).expect("a path");
            assert_eq!(path, profile.join("kibitz"));
        }
        // The name can be anything.
        assert_eq!(start_path(Path::new("login-shell"), folders(), &running), None);

        fs::remove_file(&profile).expect("no link");
        symlink(&new, &profile).expect("a link");
        assert_eq!(id_of(&profile.join("kibitz")), id_of(&new.join("kibitz")));
        fs::remove_dir_all(folder).expect("cleaned up");
    }

    #[test]
    fn the_program_that_runs_is_found() {
        let program = Program::running();
        assert!(program.path().is_absolute() && program.path().is_file(), "{:?}", program.path());
    }
}
