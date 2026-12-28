//! Live channels on Twitch: which qualities they offer, and following one of them.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use player::access::{self, PlaybackAuth};
use player::adblock::{AdBlocker, AdStatus};
use player::hls::{self, MediaPlaylist, Variant};
use reqwest::blocking::Client;

use crate::moment::Moment;
use crate::segment::{Segment, Shelf, Trouble};
use crate::source::Quality;

/// Seconds between two looks at a playlist. Twitch adds a segment every two seconds.
const PLAYLIST_INTERVAL: f64 = 1.0;

/// Refused requests in a row after which a stream counts as over.
const PATIENCE: u32 = 5;

/// Height of the copies without ads that Twitch gives to small players.
const SMALL_COPY: u32 = 360;

/// Seconds by which two segments may overlap, because dates are rounded and ad breaks shift them.
const OVERLAP: f64 = 0.25;

/// Seconds of a stream to start with. The picture is about this far behind the newest segment.
const HEAD_START: f64 = 14.0;

/// How long a session waits for the keyring, which the viewer may have to unlock first.
const KEYRING_PATIENCE: Duration = Duration::from_secs(5);

/// The token of the website, with which Twitch offers more than 1080p.
#[derive(Default)]
struct WebsiteToken {
    token: Option<String>,
    /// Whether the keyring still has to answer.
    is_expected: bool,
}

static WEBSITE_TOKEN: Mutex<WebsiteToken> = Mutex::new(WebsiteToken { token: None, is_expected: false });
static WEBSITE_TOKEN_ARRIVED: Condvar = Condvar::new();

/// Lets new sessions wait a moment for the token of the website.
pub fn expect_website_token() {
    WEBSITE_TOKEN.lock().unwrap_or_else(PoisonError::into_inner).is_expected = true;
}

/// Lets new sessions use this token of the website, or none.
pub fn use_website_token(token: Option<String>) {
    *WEBSITE_TOKEN.lock().unwrap_or_else(PoisonError::into_inner) = WebsiteToken { token, is_expected: false };
    WEBSITE_TOKEN_ARRIVED.notify_all();
}

fn website_token() -> Option<PlaybackAuth> {
    let known = WEBSITE_TOKEN.lock().unwrap_or_else(PoisonError::into_inner);
    let waited = WEBSITE_TOKEN_ARRIVED.wait_timeout_while(known, KEYRING_PATIENCE, |known| known.is_expected);
    let token = waited.unwrap_or_else(PoisonError::into_inner).0.token.clone()?;
    Some(PlaybackAuth { client_id: access::WEB_CLIENT_ID.to_owned(), token })
}

/// A session that Twitch opened for one channel.
pub struct Session {
    channel: String,
    client: Client,
    device: String,
    parameters: Vec<(String, String)>,
    /// The qualities on offer, the best one first.
    variants: Vec<Variant>,
}

impl Session {
    /// Asks Twitch for the stream of `channel`.
    pub fn open(channel: &str) -> Result<Self> {
        let client = access::http_client();
        let parameters = access::usher_params();
        let device = access::random_device_id();
        let account = website_token();
        // As an embedded player, a clean copy is often there at once. Only the website gets more than 1080p.
        let player = if account.is_some() { "site" } else { "embed" };
        let token = access::live_access_token(&client, &device, channel, player, account.as_slice())?;
        let url = access::live_master_url(channel, &parameters, &token);
        let answer = client.get(&url).send().map_err(reqwest::Error::without_url)?;
        if !answer.status().is_success() {
            bail!("Twitch answered {}", answer.status());
        }
        let mut variants = hls::parse_master(&answer.text()?, &url);
        variants.retain(|variant| !variant.is_audio_only());
        if variants.is_empty() {
            bail!("no picture on offer");
        }
        Ok(Self { channel: channel.to_owned(), client, device, parameters, variants })
    }

    /// What Twitch offers for this quality. Channels without 360p use the smallest quality above it.
    fn variant(&self, quality: Quality) -> &Variant {
        chosen(&self.variants, quality, |variant| variant.resolution.map_or(0, |(_, height)| height))
    }

