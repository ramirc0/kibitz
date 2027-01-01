//! Where the app is installed, and putting another version there.

use std::ffi::CString;
use std::fs::{self, File};
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use recorder::free_space_lately;
use semver::Version;

use crate::program::{bundle_around, version_of};
use crate::updates::Package;

/// The folder beside the app in which another version gets ready. From there, it takes its place in one step.
const WORKSHOP: &str = ".kibitz-update";

/// Folders that Nix fills with its own copies.
const FOLDERS_OF_NIX: [&str; 2] = ["Home Manager Apps", "Nix Apps"];

/// The room that an installation needs, as a multiple of its package.
const ROOM: u64 = 6;

/// What an update replaces: the program, or the bundle around it on a Mac.
#[derive(Clone, Debug, PartialEq)]
pub struct Place(PathBuf);

impl Place {
    /// The place of this program, unless somebody else installs it, such as a package manager.
    pub fn of(program: &Path) -> Option<Self> {
        let program = fs::canonicalize(program).ok()?;
        let place = if cfg!(target_os = "macos") { bundle_around(&program)? } else { program.as_path() };
        let folder = place.parent()?;
        let is_of_nix = folder.iter().any(|name| FOLDERS_OF_NIX.iter().any(|one| name == *one));
        (!is_of_nix && is_writable(folder)).then(|| Self(place.to_owned()))
    }

    /// Downloads another version and puts it here. `progress` hears the share that has arrived.
    ///
    /// # Errors
    ///
    /// Fails if less than `floor` bytes would stay free, if the package does not arrive whole, or if its program does
    /// not run here. Nothing has changed then.
    pub fn install(&self, package: &Package, version: &Version, floor: u64, progress: impl FnMut(f32)) -> Result<()> {
        let workshop = self.workshop();
        let folder = workshop.parent().context("The app is in no folder")?;
        let needed = package.size.saturating_mul(ROOM).saturating_add(floor);
        ensure!(free_space_lately(folder)? >= needed, "Less than {} GB would stay free", floor / 1_000_000_000);
        self.tidy();
        fs::create_dir(&workshop).with_context(|| format!("{} refuses new files", folder.display()))?;
        let installed = self.install_from(&workshop, package, version, progress);
        // On a Mac, the version that runs is in there now. The next start tidies up.
        if installed.is_err() || !cfg!(target_os = "macos") {
            self.tidy();
        }
        installed
    }

    fn install_from(
        &self,
        workshop: &Path,
        package: &Package,
        version: &Version,
        progress: impl FnMut(f32),
    ) -> Result<()> {
        let (file, folder) = (workshop.join("package"), workshop.join("unpacked"));
        package.download(&file, progress)?;
        fs::create_dir(&folder)?;
        let new = unpack(&file, &folder).context("The package cannot be unpacked")?;
        #[cfg(target_os = "macos")]
        ensure_system_opens(&new, version)?;
        let program = program_in(&new);
        let found = version_of(&program).with_context(|| format!("Version {version} does not run on this system"))?;
        ensure!(found == *version, "The package of version {version} holds version {found}");
        File::open(&program)?.sync_all()?;
        replace(&self.0, &new).with_context(|| format!("{} cannot be replaced", self.0.display()))
    }

    /// Removes what an installation has left behind.
    pub fn tidy(&self) {
        match fs::remove_dir_all(self.workshop()) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                log::warn!("{} stays: {error}", self.workshop().display());
            }
            _ => {}
        }
    }

    fn workshop(&self) -> PathBuf {
        self.0.with_file_name(WORKSHOP)
    }
}

fn is_writable(folder: &Path) -> bool {
    let Ok(folder) = CString::new(folder.as_os_str().as_bytes()) else { return false };
    // SAFETY: the path ends with a zero and outlives the call.
    unsafe { libc::access(folder.as_ptr(), libc::W_OK) == 0 }
}

/// The program in what an update replaces.
fn program_in(place: &Path) -> PathBuf {
    if cfg!(target_os = "macos") { place.join("Contents/MacOS/kibitz") } else { place.to_owned() }
}

/// Unpacks a package into an empty folder. Returns what takes the place of the old version.
#[cfg(target_os = "linux")]
fn unpack(package: &Path, folder: &Path) -> Result<PathBuf> {
    let package = std::io::BufReader::new(File::open(package)?);
    tar::Archive::new(ruzstd::decoding::StreamingDecoder::new(package)?).unpack(folder)?;
    let inner = fs::read_dir(folder)?.next().context("it is empty")??;
    Ok(inner.path().join("kibitz"))
}

#[cfg(target_os = "macos")]
fn unpack(package: &Path, folder: &Path) -> Result<PathBuf> {
    let mut ditto = std::process::Command::new("/usr/bin/ditto");
    let state = ditto.args(["-x", "-k"]).arg(package).arg(folder).stdin(std::process::Stdio::null()).status()?;
    ensure!(state.success(), "ditto fails with {state}");
    Ok(folder.join("Kibitz.app"))
}

