//! New versions of the app, which GitHub has.

use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use reqwest::blocking::{Client, Response};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::live::give_way_to_video;

/// Where GitHub lists the versions. A test brings a list of its own.
pub const RELEASES: &str =
    if cfg!(test) { "http://127.0.0.1:9" } else { "https://api.github.com/repos/ramirc0/kibitz/releases?per_page=10" };

/// How the name of the package for this computer ends, if there is one.
const PACKAGE: Option<&str> = if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    Some("-x86_64-linux.tar.zst")
} else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    Some("-arm64-macos.zip")
} else {
    None
};

/// How long GitHub may be silent.
const PATIENCE: Duration = Duration::from_secs(30);

/// What is said when GitHub is silent for longer, or says something else.
const NO_ANSWER: &str = "GitHub does not answer";

/// Bytes of a package that come at once. Before each part, video goes first.
const PART: u64 = 256 * 1024;

/// How long a part waits for video. On a slow line, a package comes with at least 1 Mbps.
const LONGEST_WAIT: Duration = Duration::from_secs(2);

/// A version that is out.
#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    /// Its number.
    pub version: Version,
    /// Whether it is only a change on the way to the next release.
    pub is_change: bool,
    /// The package for this computer.
    pub package: Option<Package>,
}

/// A file with everything that belongs to a version.
#[derive(Clone, Debug, PartialEq)]
pub struct Package {
    /// Where it can be downloaded.
    pub address: String,
    /// How many bytes it has.
    pub size: u64,
    /// The SHA-256 of these bytes, in small hexadecimal digits.
    pub hash: String,
}

/// A release as GitHub describes it.
#[derive(Deserialize)]
struct Described {
    tag_name: String,
    prerelease: bool,
    assets: Vec<Asset>,
}

/// A file of a release as GitHub describes it.
#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    size: u64,
    digest: Option<String>,
}

impl Described {
    fn read(self) -> Option<Release> {
        let version: Version = self.tag_name.strip_prefix('v')?.parse().ok()?;
        let asset = self.assets.into_iter().find(|asset| PACKAGE.is_some_and(|end| asset.name.ends_with(end)));
        let package = asset.and_then(|Asset { browser_download_url: address, size, digest, .. }| {
            Some(Package { address, size, hash: digest?.strip_prefix("sha256:")?.to_owned() })
        });
        Some(Release { is_change: self.prerelease || !version.pre.is_empty(), version, package })
    }
}

impl Package {
    /// Writes the package into a new file. `progress` hears the share that has arrived.
    ///
    /// # Errors
    ///
    /// Fails if other bytes arrive than those that were listed, or if they cannot be written.
    pub fn download(&self, file: &Path, mut progress: impl FnMut(f32)) -> Result<()> {
        let mut answer = client()?.get(&self.address).send().and_then(Response::error_for_status).context(NO_ANSWER)?;
        let mut file = File::create_new(file)?;
        let (mut hash, mut arrived, mut part) = (Sha256::new(), 0, Vec::new());
        while arrived <= self.size {
            give_way_to_video(LONGEST_WAIT);
            part.clear();
            let count = answer.by_ref().take(PART).read_to_end(&mut part).context("The download broke off")?;
            if count == 0 {
                break;
            }
            hash.update(&part);
            file.write_all(&part)?;
            arrived += count as u64;
            progress(arrived as f32 / self.size as f32);
        }
        ensure!(arrived == self.size && in_digits(&hash.finalize()) == self.hash, "The download is damaged");
        Ok(())
    }
}