    /// Puts the segments of one quality on `shelf` until the stream ends or `ended` is set.
    ///
    /// It begins with the segment that holds `from`, or else with the last ones that the playlist has.
    pub fn follow(&self, quality: Quality, shelf: &Shelf, from: Option<Moment>, ended: &AtomicBool) -> Result<()> {
        let variant = self.variant(quality);
        let mut blocker = AdBlocker::new(true, &self.channel, self.parameters.clone(), self.device.clone(), Vec::new());
        blocker.set_target_variant(variant);
        Feed { session: self, blocker, variant, shelf, next: from, head: None, ended }.run()
    }
}

/// The one of `variants` for this quality. The best one comes first.
fn chosen<T>(variants: &[T], quality: Quality, lines: impl Fn(&T) -> u32) -> &T {
    let best = &variants[0];
    match quality {
        Quality::UpTo(most) => {
            let smallest = || variants.iter().min_by_key(|variant| lines(variant));
            variants.iter().find(|variant| lines(variant) <= most).or_else(smallest).unwrap_or(best)
        }
        Quality::Warm => {
            let large_enough = variants.iter().filter(|variant| lines(variant) >= 360);
            large_enough.min_by_key(|variant| lines(variant)).unwrap_or(best)
        }
    }
}

/// The start that every segment of an fMP4 stream needs, and where it came from.
struct Head {
    url: String,
    bytes: Vec<u8>,
}

/// Brings the segments of one quality from Twitch to a shelf.
struct Feed<'a> {
    session: &'a Session,
    blocker: AdBlocker,
    variant: &'a Variant,
    shelf: &'a Shelf,
    /// Where the next segment starts. Segments that end before it are left out.
    next: Option<Moment>,
    head: Option<Head>,
    ended: &'a AtomicBool,
}

impl Feed<'_> {
    fn run(mut self) -> Result<()> {
        let mut refusals = 0;
        let mut lost = None;
        while !self.ended.load(Ordering::Relaxed) {
            let started = Instant::now();
            match self.catch_up() {
                Ok(true) => {
                    self.shelf.note_trouble(Some(Trouble::Over));
                    return Ok(());
                }
                Ok(false) => {
                    (refusals, lost) = (0, None);
                    self.shelf.note_trouble(self.ad_trouble());
                    self.shelf.begin();
                }
                Err(error) if refusals == PATIENCE => return Err(error),
                Err(error) => {
                    // Without a connection, the stream may well go on.
                    refusals += u32::from(!is_unreachable(&error));
                    self.shelf.note_trouble(Some(Trouble::Lost(*lost.get_or_insert(started))));
                    log::info!("{} in {}: {error:#}", self.session.channel, self.variant.name);
                }
            }
            let rest = PLAYLIST_INTERVAL - started.elapsed().as_secs_f64();
            thread::sleep(Duration::from_secs_f64(rest.max(0.0)));
        }
        Ok(())
    }

    /// Fetches the segments that are new in the playlist. Says whether the stream is over.
    fn catch_up(&mut self) -> Result<bool> {
        let asked = Instant::now();
        let playlist = self.playlist()?;
        let listed = asked.elapsed().as_secs_f64();
        for (start, segment) in new_segments(&playlist, self.next) {
            let asked = Instant::now();
            let mut bytes = self.head(segment.map.as_deref())?;
            bytes.extend(self.fetch(&segment.url)?);
            if self.ended.load(Ordering::Relaxed) {
                break;
            }
            self.next = Some(start + segment.duration);
            self.note_arrival(start + segment.duration, segment.duration, listed, asked.elapsed().as_secs_f64());
            match Segment::read(bytes, start, segment.duration) {
                Ok(segment) => self.shelf.put(segment),
                // Twitch sends segments without a picture when a stream breaks off.
                Err(error) => log::info!("a segment of {} cannot be read: {error:#}", self.session.channel),
            }
        }
        Ok(playlist.end_list)
    }

    /// The playlist as it is now, without ads.
    fn playlist(&mut self) -> Result<MediaPlaylist> {
        let text = String::from_utf8(self.fetch(&self.variant.url)?)?;
        let before = self.blocker.status.clone();
        let text = self.blocker.process(&self.session.client, text);
        self.note_ads(&before);
        let mut playlist = hls::parse_media(&text, &self.variant.url);
        if self.blocker.status.using_archive {
            let (folder, _) = playlist.segments.last().and_then(|last| last.url.rsplit_once('/')).context("no copy")?;
            let archive = self.fetch(&format!("{folder}/index-dvr.m3u8"))?;
            date_archive(&mut playlist, &String::from_utf8(archive)?);
        }
        Ok(playlist)
    }

    /// What the viewer has to know about an ad break.
    fn ad_trouble(&self) -> Option<Trouble> {
        let AdStatus { showing_ad, backup_player_type, using_archive, .. } = &self.blocker.status;
        let is_large = self.variant.resolution.is_some_and(|(_, height)| height > SMALL_COPY);
        match backup_player_type.as_deref() {
            _ if !showing_ad || *using_archive => None,
            None => Some(Trouble::NoCopy),
            Some("autoplay" | "picture-by-picture") if is_large => Some(Trouble::SmallCopy),
            Some(_) => None,
        }
    }

    /// Logs how late a segment came, and how long its playlist and the segment itself took to load.
    fn note_arrival(&self, end: Moment, duration: f64, listed: f64, loaded: f64) {
        let late = Moment(chrono::Utc::now().timestamp_micros()) - end;
        let level = if listed + loaded > 1.0 { log::Level::Info } else { log::Level::Debug };
        log::log!(
            level,
            "{} in {}: {duration:.1} s of video came {late:.1} s after their end. Playlist {listed:.2} s, segment {loaded:.2} s",
            self.session.channel,
            self.variant.name
        );
    }

    /// Logs when an ad break begins, changes or ends.
    fn note_ads(&self, before: &AdStatus) {
        let now = &self.blocker.status;
        if (now.showing_ad, &now.backup_player_type) != (before.showing_ad, &before.backup_player_type) {
            log::info!("{} in {}: ads {now:?}", self.session.channel, self.variant.name);
        }
    }

    /// The start of an fMP4 stream, which is fetched once.
    fn head(&mut self, url: Option<&str>) -> Result<Vec<u8>> {
        let Some(url) = url else {
            return Ok(Vec::new());
        };
        if self.head.as_ref().is_none_or(|head| head.url != url) {
            self.head = Some(Head { url: url.to_owned(), bytes: self.fetch(url)? });
        }
        Ok(self.head.as_ref().map(|head| head.bytes.clone()).unwrap_or_default())
    }

    fn fetch(&self, url: &str) -> Result<Vec<u8>> {
        let answer = self.session.client.get(url).send().and_then(|answer| answer.error_for_status()?.bytes());
        // The addresses are signed, so they stay out of the log.
        Ok(answer.map_err(reqwest::Error::without_url)?.to_vec())
    }
}

