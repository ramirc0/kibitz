//! New versions of the app, which GitHub has.

use std::time::Duration;

use anyhow::{Context, Result};
use reqwest::blocking::{Client, Response};
use semver::Version;
use serde::Deserialize;

/// Where GitHub lists the versions. A test brings a list of its own.
pub const RELEASES: &str =
    if cfg!(test) { "http://127.0.0.1:9" } else { "https://api.github.com/repos/ramirc0/kibitz/releases?per_page=10" };

/// How long GitHub may be silent.
const PATIENCE: Duration = Duration::from_secs(30);

/// A version that is out.
#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    /// Its number.
    pub version: Version,
    /// Whether it is only a change on the way to the next release.
    pub is_change: bool,
}

/// A release as GitHub describes it.
#[derive(Deserialize)]
struct Described {
    tag_name: String,
    prerelease: bool,
}

impl Described {
    fn read(self) -> Option<Release> {
        let version = self.tag_name.strip_prefix('v')?.parse().ok()?;
        Some(Release { version, is_change: self.prerelease })
    }
}

/// The versions that are out. GitHub learns nothing about the viewer.
///
/// # Errors
///
/// Fails if the list does not come, or if something else does.
pub fn releases(address: &str) -> Result<Vec<Release>> {
    // GitHub refuses a request without the name of a program.
    let client = Client::builder().user_agent("kibitz").https_only(!cfg!(test)).timeout(PATIENCE).build()?;
    let answer = client.get(address).send().and_then(Response::error_for_status).and_then(Response::json);
    let described: Vec<Described> = answer.context("GitHub does not answer")?;
    Ok(described.into_iter().filter_map(Described::read).collect())
}

/// The page that says what is new in a version.
pub fn page_of(version: &Version) -> String {
    format!("https://github.com/ramirc0/kibitz/releases/tag/v{version}")
}

/// Lists these versions as GitHub does. Those with a dash are changes. Returns the address.
#[cfg(test)]
pub fn serve_releases(versions: &[&str]) -> String {
    let described = versions.iter().map(|version| {
        let (tag, is_change) = (format!("v{version}"), version.contains('-'));
        serde_json::json!({ "tag_name": tag, "prerelease": is_change, "draft": false })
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
    fn an_answer_that_is_no_list_is_an_error() {
        for (status, answer) in [("403 Forbidden", "[]"), ("200 OK", "<html>"), ("200 OK", r#"{"message": "moved"}"#)] {
            let address = serve(move |_, connection| send(connection, status, answer.as_bytes(), 1));
            assert_eq!(releases(&address).expect_err(answer).to_string(), "GitHub does not answer");
        }
        assert!(releases(RELEASES).is_err(), "a test does not reach GitHub");
    }
}