fn in_digits(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Asks GitHub, which learns nothing about the viewer. It refuses a request without the name of a program.
fn client() -> Result<Client> {
    Ok(Client::builder().user_agent("kibitz").https_only(!cfg!(test)).timeout(PATIENCE).build()?)
}

/// The versions that are out.
///
/// # Errors
///
/// Fails if the list does not come, or if something else does.
pub fn releases(address: &str) -> Result<Vec<Release>> {
    let answer = client()?.get(address).send().and_then(Response::error_for_status).and_then(Response::json);
    let described: Vec<Described> = answer.context(NO_ANSWER)?;
    Ok(described.into_iter().filter_map(Described::read).collect())
}

/// The newest version. Only who takes every change gets those between two releases.
pub fn newest(releases: &[Release], takes_every_change: bool) -> Option<&Release> {
    let wanted = releases.iter().filter(|release| takes_every_change || !release.is_change);
    wanted.max_by_key(|release| &release.version)
}

/// The page that says what is new in a version. A change has none of its own for long, because the next one replaces it.
pub fn page_of(version: &Version) -> String {
    let releases = "https://github.com/ramirc0/kibitz/releases";
    if version.pre.is_empty() { format!("{releases}/tag/v{version}") } else { releases.to_owned() }
}

/// Lists these versions as GitHub does. Those with a dash are changes. Returns the address.
#[cfg(test)]
pub fn serve_releases(versions: &[&str]) -> String {
    serve_packages(&versions.iter().map(|version| (*version, None)).collect::<Vec<_>>())
}

/// Like [`serve_releases`], and also has packages for this computer.
#[cfg(test)]
pub fn serve_packages(versions: &[(&str, Option<Vec<u8>>)]) -> String {
    let described = versions.iter().map(|(version, package)| {
        let assets = package.iter().map(|package| {
            let (size, digest) = (package.len(), format!("sha256:{}", in_digits(&Sha256::digest(package))));
            let package = package.clone();
            let address = crate::server::serve(move |_, connection| {
                crate::server::send(connection, "200 OK", &package, 1);
            });
            let name = format!("kibitz-{version}{}", PACKAGE.expect("a package"));
            serde_json::json!({ "name": name, "size": size, "digest": digest, "browser_download_url": address })
        });
        let others = serde_json::json!({
            "name": "other.txt", "size": 1, "digest": null, "browser_download_url": "http://127.0.0.1:9",
        });
        let (tag, is_change) = (format!("v{version}"), version.contains('-'));
        let assets: Vec<_> = [others].into_iter().chain(assets).collect();
        serde_json::json!({ "tag_name": tag, "prerelease": is_change, "assets": assets })
    });
    let listed = serde_json::Value::from_iter(described).to_string();
    crate::server::serve(move |_, connection| crate::server::send(connection, "200 OK", listed.as_bytes(), 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::{send, serve};

    #[test]
    fn the_list_has_every_version_with_a_number() {
        let listed = releases(&serve_releases(&["0.3.1-dev.7", "0.3.0", "nightly", "0.2.0"])).expect("a list");
        let listed: Vec<_> = listed.iter().map(|release| (release.version.to_string(), release.is_change)).collect();
        assert_eq!(
            listed,
            [("0.3.1-dev.7".to_owned(), true), ("0.3.0".to_owned(), false), ("0.2.0".to_owned(), false)]
        );
    }

    #[test]
    fn a_change_is_only_for_those_who_take_all() {
        let out = ["0.3.1-dev.9", "0.3.1-dev.10", "0.3.0", "0.2.9"].map(|version| Release {
            version: version.parse().expect("a version"),
            is_change: version.contains('-'),
            package: None,
        });
        let newest = |takes_every_change| newest(&out, takes_every_change).map(|release| release.version.to_string());
        assert_eq!(newest(true).as_deref(), Some("0.3.1-dev.10"));
        assert_eq!(newest(false).as_deref(), Some("0.3.0"));
        let [change, _, release, _] = out.map(|release| page_of(&release.version));
        assert!(change.ends_with("/releases") && release.ends_with("/releases/tag/v0.3.0"), "{change} {release}");
    }

    #[test]
    fn a_version_before_its_release_is_a_change() {
        for (tag, is_marked, is_change) in
            [("v0.3.0-rc.1", false, true), ("v0.3.0", false, false), ("v0.3.0", true, true)]
        {
            let described = serde_json::json!({ "tag_name": tag, "prerelease": is_marked, "assets": [] });
            let described: Described = serde_json::from_value(described).expect("a release");
            assert_eq!(described.read().expect("a version").is_change, is_change, "{tag}");
        }
    }

    #[test]
    fn an_answer_that_is_no_list_is_an_error() {
        for (status, answer) in [("403 Forbidden", "[]"), ("200 OK", "<html>"), ("200 OK", r#"{"message": "moved"}"#)] {
            let address = serve(move |_, connection| send(connection, status, answer.as_bytes(), 1));
            assert_eq!(releases(&address).expect_err(answer).to_string(), "GitHub does not answer");
        }
        assert!(releases(RELEASES).is_err(), "a test does not reach GitHub");
    }
}