/// Whether a request got no answer at all.
fn is_unreachable(error: &anyhow::Error) -> bool {
    error.downcast_ref::<reqwest::Error>().is_some_and(|error| error.status().is_none())
}

/// Gives the segments of an ad-free copy their dates back, which the ad blocker takes away.
///
/// The copy is the end of `archive`, the recording that Twitch makes while a channel is live. Some archives have no
/// dates. They say when their last segment was added, which is within a second of its end.
fn date_archive(copy: &mut MediaPlaylist, archive: &str) {
    let updated = archive.lines().find_map(|line| line.strip_prefix("#ID3-EQUIV-TDTG:"));
    let updated = updated.and_then(|time| chrono::NaiveDateTime::parse_from_str(time, "%Y-%m-%dT%H:%M:%S").ok());
    let mut end = updated.map(|time| time.and_utc().timestamp() as f64);
    let segments = hls::parse_media(archive, "https://example.com/").segments;
    for (segment, original) in copy.segments.iter_mut().rev().zip(segments.iter().rev()) {
        segment.program_date_time = original.program_date_time.or(end.map(|end| end - segment.duration));
        end = segment.program_date_time;
    }
}

/// The complete segments from `next` on, with the moments at which they start.
fn new_segments(playlist: &MediaPlaylist, next: Option<Moment>) -> Vec<(Moment, &hls::Segment)> {
    let complete: Vec<_> = playlist
        .segments
        .iter()
        .filter(|segment| !segment.prefetch && (!segment.fmp4 || segment.is_live_content()))
        .filter_map(|segment| {
            let start = segment.program_date_time?;
            Some((Moment((start * 1e6).round() as i64), segment))
        })
        .collect();
    match next {
        Some(next) => {
            complete.into_iter().filter(|(start, segment)| *start + (segment.duration - OVERLAP) > next).collect()
        }
        None => {
            let mut length = 0.0;
            let mut newest: Vec<_> = complete.into_iter().rev().collect();
            newest.truncate(
                newest
                    .iter()
                    .take_while(|(_, segment)| {
                        length += segment.duration;
                        length - segment.duration < HEAD_START
                    })
                    .count(),
            );
            newest.reverse();
            newest
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn playlist() -> MediaPlaylist {
        let segments: String = (0..5)
            .map(|index| {
                let second = index * 2;
                format!("#EXT-X-PROGRAM-DATE-TIME:1970-01-01T00:00:0{second}.000Z\n#EXTINF:2.000,live\n{index}.ts\n")
            })
            .collect();
        hls::parse_media(&format!("#EXTM3U\n{segments}#EXT-X-TWITCH-PREFETCH:5.ts\n"), "https://example.com/")
    }

    fn starts(next: Option<Moment>) -> Vec<i64> {
        new_segments(&playlist(), next).iter().map(|(start, _)| start.0 / 1_000_000).collect()
    }

    /// The starts of the two newest segments in a copy of an archive of three segments, ten seconds each.
    fn starts_in_archive(dates: bool) -> Vec<i64> {
        let segments: String = (0..3)
            .map(|index| {
                let date = format!("#EXT-X-PROGRAM-DATE-TIME:1970-01-01T00:01:{index}0.000Z\n");
                format!("{}#EXTINF:10.000,\n{index}.ts\n", if dates { &date } else { "" })
            })
            .collect();
        let archive = format!("#EXTM3U\n#ID3-EQUIV-TDTG:1970-01-01T00:01:30\n{segments}");
        let copy = "#EXTM3U\n#EXTINF:10.000,live\n1.ts\n#EXTINF:10.000,live\n2.ts\n";
        let mut copy = hls::parse_media(copy, "https://example.com/");
        date_archive(&mut copy, &archive);
        new_segments(&copy, Some(Moment(0))).iter().map(|(start, _)| start.0 / 1_000_000).collect()
    }

    #[test]
    fn a_channel_without_the_wanted_quality_sends_the_closest_smaller_one() {
        let lines = |quality, offer: &[u32]| *chosen(offer, quality, |lines| *lines);
        let usual = [1080, 720, 480, 360, 160];
        assert_eq!(lines(Quality::BEST, &usual), 1080);
        assert_eq!(lines(Quality::UpTo(720), &[1440, 1080, 480, 360]), 480);
        assert_eq!(lines(Quality::UpTo(480), &[1080, 720]), 720);
        assert_eq!((lines(Quality::Warm, &usual), lines(Quality::Warm, &[1080, 720])), (360, 720));
    }

    #[test]
    fn a_missing_connection_is_no_refusal() {
        // Nothing listens on this port.
        let error = access::http_client().get("http://127.0.0.1:9/").send().expect_err("no answer");
        assert!(is_unreachable(&error.into()));
        assert!(!is_unreachable(&anyhow::anyhow!("no copy")));
    }

    #[test]
    fn a_copy_from_the_archive_fits_into_the_timeline() {
        assert_eq!(starts_in_archive(true), [70, 80]);
        assert_eq!(starts_in_archive(false), [70, 80]);
    }

    #[test]
    fn a_new_stream_begins_with_the_last_seconds() {
        assert_eq!(starts(None), [0, 2, 4, 6, 8]);
        let long: String = (0..4)
            .map(|index| {
                format!("#EXT-X-PROGRAM-DATE-TIME:1970-01-01T00:00:{index}0.000Z\n#EXTINF:10.000,live\n{index}.ts\n")
            })
            .collect();
        let long = hls::parse_media(&format!("#EXTM3U\n{long}"), "https://example.com/");
        assert_eq!(new_segments(&long, None).len(), 2);
    }

    #[test]
    fn a_stream_goes_on_where_it_was() {
        assert_eq!(starts(Some(Moment(8_000_000))), [8]);
        assert_eq!(starts(Some(Moment(10_000_000))), [0; 0]);
    }

    #[test]
    fn a_stream_can_begin_with_the_segment_that_holds_a_moment() {
        assert_eq!(starts(Some(Moment(4_100_000))), [4, 6, 8]);
        assert_eq!(starts(Some(Moment(5_500_000))), [4, 6, 8]);
    }
}