/// Fails if this system is too old to open a bundle. Its program alone would start anyway.
#[cfg(target_os = "macos")]
fn ensure_system_opens(bundle: &Path, version: &Version) -> Result<()> {
    let said = |command: &mut std::process::Command| {
        let said = command.stdin(std::process::Stdio::null()).output().map(|output| output.stdout).unwrap_or_default();
        String::from_utf8_lossy(&said).trim().to_owned()
    };
    let numbers = |version: &str| version.split('.').map_while(|part| part.parse().ok()).collect::<Vec<u32>>();
    let mut plutil = std::process::Command::new("/usr/bin/plutil");
    let about = bundle.join("Contents/Info.plist");
    let least = said(plutil.args(["-extract", "LSMinimumSystemVersion", "raw", "-o", "-"]).arg(about));
    let system = said(std::process::Command::new("/usr/bin/sw_vers").arg("-productVersion"));
    ensure!(system.is_empty() || numbers(&system) >= numbers(&least), "Version {version} needs macOS {least}");
    Ok(())
}

/// Puts the new program in the place of the old one, and does the same with its licenses in the folder beside it.
#[cfg(target_os = "linux")]
fn replace(old: &Path, new: &Path) -> Result<()> {
    fs::rename(new, old)?;
    let (old, new) = (old.with_file_name("licenses"), new.with_file_name("licenses"));
    if old.join("Kibitz.txt").is_file() {
        let put_there = |file: fs::DirEntry| fs::rename(file.path(), old.join(file.file_name()));
        let replaced = fs::read_dir(new).and_then(|mut files| files.try_for_each(|file| put_there(file?)));
        replaced.unwrap_or_else(|error| log::warn!("{} is not of this version: {error}", old.display()));
    }
    Ok(())
}

/// Swaps the two bundles, so there is no moment without an app.
#[cfg(target_os = "macos")]
fn replace(old: &Path, new: &Path) -> Result<()> {
    let [old, new] = [old, new].map(|path| CString::new(path.as_os_str().as_bytes()));
    // SAFETY: both paths end with a zero and outlive the call.
    let state = unsafe { libc::renamex_np(new?.as_ptr(), old?.as_ptr(), libc::RENAME_SWAP) };
    ensure!(state == 0, std::io::Error::last_os_error());
    Ok(())
}

/// Packs this version for this computer. Its program is a script.
#[cfg(all(test, target_os = "linux"))]
pub fn pack(version: &str, script: &str) -> Vec<u8> {
    let mut package = tar::Builder::new(Vec::new());
    let mut add = |name: &str, mode: u32, text: &str| {
        let mut about = tar::Header::new_gnu();
        about.set_size(text.len() as u64);
        about.set_mode(mode);
        let name = format!("kibitz-{version}-x86_64-linux/{name}");
        package.append_data(&mut about, name, text.as_bytes()).expect("a package");
    };
    add("kibitz", 0o755, &format!("#!/bin/sh\n{script}\n"));
    add("licenses/Kibitz.txt", 0o644, version);
    let package = package.into_inner().expect("a package");
    ruzstd::encoding::compress_to_vec(&*package, ruzstd::encoding::CompressionLevel::Fastest)
}

/// Packs this version for this computer. Its program is a script.
#[cfg(all(test, target_os = "macos"))]
pub fn pack(version: &str, script: &str) -> Vec<u8> {
    let folder = std::env::temp_dir().join(format!("pack-{version}-{:?}", std::thread::current().id()));
    let program = program_in(&folder.join("Kibitz.app"));
    fs::create_dir_all(program.parent().expect("a folder")).expect("a folder");
    crate::program::put_script(&program, script);
    let mut ditto = std::process::Command::new("/usr/bin/ditto");
    ditto.args(["-c", "-k", "--keepParent", "Kibitz.app", "package"]).current_dir(&folder);
    assert!(ditto.status().expect("ditto").success());
    let package = fs::read(folder.join("package")).expect("a package");
    fs::remove_dir_all(folder).expect("cleaned up");
    package
}

#[cfg(test)]
mod tests {
    use std::env;
    use std::process::id;

    use super::*;
    use crate::program::put_script;
    use crate::updates::{releases, serve_packages};

    /// A folder with version 0.1.0 and its licenses in it.
    fn installed(name: &str) -> (PathBuf, Place) {
        let folder = env::temp_dir().join(format!("place-{name}-{}", id()));
        let program = folder.join("Kibitz.app/Contents/MacOS/kibitz");
        let licenses = program.with_file_name("licenses");
        fs::create_dir_all(&licenses).expect("a folder");
        fs::write(licenses.join("Kibitz.txt"), "0.1.0").expect("a file");
        put_script(&program, "echo kibitz 0.1.0");
        let place = Place::of(&program).expect("a place");
        (folder, place)
    }

