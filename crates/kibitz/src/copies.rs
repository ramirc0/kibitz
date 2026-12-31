//! Copies of a stream that are open for so short that the ads of a break have not reached them.
//!
//! Twitch gives a viewer who is signed in the stream itself for the first seconds of a new session, also in the middle
//! of an ad break. The playlist of each one has the last half minute too, so nothing is missing between two copies.

use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use player::access::AccessToken;
use player::hls::{self, MediaPlaylist};

/// How long to do without copies after one began with an ad.
const RETRY: Duration = Duration::from_secs(10);

/// Follows a stream through an ad break from copy to copy.
#[derive(Default)]
pub struct FreshCopies {
    /// The playlist of the copy that had no ad yet.
    url: Option<String>,
    /// What Twitch gave for the first copy of the break. The others open with it too.
    permit: Option<AccessToken>,
    failed: Option<Instant>,
    /// How many were opened since the break began.
    pub opened: u32,
}

impl FreshCopies {
    /// Whether the newest playlist is from one.
    pub fn are_used(&self) -> bool {
        self.url.is_some()
    }

    /// Whether they may help, because they did not fail a moment ago.
    pub fn are_worth_asking(&self) -> bool {
        self.failed.is_none_or(|failed| failed.elapsed() > RETRY)
    }

    /// Forgets the copy once the break is over. Later it would have ads of its own.
    pub fn leave(&mut self) {
        *self = Self::default();
    }

    /// What the stream has now. `open` starts a session and returns the address of its playlist, `fetch` gets one.
    /// `open` also gets the permit of the copies before, or leaves one for those that follow.
    ///
    /// # Errors
    ///
    /// Fails if no copy opens, or if a new one begins with an ad.
    pub fn playlist(
        &mut self,
        open: impl FnOnce(&mut Option<AccessToken>) -> Result<String>,
        mut fetch: impl FnMut(&str) -> Result<String>,
    ) -> Result<MediaPlaylist> {
        let mut look = |url: &str| fetch(url).map(|text| hls::parse_media(&text, url));
        if let Some(url) = &self.url {
            match look(url) {
                Ok(playlist) if is_free_of_ads(&playlist) => return Ok(playlist),
                _ => self.url = None,
            }
        }
        self.opened += 1;
        let result = open(&mut self.permit).and_then(|url| {
            let playlist = look(&url)?;
            if !is_free_of_ads(&playlist) {
                bail!("a new copy has ads");
            }
            Ok((url, playlist))
        });
        match result {
            Ok((url, playlist)) => {
                self.url = Some(url);
                Ok(playlist)
            }
            Err(error) => {
                (self.permit, self.failed) = (None, Some(Instant::now()));
                Err(error)
            }
        }
    }
}

/// Whether a playlist has something, and no ad.
pub fn is_free_of_ads(playlist: &MediaPlaylist) -> bool {
    let mut complete = playlist.segments.iter().filter(|segment| !segment.prefetch).peekable();
    complete.peek().is_some() && complete.all(|segment| segment.is_live_content())
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use anyhow::Context;

    use super::*;

    fn playlist(titles: &[&str]) -> String {
        let segments = titles.iter().enumerate().map(|(number, title)| format!("#EXTINF:2.000,{title}\n{number}.ts\n"));
        "#EXTM3U\n".to_owned() + &segments.collect::<String>()
    }

    #[test]
    fn the_next_copy_opens_when_ads_reach_this_one() {
        let (mut copies, opened) = (FreshCopies::default(), Cell::new(0));
        let permit = || AccessToken { value: "once".to_owned(), signature: String::new() };
        let open = |known: &mut Option<AccessToken>| {
            assert_eq!(known.is_some(), opened.get() > 0, "one permit for the whole break");
            *known = Some(permit());
            opened.set(opened.get() + 1);
            Ok(format!("https://example.com/{}", opened.get()))
        };
        // The ads of the break reach the first copy only.
        let has_ads = Cell::new(false);
        let fetch = |url: &str| {
            let is_late = has_ads.get() && url.ends_with("/1");
            Ok(playlist(if is_late { &["live", "Amazon|1"] } else { &["live", "live"] }))
        };
        for (late, wanted) in [(false, 1), (false, 1), (true, 2), (true, 2)] {
            has_ads.set(late);
            let now = copies.playlist(open, fetch).expect("a copy");
            assert_eq!((now.segments.len(), opened.get()), (2, wanted));
        }
    }

    #[test]
    fn a_new_copy_with_ads_is_no_help() {
        let mut copies = FreshCopies::default();
        assert!(copies.are_worth_asking());
        assert!(copies.playlist(|_| Ok("https://example.com/1".to_owned()), |_| Ok(playlist(&["Amazon|1"]))).is_err());
        assert!(!copies.are_worth_asking());
        copies.leave();
        assert!(copies.are_worth_asking());
        assert!(copies.playlist(|_| None.context("offline"), |_| Ok(playlist(&["live"]))).is_err());
        assert!(copies.playlist(|_| Ok(String::new()), |_| Ok(playlist(&[]))).is_err(), "nothing to play");
    }
}
