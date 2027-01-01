//! The file that runs, how to start the app again, and which version that starts.

use std::io::{ErrorKind, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::time::{Duration, Instant};
use std::{env, fs, thread};

use anyhow::{Context, Result, bail, ensure};
use semver::Version;

/// How long a program may take to say its version. A Mac checks a new one first.
const PATIENCE: Duration = Duration::from_secs(30);

/// Time between two looks at a program that was asked.
const LOOK_INTERVAL: Duration = Duration::from_millis(10);

/// The version that runs.
pub static RUNNING: LazyLock<Version> = LazyLock::new(|| env!("CARGO_PKG_VERSION").parse().expect("a version"));

/// Tells a file from all others on this computer, whatever leads to it.
type FileId = (u64, u64);

/// The program on the disk.
#[derive(Clone)]
pub struct Program {
    path: PathBuf,
    /// The file that the path led to.
    file: Option<FileId>,
}

impl Program {
    /// The one that runs now. An update may replace its file later, so the start is the time to ask.
    pub fn running() -> Self {
        let name = PathBuf::from(env::args_os().next().unwrap_or_default());
        let running = env::current_exe().unwrap_or_else(|_| name.clone());
        let searched = env::var_os("PATH").unwrap_or_default();
        let folders = env::split_paths(&searched).chain(env::current_dir());
        Self::at(start_path(&name, folders, &running).unwrap_or(running))
    }

    /// The one that this path leads to now.
    pub fn at(path: PathBuf) -> Self {
        Self { file: id_of(&path), path }
    }

    /// The one that has taken the place of this one, if that has happened.
    pub fn successor(&self) -> Option<Self> {
        Some(Self::at(self.path.clone())).filter(|now| now.file.is_some() && now.file != self.file)
    }

    /// What starts the app, also after an update.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// What the system opens to start the app again. On a Mac, that is the bundle around the program.
    pub fn to_open(&self) -> PathBuf {
        if !cfg!(target_os = "macos") {
            return self.path.clone();
        }
        let file = fs::canonicalize(&self.path).unwrap_or_else(|_| self.path.clone());
        bundle_around(&file).unwrap_or(&file).to_owned()
    }
}

/// The version that a program says it is.
///
/// # Errors
///
/// Fails if it does not run, or if it is another program.
pub fn version_of(program: &Path) -> Result<Version> {
    let mut command = Command::new(program);
    command.arg("--version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let begun = Instant::now();
    let mut asked = loop {
        match command.spawn() {
            // Somebody still writes it.
            Err(error) if error.kind() == ErrorKind::ExecutableFileBusy && begun.elapsed() < PATIENCE => {
                thread::sleep(LOOK_INTERVAL);
            }
            started => break started.with_context(|| format!("{} does not start", program.display()))?,
        }
    };
    let state = loop {
        if let Some(state) = asked.try_wait()? {
            break state;
        }
        if begun.elapsed() > PATIENCE {
            asked.kill()?;
            asked.wait()?;
            bail!("{} does not answer", program.display());
        }
        thread::sleep(LOOK_INTERVAL);
    };
    ensure!(state.success(), "{} fails with {state}", program.display());
    let mut answer = String::new();
    asked.stdout.take().context("no answer")?.read_to_string(&mut answer)?;
    let version = answer.trim().strip_prefix("kibitz ").and_then(|version| version.parse().ok());
    version.with_context(|| format!("{} is no Kibitz", program.display()))
}

/// The path that `name` was found at when it started the program that runs.
///
/// The system names the file itself. With Nix, that file belongs to one version, and a link leads to the newest one.
fn start_path(name: &Path, mut folders: impl Iterator<Item = PathBuf>, running: &Path) -> Option<PathBuf> {
    let running = id_of(running)?;
    folders.find_map(|folder| Some(folder.join(name)).filter(|path| id_of(path) == Some(running)))
}

/// The app for a Mac that has this file inside.
pub fn bundle_around(file: &Path) -> Option<&Path> {
    file.ancestors().find(|folder| folder.extension().is_some_and(|end| end == "app"))
}

fn id_of(file: &Path) -> Option<FileId> {
    fs::metadata(file).ok().map(|about| (about.dev(), about.ino()))
}

/// Puts a script in the place of this file.
#[cfg(test)]
pub fn put_script(file: &Path, script: &str) {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    let new = file.with_extension("new");
    let mut written = fs::File::options().create(true).truncate(true).write(true).mode(0o755).open(&new);
    written.as_mut().map(|new| writeln!(new, "#!/bin/sh\n{script}")).expect("a file").expect("a disk");
    drop(written);
    fs::rename(new, file).expect("a file");
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    fn folder(name: &str) -> PathBuf {
        let folder = env::temp_dir().join(format!("program-{name}-{}", std::process::id()));
        fs::create_dir_all(&folder).expect("a folder");
        folder
    }

    #[test]
    fn a_program_says_which_version_took_its_place() {
        let folder = folder("version");
        let file = folder.join("kibitz");
        put_script(&file, "echo kibitz 0.2.0");
        let program = Program::at(file.clone());
        assert!(program.successor().is_none());
        put_script(&file, "echo kibitz 0.3.0-dev.12");
        let successor = program.successor().expect("another file");
        assert!(successor.successor().is_none());
        assert_eq!(version_of(successor.path()).expect("a version").to_string(), "0.3.0-dev.12");

        // In the middle of an update, there may be nothing.
        fs::remove_file(&file).expect("a file");
        assert!(program.successor().is_none());
        fs::remove_dir_all(folder).expect("cleaned up");
    }

    #[test]
    fn other_programs_have_no_version() {
        let folder = folder("others");
        let file = folder.join("kibitz");
        assert!(version_of(&file).is_err());
        for script in ["exit 1", "echo 0.3.0", "echo kibitz", "echo kibitz new"] {
            put_script(&file, script);
            assert!(version_of(&file).is_err(), "{script}");
        }
        fs::remove_dir_all(folder).expect("cleaned up");
    }

    #[test]
    fn the_path_outlives_an_update() {
        let folder = folder("path");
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
    fn a_mac_opens_the_bundle() {
        let bundle = Path::new("/Applications/Kibitz.app");
        assert_eq!(bundle_around(&bundle.join("Contents/MacOS/kibitz")), Some(bundle));
        assert_eq!(bundle_around(Path::new("/opt/apps/kibitz")), None);
    }

    #[test]
    fn the_program_that_runs_is_found() {
        let program = Program::running();
        assert!(program.path().is_absolute() && program.path().is_file(), "{:?}", program.path());
    }
}