    /// The package that GitHub lists for version 0.2.0.
    fn listed(package: Vec<u8>) -> Package {
        let mut out = releases(&serve_packages(&[("0.2.0", Some(package))])).expect("a list");
        out.remove(0).package.expect("a package")
    }

    fn version_in(place: &Place) -> String {
        version_of(&program_in(&place.0)).expect("a version").to_string()
    }

    #[test]
    fn a_package_takes_the_place_of_the_program() {
        let (folder, place) = installed("whole");
        // Whoever starts the app through a link gets the new version too.
        let link = folder.join("link");
        std::os::unix::fs::symlink(program_in(&place.0), &link).expect("a link");
        assert_eq!(Place::of(&link), Some(place.clone()));

        let licenses = program_in(&place.0).with_file_name("licenses");
        fs::write(licenses.join("Other.txt"), "of another program").expect("a file");

        let mut shares = Vec::new();
        let package = listed(pack("0.2.0", "echo kibitz 0.2.0"));
        place.install(&package, &Version::new(0, 2, 0), 0, |share| shares.push(share)).expect("an installation");
        assert_eq!(version_in(&place), "0.2.0");
        assert_eq!(version_of(&link).expect("a version"), Version::new(0, 2, 0));
        assert!(shares.is_sorted() && shares.last() == Some(&1.0), "{shares:?}");
        if cfg!(target_os = "linux") {
            assert_eq!(fs::read_to_string(licenses.join("Kibitz.txt")).expect("a file"), "0.2.0");
            assert!(licenses.join("Other.txt").exists());
        }
        place.tidy();
        assert!(!place.workshop().exists());
        fs::remove_dir_all(folder).expect("cleaned up");
    }

    #[test]
    fn a_failed_installation_changes_nothing() {
        let (folder, place) = installed("failed");
        let good = listed(pack("0.2.0", "echo kibitz 0.2.0"));
        let fails = |package: &Package, floor: u64, problem: &str| {
            // What another attempt has left there is no obstacle.
            fs::create_dir_all(place.workshop().join("unpacked")).expect("a folder");
            let failed = place.install(package, &Version::new(0, 2, 0), floor, |_| {}).expect_err(problem);
            assert_eq!(failed.to_string(), problem);
            assert_eq!(version_in(&place), "0.1.0", "{problem}");
            if floor == 0 {
                assert!(!place.workshop().exists(), "{problem}");
            }
        };
        fails(&good, u64::MAX, "Less than 18446744073 GB would stay free");
        fails(&Package { address: "http://127.0.0.1:9".to_owned(), ..good.clone() }, 0, "GitHub does not answer");
        for package in [
            Package { hash: "0".repeat(64), ..good.clone() },
            Package { size: good.size - 1, ..good.clone() },
            Package { size: good.size + 1, ..good.clone() },
        ] {
            fails(&package, 0, "The download is damaged");
        }
        fails(&listed(b"no package".to_vec()), 0, "The package cannot be unpacked");
        fails(&listed(pack("0.2.0", "exit 1")), 0, "Version 0.2.0 does not run on this system");
        let other = listed(pack("0.2.0", "echo kibitz 0.3.0"));
        fails(&other, 0, "The package of version 0.2.0 holds version 0.3.0");
        fs::remove_dir_all(folder).expect("cleaned up");
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn a_bundle_for_a_later_system_is_refused() {
        let (folder, place) = installed("later");
        let problem = |least: &str| {
            let mut plutil = std::process::Command::new("/usr/bin/plutil");
            let about = place.0.join("Contents/Info.plist");
            plutil.args(["-create", "xml1"]).arg(&about);
            assert!(plutil.status().expect("plutil").success());
            let mut plutil = std::process::Command::new("/usr/bin/plutil");
            plutil.args(["-insert", "LSMinimumSystemVersion", "-string", least]).arg(&about);
            assert!(plutil.status().expect("plutil").success());
            ensure_system_opens(&place.0, &Version::new(0, 2, 0)).err().map(|error| error.to_string())
        };
        assert_eq!(problem("13.0"), None);
        assert_eq!(problem("99.0").as_deref(), Some("Version 0.2.0 needs macOS 99.0"));
        fs::remove_dir_all(folder).expect("cleaned up");
    }

    #[test]
    fn a_package_manager_keeps_its_copies() {
        let folder = env::temp_dir().join(format!("place-managed-{}", id()));
        for (kept_in, is_managed) in [("Applications", false), ("Nix Apps", true), ("Home Manager Apps", true)] {
            let program = folder.join(kept_in).join("Kibitz.app/Contents/MacOS/kibitz");
            fs::create_dir_all(program.parent().expect("a folder")).expect("a folder");
            put_script(&program, "echo kibitz 0.1.0");
            assert_eq!(Place::of(&program).is_none(), is_managed, "{kept_in}");
        }
        assert_eq!(Place::of(Path::new("/bin/sh")), None, "nobody but root can write there");
        assert_eq!(Place::of(&folder.join("kibitz")), None, "it is gone");
        fs::remove_dir_all(folder).expect("cleaned up");
    }
}
