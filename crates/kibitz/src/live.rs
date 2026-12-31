//! Live channels on Twitch: which qualities they offer, and following one of them.

use std::collections::VecDeque;
use std::fmt;
use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use player::access::{self, AccessToken, PlaybackAuth};
use player::adblock::{self, AdBlocker, AdStatus};
use player::hls::{self, MediaPlaylist, Variant};
use reqwest::StatusCode;
use reqwest::blocking::{Client, Response};
use reqwest::header::RANGE;

use crate::copies::{self, FreshCopies};
use crate::downloads::{self, Downloads};
use crate::log_file::Problem;
use crate::moment::Moment;
use crate::segment::{Segment, Shelf, Trouble};
use crate::source::Quality;

/// Seconds between two looks at a playlist. Twitch adds a segment every two seconds.
const PLAYLIST_INTERVAL: f64 = 1.0;

/// Refused requests in a row that a stream survives.
const PATIENCE: u32 = 5;

/// The same while the playlist is refused. The session is over then, and another one takes seconds to help.
const PLAYLIST_PATIENCE: u32 = 1;

/// How long Twitch may be silent before a request starts over. The picture is further behind than that.
const SILENCE: Duration = Duration::from_secs(3);

/// How long the playlist of a stream may take before it is asked for again. Usually it takes less than 0.1 s.
const PLAYLIST_SILENCE: Duration = Duration::from_secs(1);

/// How long a segment may bring nothing before it goes on over another connection. Single connections get stuck while
/// others work.
const SEGMENT_SILENCE: Duration = Duration::from_secs(1);

/// Bytes after which a download looks whether it is still wanted.
const PIECE: u64 = 1 << 16;

/// How long the archive of a channel is left alone after it did not help.
const ARCHIVE_RETRY: Duration = Duration::from_secs(60);

/// How long the archive may take for its next segment. Usually it has one every 10 s.
const ARCHIVE_PATIENCE: Duration = Duration::from_secs(30);

/// How many seconds behind the stream a gap may be for the archive to fill it. Later, the picture stands still there.
const ARCHIVE_REACH: f64 = HEAD_START + 2.0;

/// How many segments of the stream have to follow the ads for a break to be over. The ad blocker waits for as many.
const LIVE_AGAIN: usize = 4;

/// How many playlists without anything new are too many. One comes each second, and most segments have two seconds.
const QUIET_LOOKS: u32 = 5;

/// Looks without anything new after which another session has to help. The archive has not helped by then.
const SILENT_LOOKS: u32 = 12;

/// The same in an ad break and for a recording. A copy can take that long, and a recording can wait.
const SILENT_LOOKS_IN_ADS: u32 = 30;

/// The same close to the stream, where little is in reserve.
const QUIET_LOOKS_CLOSE: u32 = 2;

/// How long a feed keeps a new session, even if that one is quiet too.
const SESSION_RETRY: Duration = Duration::from_secs(10);

/// Seconds by which the dates of an archive can be wrong.
const DATE_ERROR: f64 = 5.0;

/// How often the error of the dates is looked at again while the archive helps.
const DATE_CHECK: Duration = Duration::from_secs(10);

/// Seconds between two segments that follow each other by the clock of the stream, whatever their dates say.
const SAME_CLOCK: f64 = 30.0;

/// How many addresses of segments are remembered. A playlist has fewer.
const SEEN: usize = 60;

/// Missing seconds that a recording looks for in the archive.
const GAP: f64 = 1.0;

/// Height of the copies without ads that Twitch gives to small players.
const SMALL_COPY: u32 = 360;

/// Seconds by which two segments may overlap, because dates are rounded and ad breaks shift them.
const OVERLAP: f64 = 0.25;

/// Seconds by which Twitch lists an ad earlier than it lists the stream after it.
const AD_LEAD: f64 = 5.0;

/// Seconds after a break in which Twitch may still send ads as if they were the stream.
const AD_TAIL: f64 = 30.0;

/// Seconds of a stream to start with. The picture is about this far behind the newest segment.
const HEAD_START: f64 = 16.0;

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

/// What the feeds of all sessions download.
static DOWNLOADS: Downloads = Downloads::new();

/// Whether the viewer sees other copies of a stream during ads. Recordings always have those.
static BLOCKS_ADS: AtomicBool = AtomicBool::new(true);

/// Shows other copies of all streams during ads from now on, or the ads.
pub fn block_ads(blocks: bool) {
    BLOCKS_ADS.store(blocks, Ordering::Relaxed);
}

/// Whether the picture is so close to the stream that the archive always comes too late.
static IS_CLOSE: AtomicBool = AtomicBool::new(false);

/// Follows all streams with so short a delay from now on that nothing can wait for the archive, or not.
///
/// Ads that reach a stream play then, unless there is a token of the website.
pub fn stay_close(is_close: bool) {
    IS_CLOSE.store(is_close, Ordering::Relaxed);
}

/// Asks Twitch over connections of its own, which may be silent for this long.
fn client(patience: Duration) -> Result<Client> {
    Ok(Client::builder().user_agent(access::USER_AGENT).timeout(patience).build()?)
}

/// A session that Twitch opened for one channel.
pub struct Session {
    channel: String,
    client: Client,
    device: String,
    parameters: Vec<(String, String)>,
    /// The qualities on offer, the best one first.
    variants: Vec<Variant>,
    /// Places the segments of all qualities.
    timeline: Mutex<Option<Timeline>>,
}

/// Where the clock of a stream had its zero, and how wrong the dates in its playlist are.
#[derive(Clone, Copy)]
struct Timeline {
    origin: Moment,
    /// Seconds from the date of a segment to its start.
    shift: f64,
    /// Whether the stream itself was encoded long ago, like a repetition.
    is_old: bool,
}

/// What Twitch gives one kind of viewer.
struct Offer {
    /// The best one first, and at least one.
    variants: Vec<Variant>,
    /// Whether this viewer pays for a stream without ads.
    has_no_ads: bool,
    uses_login: bool,
}

impl Offer {
    fn from(
        client: &Client,
        channel: &str,
        parameters: &[(String, String)],
        token: &AccessToken,
        uses_login: bool,
    ) -> Result<Self> {
        let url = access::live_master_url(channel, parameters, token);
        let answer = client.get(&url).send().map_err(reqwest::Error::without_url)?;
        if !answer.status().is_success() {
            bail!("Twitch answered {}", answer.status());
        }
        let mut variants = hls::parse_master(&answer.text()?, &url);
        variants.retain(|variant| !variant.is_audio_only());
        if variants.is_empty() {
            bail!("no picture on offer");
        }
        Ok(Self { variants, has_no_ads: token.value.contains(r#""hide_ads":true"#), uses_login })
    }
}

/// The offer to a viewer who is signed out, unless the one to the website has a better picture or no ads.
fn better_offer(signed_out: Result<Offer>, website: Option<Result<Offer>>) -> Result<Offer> {
    let lines = |offer: &Offer| offer.variants[0].resolution.map_or(0, |(_, height)| height);
    match (signed_out, website) {
        (Ok(signed_out), Some(Ok(website))) if website.has_no_ads || lines(&website) > lines(&signed_out) => {
            Ok(website)
        }
        (Err(_), Some(website)) => website,
        (signed_out, _) => signed_out,
    }
}

impl Session {
    /// Asks Twitch for the stream of `channel`.
    pub fn open(channel: &str) -> Result<Self> {
        let client = client(SILENCE)?;
        let mut parameters = access::usher_params();
        // More than 1080p comes only in the newer formats.
        parameters.retain(|(name, _)| name != "supported_codecs");
        parameters.push(("supported_codecs".to_owned(), "av1,h265,h264".to_owned()));
        let device = access::random_device_id();
        let account = website_token();
        let (signed_out, website) = thread::scope(|scope| {
            // Without the ID of a device, most breaks stay away from an embedded player that was open before.
            let signed_out = scope.spawn(|| {
                let token = access::live_embed_access_token(&client, channel, &[])?;
                Offer::from(&client, channel, &parameters, &token, false)
            });
            let website = account.map(|account| {
                let token = access::live_access_token(&client, &device, channel, "site", &[account])?;
                Offer::from(&client, channel, &parameters, &token, true)
            });
            (signed_out.join().unwrap_or_else(|_| bail!("no answer")), website)
        });
        let Offer { variants, uses_login, .. } = better_offer(signed_out, website)?;
        log::info!("{channel} opened {}", if uses_login { "with the website token" } else { "signed out" });
        Ok(Self { channel: channel.to_owned(), client, device, parameters, variants, timeline: Mutex::default() })
    }

    /// Asks Twitch for the stream again after this session broke. The stream has the same clock there.
    pub fn again(&self) -> Result<Self> {
        Ok(Self::open(&self.channel)?.after(self))
    }

    /// This session, with what `other` knew about the clock of the stream.
    fn after(mut self, other: &Self) -> Self {
        self.timeline = Mutex::new(*other.timeline.lock().unwrap_or_else(PoisonError::into_inner));
        self
    }

    /// What Twitch offers for this quality. Channels without 360p use the smallest quality above it.
    fn variant(&self, quality: Quality) -> &Variant {
        chosen(&self.variants, quality, |variant| variant.resolution.map_or(0, |(_, height)| height))
    }

    /// The archive of the stream that runs now, in the quality of `variant` or the closest one.
    fn archive_url(&self, client: &Client, variant: &Variant) -> Result<String> {
        let id = access::live_recording_archive_id(client, &self.channel)?.context("the channel keeps none")?;
        let token = access::vod_access_token(client, &self.device, &id, website_token().as_slice())?;
        let master = access::vod_master_url(&id, &self.parameters, &token);
        let answer = client.get(&master).send().and_then(Response::error_for_status);
        let mut variants = hls::parse_master(&answer.map_err(reqwest::Error::without_url)?.text()?, &master);
        variants.retain(|variant| !variant.is_audio_only());
        let lines = |variant: &Variant| variant.resolution.map_or(0, |(_, height)| height);
        if variants.is_empty() {
            bail!("no picture on offer");
        }
        Ok(chosen(&variants, Quality::UpTo(lines(variant)), lines).url.clone())
    }

    /// Opens the stream once more and returns its playlist in the quality of `variant`.
    ///
    /// This takes the login only for a quality that needs it.
    fn replacement(&self, client: &Client, variant: &Variant) -> Result<String> {
        if cfg!(test) {
            bail!("a test opens no session");
        }
        let token = access::live_embed_access_token(client, &self.channel, &[])?;
        let offer = Offer::from(client, &self.channel, &self.parameters, &token, false)?;
        let mut variants = offer.variants.into_iter();
        match variants.find(|other| other.resolution == variant.resolution && other.codecs == variant.codecs) {
            Some(same) => Ok(same.url),
            None => self.copy(client, variant, &mut None),
        }
    }

    /// Opens a new session for the viewer and returns its playlist in the quality of `variant`.
    ///
    /// Small copies are those of previews, which stay free of ads. Others get them after a few seconds. One `permit`
    /// is enough for many copies.
    fn copy(&self, client: &Client, variant: &Variant, permit: &mut Option<AccessToken>) -> Result<String> {
        let lines = |variant: &Variant| variant.resolution.map_or(0, |(_, height)| height);
        let player = if lines(variant) > SMALL_COPY { "site" } else { "autoplay" };
        if permit.is_none() {
            let account = website_token().context("nobody is signed in to the website")?;
            let device = access::random_device_id();
            *permit = Some(access::live_access_token(client, &device, &self.channel, player, &[account])?);
        }
        let token = permit.as_ref().context("no permit")?;
        let visit = access::random_play_session_id();
        let url = access::live_backup_master_url(&self.channel, &self.parameters, token, Some(&visit), None);
        let answer = client.get(&url).send().and_then(Response::error_for_status);
        let mut variants = hls::parse_master(&answer.map_err(reqwest::Error::without_url)?.text()?, &url);
        variants.retain(|variant| !variant.is_audio_only());
        let copy = variants.iter().find(|copy| copy.resolution == variant.resolution && copy.codecs == variant.codecs);
        Ok(copy.context("a new copy lacks this quality")?.url.clone())
    }

    /// Finds other copies of `variant` during ads.
    fn blocker(&self, variant: &Variant) -> AdBlocker {
        let mut blocker = AdBlocker::new(true, &self.channel, self.parameters.clone(), self.device.clone(), Vec::new());
        blocker.set_target_variant(variant);
        blocker
    }

    /// Puts the segments of one quality on `shelf` until the stream ends or `ended` is set.
    ///
    /// It begins with the segment that holds `from`, or else with the last ones that the playlist has. It fails when the
    /// session breaks. The stream may go on in another one then.
    pub fn follow(&self, quality: Quality, shelf: &Shelf, from: Option<Moment>, ended: &AtomicBool) -> Result<()> {
        let variant = self.variant(quality);
        let result = Feed {
            session: self,
            client: self.client.clone(),
            hasty: client(SEGMENT_SILENCE)?,
            blocker: self.blocker(variant),
            blocks_ads: &BLOCKS_ADS,
            is_close: &IS_CLOSE,
            downloads: &DOWNLOADS,
            plays_ads: false,
            variant,
            address: variant.url.clone(),
            moved: None,
            shelf,
            next: from,
            head: None,
            seen: VecDeque::new(),
            archive: Archive::default(),
            copies: FreshCopies::default(),
            edge: None,
            wants_best: quality == Quality::Recorded,
            known_shift: None,
            has_playlist: false,
            refusals: 0,
            lost: None,
            looks: 0,
            ended,
        }
        .run();
        if result.is_ok() && !ended.load(Ordering::Relaxed) {
            shelf.note_trouble(Some(Trouble::Over));
        }
        result
    }
}

/// The one of `variants` for this quality. The best one comes first.
fn chosen<T>(variants: &[T], quality: Quality, lines: impl Fn(&T) -> u32) -> &T {
    let best = &variants[0];
    match quality {
        Quality::Recorded => best,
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

/// A session that answers, but brings nothing new. The streamer may be away for a moment.
#[derive(Debug)]
pub struct Silence;

impl fmt::Display for Silence {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("nothing new came")
    }
}

impl std::error::Error for Silence {}

/// The start that every segment of an fMP4 stream needs, and where it came from.
struct Head {
    url: String,
    bytes: Vec<u8>,
}

/// The recording that Twitch makes while a channel is live, if the channel wants one. It has no ads.
#[derive(Default)]
struct Archive {
    /// The playlist in the quality of the stream.
    url: Option<String>,
    /// The address of the last segment that came from there.
    taken: Option<String>,
    /// Since when there is nothing new.
    waits_since: Option<Instant>,
    /// When it did not help.
    failed: Option<Instant>,
    /// Whether the newest playlist is from there.
    is_used: bool,
    /// The seconds that turned out to be missing, whatever the dates in the playlist say.
    found_gap: f64,
    /// When the dates of the stream were compared with its clock.
    checked: Option<Instant>,
}

impl Archive {
    /// Whether it may help, because it did not fail a moment ago.
    fn is_worth_asking(&self) -> bool {
        self.failed.is_none_or(|failed| failed.elapsed() > ARCHIVE_RETRY)
    }

    /// Takes the segments away that came before. Fails once nothing from `next` on has come for too long.
    fn leave_new(&mut self, playlist: &mut MediaPlaylist, next: Option<Moment>) -> Result<()> {
        let taken = playlist.segments.iter().position(|segment| Some(&segment.url) == self.taken.as_ref());
        playlist.segments.drain(..taken.map_or(0, |taken| taken + 1));
        if !new_segments(playlist, next).is_empty() {
            self.waits_since = None;
        } else if self.waits_since.get_or_insert_with(Instant::now).elapsed() > ARCHIVE_PATIENCE {
            bail!("nothing new came");
        }
        Ok(())
    }
}

/// Brings the segments of one quality from Twitch to a shelf.
struct Feed<'a> {
    session: &'a Session,
    client: Client,
    /// The connections that segments come over first. They may be silent only for [`SEGMENT_SILENCE`].
    hasty: Client,
    blocker: AdBlocker,
    blocks_ads: &'a AtomicBool,
    /// Whether nothing can wait for the archive.
    is_close: &'a AtomicBool,
    /// What the feeds of all sessions download.
    downloads: &'a Downloads,
    /// Whether the newest playlist has the ads of Twitch.
    plays_ads: bool,
    variant: &'a Variant,
    /// The playlist, which is that of `variant` until its session goes quiet.
    address: String,
    /// When a new session was last tried.
    moved: Option<Instant>,
    shelf: &'a Shelf,
    /// Where the next segment starts. Segments that end before it are left out.
    next: Option<Moment>,
    head: Option<Head>,
    /// The addresses of the last segments, the newest one at the end. Those of ads have the start too.
    seen: VecDeque<String>,
    archive: Archive,
    copies: FreshCopies,
    /// When the stream had come to which moment. It has gone on since then.
    edge: Option<(Instant, Moment)>,
    /// Whether a better copy is worth waiting for.
    wants_best: bool,
    /// How wrong the dates of this quality are, once it has a segment. The other one can have another session.
    known_shift: Option<f64>,
    /// Whether the last look got a playlist.
    has_playlist: bool,
    /// How many requests in a row were refused.
    refusals: u32,
    /// Since when no request works.
    lost: Option<Instant>,
    /// How many playlists came since the newest segment.
    looks: u32,
    ended: &'a AtomicBool,
}

impl Feed<'_> {
    fn run(mut self) -> Result<()> {
        let mut problem = Problem::default();
        while !self.ended.load(Ordering::Relaxed) {
            let started = Instant::now();
            let result = self.look();
            if let Some(problem) = problem.if_new(&result) {
                log::info!("{} in {}: {problem}", self.session.channel, self.variant.name);
            }
            match result {
                Ok(true) => return Ok(()),
                Ok(false) if self.is_silent() => return Err(Silence.into()),
                Ok(false) => {
                    self.shelf.note_trouble(self.ad_trouble());
                    self.shelf.begin();
                }
                Err(error) if self.gives_up() => return Err(error),
                Err(_) => self.shelf.note_trouble(self.lost.map(Trouble::Lost)),
            }
            let rest = PLAYLIST_INTERVAL - started.elapsed().as_secs_f64();
            thread::sleep(Duration::from_secs_f64(rest.max(0.0)));
        }
        Ok(())
    }

    /// Whether the session answers, but has brought nothing for too long.
    fn is_silent(&self) -> bool {
        let can_wait = self.blocker.status.showing_ad || self.wants_best;
        !self.archive.is_used && self.looks >= if can_wait { SILENT_LOOKS_IN_ADS } else { SILENT_LOOKS }
    }

    /// Whether Twitch refused so often that the session is over.
    fn gives_up(&self) -> bool {
        self.refusals > if self.has_playlist { PATIENCE } else { PLAYLIST_PATIENCE }
    }

    /// Catches up, and notes how that went.
    fn look(&mut self) -> Result<bool> {
        let started = Instant::now();
        let result = self.catch_up();
        match &result {
            Ok(_) => (self.refusals, self.lost) = (0, None),
            Err(error) => {
                if !is_unreachable(error) {
                    self.refusals += 1;
                } else if self.lost.is_none() {
                    self.connect_again()?;
                }
                self.lost.get_or_insert(started);
            }
        }
        result
    }

    /// Fetches the segments that are new in the playlist. Says whether the stream is over.
    fn catch_up(&mut self) -> Result<bool> {
        let asked = Instant::now();
        self.has_playlist = false;
        let playlist = self.playlist()?;
        self.has_playlist = true;
        let listed = asked.elapsed().as_secs_f64();
        self.looks += 1;
        // The dates can jump back. What was here before is known by its address. Only new copies have the right dates.
        let has_right_dates = self.copies.are_used() || self.seen.is_empty() && !self.archive.is_used;
        let error = if has_right_dates { 0.0 } else { DATE_ERROR };
        let shift = if self.archive.is_used || self.copies.are_used() { 0.0 } else { self.shift() };
        let from = self.next.map(|next| next + (-shift - error));
        let (mut refused, mut has_arrived) = (None, false);
        for (start, segment) in new_segments(&playlist, from) {
            // The same ad can come again in one break, from the same address.
            let name = match self.plays_ads && !segment.is_live_content() {
                true => format!("{} at {}", segment.url, start.0),
                false => segment.url.clone(),
            };
            if self.seen.contains(&name) {
                continue;
            }
            let asked = Instant::now();
            let bytes = match self.load(start, segment) {
                Ok(bytes) => bytes,
                // What comes after it may be there.
                Err(error) if self.refusals == PATIENCE && !is_unreachable(&error) => {
                    refused = Some(error);
                    self.seen.push_back(name);
                    continue;
                }
                Err(_) if self.ended.load(Ordering::Relaxed) => break,
                Err(error) => return Err(error),
            };
            if self.ended.load(Ordering::Relaxed) {
                break;
            }
            let arrived = Segment::read(bytes, start, segment.duration);
            if arrived.as_ref().is_ok_and(|arrived| self.is_hidden_ad(arrived)) {
                log::info!("{} in {}: an ad came as if it were the stream", self.session.channel, self.variant.name);
                self.seen.push_back(name);
                continue;
            }
            let arrived = arrived.map(|arrived| self.placed(arrived));
            if arrived.as_ref().is_ok_and(|arrived| self.leaves_a_gap(arrived)) {
                // Now that the error of the dates is known, the archive is asked for what comes before.
                return self.catch_up();
            }
            if !self.archive.is_used {
                self.archive.waits_since = None;
            }
            has_arrived = true;
            self.note_arrival(start + segment.duration, segment.duration, listed, asked.elapsed().as_secs_f64());
            self.looks = 0;
            if self.archive.is_used {
                self.archive.taken = Some(segment.url.clone());
            }
            self.seen.push_back(name);
            if self.seen.len() > SEEN {
                self.seen.pop_front();
            }
            match arrived {
                Ok(arrived) => self.take(arrived, !segment.is_live_content()),
                // Twitch sends segments without a picture when a stream breaks off.
                Err(error) => log::info!("a segment of {} cannot be read: {error:#}", self.session.channel),
            }
        }
        match refused {
            Some(error) if !has_arrived => Err(error),
            _ => Ok(playlist.end_list),
        }
    }

    /// Fetches the segment that starts at `start`, with the head that it needs.
    fn load(&mut self, start: Moment, segment: &hls::Segment) -> Result<Vec<u8>> {
        let mut bytes = self.head(segment.map.as_deref())?;
        let is_from_elsewhere = self.archive.is_used || self.copies.are_used() || self.blocker.status.showing_ad;
        if is_from_elsewhere || !segment.is_live_content() {
            bytes.extend(self.fetch_segment(&segment.url)?);
            return Ok(bytes);
        }
        let (channel, quality) = (self.session.channel.clone(), self.variant.name.clone());
        let shared = self.downloads.once(downloads::Name { channel, quality, start }, || {
            let bytes = self.fetch_segment(&segment.url)?;
            // It stops in the middle then, and another feed may want all of it.
            if self.ended.load(Ordering::Relaxed) {
                bail!("nobody wants it any more");
            }
            Ok(bytes)
        });
        bytes.extend(shared?);
        Ok(bytes)
    }

    /// The playlist as it is now, without ads.
    fn playlist(&mut self) -> Result<MediaPlaylist> {
        let text = match self.fetch_playlist(&self.address.clone()) {
            Err(error) => return self.elsewhere().ok_or(error),
            Ok(text) => text,
        };
        if !self.wants_best && self.lets_ads_through() {
            if !std::mem::replace(&mut self.plays_ads, true) {
                self.blocker = self.session.blocker(self.variant);
                self.shelf.forget_long_segments();
            }
            self.archive.is_used = false;
            let playlist = hls::parse_media(&text, &self.address);
            let replacement = if self.has_new(&playlist) { None } else { self.elsewhere() };
            return Ok(replacement.unwrap_or(playlist));
        }
        self.plays_ads = false;
        // In an ad break, the text after this is that of a copy, which goes on without an end.
        let has_ended = text.contains("#EXT-X-ENDLIST");
        if let Some(mut playlist) = self.fresh_copy(&text) {
            self.archive.is_used = false;
            playlist.end_list |= has_ended;
            return Ok(playlist);
        }
        let before = self.blocker.status.clone();
        let was_used = std::mem::replace(&mut self.archive.is_used, false);
        // The search for a copy takes up to 4 s. Right after a piece came, there is time for that.
        if was_used
            && self.looks > 0
            && before.showing_ad
            && adblock::has_ad_tags(&text)
            && let Some(playlist) = self.archived(has_ended)?
        {
            return Ok(playlist);
        }
        let text = self.blocker.process(&self.client, text);
        self.note_ads(&before);
        let mut playlist = hls::parse_media(&text, &self.address);
        playlist.segments.retain(|segment| !segment.fmp4 || segment.is_live_content());
        let found_gap = std::mem::take(&mut self.archive.found_gap);
        if was_used && !self.has_new(&playlist) {
            self.check_dates(&playlist);
        }
        let gap = gap(&playlist, self.next.map(|next| next + -self.shift())).max(found_gap);
        let has_new = self.has_new(&playlist);
        if !has_new && let Some(playlist) = self.elsewhere() {
            return Ok(playlist);
        }
        let waits_in_ads = before.showing_ad && playlist.segments.iter().all(|segment| segment.prefetch);
        let is_quiet = !has_new && (was_used || waits_in_ads || self.looks >= QUIET_LOOKS);
        let is_behind = is_quiet && !self.is_close.load(Ordering::Relaxed)
            || match self.wants_best {
                true => self.ad_trouble().is_some() || gap > GAP,
                false => gap > GAP && self.is_in_reach(),
            };
        let is_wanted = self.blocker.status.using_archive || is_behind;
        if is_wanted
            && self.archive.is_worth_asking()
            && let Some(playlist) = self.archived(has_ended)?
        {
            return Ok(playlist);
        }
        if self.blocker.status.using_archive {
            let (folder, _) = playlist.segments.last().and_then(|last| last.url.rsplit_once('/')).context("no copy")?;
            let archive = self.fetch(&format!("{folder}/index-dvr.m3u8"))?;
            date_archive(&mut playlist, &String::from_utf8(archive)?);
        }
        playlist.end_list |= has_ended;
        Ok(playlist)
    }

    /// Whether ads play, because the viewer allows them or nothing without them comes in time.
    fn lets_ads_through(&self) -> bool {
        !self.blocks_ads.load(Ordering::Relaxed) || self.is_close.load(Ordering::Relaxed) && website_token().is_none()
    }

    /// Whether the next segment should be here by now, close to the stream.
    fn is_overdue(&self) -> bool {
        self.looks + self.refusals >= QUIET_LOOKS_CLOSE
            && self.moved.is_none_or(|moved| moved.elapsed() > SESSION_RETRY)
    }

    /// What a new session has, if this one brings nothing in time close to the stream. Further behind, there is time.
    fn elsewhere(&mut self) -> Option<MediaPlaylist> {
        let is_close = self.is_close.load(Ordering::Relaxed) && !self.wants_best;
        if !is_close || self.blocker.status.showing_ad || !self.is_overdue() {
            return None;
        }
        self.moved = Some(Instant::now());
        let moved = self.session.replacement(&self.client, self.variant).and_then(|address| self.move_to(address));
        moved
            .inspect_err(|error| {
                log::info!("{} in {} has no other session: {error:#}", self.session.channel, self.variant.name)
            })
            .ok()
    }

    /// Goes on with the session whose playlist is at `address`, if it is ahead.
    ///
    /// Twitch can leave one session without anything new for many seconds, and others go on.
    fn move_to(&mut self, address: String) -> Result<MediaPlaylist> {
        let text = self.fetch_playlist(&address)?;
        let playlist = hls::parse_media(&text, &address);
        if !copies::is_free_of_ads(&playlist) {
            bail!("a new session has ads");
        }
        if self.newest_from(&playlist, 0.0).is_none() {
            bail!("a new session is not ahead");
        }
        log::info!("{} in {} goes on in a new session", self.session.channel, self.variant.name);
        self.address = address;
        self.blocker = self.session.blocker(self.variant);
        self.known_shift = Some(0.0);
        Ok(playlist)
    }

    /// Whether the stream lists a segment that is neither old nor known. A session that lags or has wrong dates may not.
    fn has_new(&self, playlist: &MediaPlaylist) -> bool {
        self.newest_from(playlist, self.shift()).is_some()
    }

    /// The newest segment that the feed has not seen, from its next moment on, if the dates are wrong by `shift`.
    fn newest_from<'a>(&self, playlist: &'a MediaPlaylist, shift: f64) -> Option<(Moment, &'a hls::Segment)> {
        let from = self.next.map(|next| next + (-shift - DATE_ERROR));
        new_segments(playlist, from).into_iter().rfind(|(_, segment)| !self.seen.contains(&segment.url))
    }

    /// Learns how wrong the dates are from the newest segment, if the stream seems to list nothing new only because of
    /// what the last segment said.
    fn check_dates(&mut self, playlist: &MediaPlaylist) {
        if self.archive.checked.is_some_and(|checked| checked.elapsed() < DATE_CHECK) {
            return;
        }
        let Some((start, segment)) = self.newest_from(playlist, 0.0) else { return };
        self.archive.checked = Some(Instant::now());
        let arrived = self.load(start, segment).and_then(|bytes| Segment::read(bytes, start, segment.duration));
        if let Some(arrived) = arrived.ok().filter(|arrived| !self.is_hidden_ad(arrived)) {
            self.placed(arrived);
        }
    }

    /// The stream from a copy that the ads have not reached, if `text` is the playlist of the stream during a break.
    fn fresh_copy(&mut self, text: &str) -> Option<MediaPlaylist> {
        let is_over = adblock::get_live_marker_ad_over(text, LIVE_AGAIN).0;
        if !adblock::has_ad_tags(text) || is_over {
            if self.copies.opened > 0 {
                log::info!(
                    "{} in {}: the ads are over, new copies: {}",
                    self.session.channel,
                    self.variant.name,
                    self.copies.opened
                );
            }
            self.copies.leave();
            return None;
        }
        // Anything further behind gets the archive, which needs no sessions of the viewer.
        let is_needed = self.is_close.load(Ordering::Relaxed) && !self.wants_best;
        if !is_needed || !self.copies.are_worth_asking() || website_token().is_none() {
            return None;
        }
        let (mut copies, client) = (std::mem::take(&mut self.copies), self.client.clone());
        let (session, variant) = (self.session, self.variant);
        let result = copies.playlist(|permit| session.copy(&client, variant, permit), |url| self.fetch_playlist(url));
        self.copies = copies;
        result
            .inspect_err(|error| {
                log::info!("{} in {} has no copy without ads: {error:#}", self.session.channel, self.variant.name)
            })
            .ok()
    }

    fn shift(&self) -> f64 {
        self.known_shift.unwrap_or_else(|| self.timeline().map_or(0.0, |timeline| timeline.shift))
    }

    fn timeline(&self) -> MutexGuard<'_, Option<Timeline>> {
        self.session.timeline.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether this is an ad, although the playlist says that it is the stream.
    ///
    /// After a break, Twitch can send the rest of the ad from the addresses of the stream.
    fn is_hidden_ad(&self, arrived: &Segment) -> bool {
        let is_fresh_stream = self.timeline().is_some_and(|timeline| !timeline.is_old);
        let is_soon = self.next.is_some_and(|next| arrived.start - next < AD_TAIL);
        !self.plays_ads && is_fresh_stream && is_soon && arrived.is_old()
    }

    /// The segment where it belongs by the clock of the stream. Notes how wrong its date was.
    ///
    /// It may be left out after this, so only [`Self::take`] lets it bring another clock.
    fn placed(&mut self, arrived: Segment) -> Segment {
        // Every ad has a clock of its own.
        if self.plays_ads {
            return arrived;
        }
        let dated = arrived.origin;
        let before = *self.timeline();
        let placed = match before {
            Some(before) => {
                let shift = if self.archive.is_used { 0.0 } else { self.shift() };
                on_the_clock_of(before.origin, arrived, shift, self.next)
            }
            None => arrived,
        };
        let known = self.shift();
        let shift = if before.is_some() && self.archive.is_used { known } else { placed.origin - dated };
        if (shift - known).abs() > DATE_ERROR {
            let (channel, quality) = (&self.session.channel, &self.variant.name);
            let age = Moment::now() - placed.start;
            log::info!("{channel} in {quality}: the dates are wrong by {shift:.1} s, and the video is {age:.1} s old");
        }
        self.known_shift = Some(shift);
        let clock = before.unwrap_or(Timeline { origin: placed.origin, shift, is_old: placed.is_old() });
        *self.timeline() = Some(Timeline { shift, ..clock });
        placed
    }

    /// Places what comes from now on by the clock that had its zero at `origin`.
    fn go_by_the_clock_from(&self, origin: Moment, is_old: bool) {
        let mut timeline = self.timeline();
        if timeline.is_some_and(|before| (origin - before.origin).abs() > OVERLAP) {
            log::info!("{} in {}: the stream has another clock", self.session.channel, self.variant.name);
        }
        let shift = timeline.map_or(0.0, |before| before.shift);
        *timeline = Some(Timeline { origin, shift, is_old });
    }

    /// What the stream has come to by now.
    fn edge_now(&self) -> Option<Moment> {
        self.edge.map(|(time, moment)| moment + time.elapsed().as_secs_f64())
    }

    /// Whether the archive can fill a gap after the last segment before the picture gets there.
    fn is_in_reach(&self) -> bool {
        if self.is_close.load(Ordering::Relaxed) {
            return false;
        }
        self.next.zip(self.edge_now()).is_some_and(|(next, edge)| edge - next < ARCHIVE_REACH)
    }

    /// Whether something is missing before this segment of the stream that the archive may have.
    fn leaves_a_gap(&mut self, placed: &Segment) -> bool {
        let gap = self.next.map_or(0.0, |next| placed.start - next);
        let has_other_source = !self.archive.is_used && !self.plays_ads && self.archive.is_worth_asking();
        let is_wanted = has_other_source && gap > GAP && (self.wants_best || self.is_in_reach());
        if is_wanted {
            self.archive.found_gap = gap;
        }
        is_wanted
    }

    /// Puts what is new of a segment on the shelf.
    fn take(&mut self, placed: Segment, is_ad: bool) {
        if self.plays_ads {
            self.next = Some(placed.end());
            if is_ad {
                self.shelf.put_ad(placed, AD_LEAD)
            } else {
                self.shelf.put(placed)
            }
            return;
        }
        let (origin, is_old) = (placed.origin, placed.is_old());
        // After an interruption, Twitch sends segments again that came before it.
        let new = match self.next {
            Some(next) => (placed.end() - next > OVERLAP).then(|| placed.starting_at(next)),
            None => Some(placed),
        };
        if let Some(new) = new {
            if self.next.is_some_and(|next| new.start - next > GAP) {
                log::info!("{} in {} has a gap", self.session.channel, self.variant.name);
            }
            self.go_by_the_clock_from(origin, is_old);
            self.next = Some(new.end());
            self.edge = Some((Instant::now(), self.edge_now().map_or(new.end(), |edge| edge.max(new.end()))));
            self.shelf.put(new);
        }
    }

    /// Goes on with the archive, unless it does not help. `has_ended` says whether the stream is over.
    fn archived(&mut self, has_ended: bool) -> Result<Option<MediaPlaylist>> {
        match self.archived_segments() {
            Ok(mut playlist) => {
                (self.archive.is_used, self.archive.failed) = (true, None);
                playlist.end_list &= has_ended;
                Ok(Some(playlist))
            }
            Err(error) if is_unreachable(&error) => Err(error),
            Err(error) => {
                log::info!("{} has no archive in {}: {error:#}", self.session.channel, self.variant.name);
                self.archive = Archive { failed: Some(Instant::now()), ..Archive::default() };
                Ok(None)
            }
        }
    }

    /// What the archive has after the last segment from there, in the quality of the stream.
    fn archived_segments(&mut self) -> Result<MediaPlaylist> {
        let url = match &self.archive.url {
            Some(url) => url.clone(),
            None => self.session.archive_url(&self.client, self.variant)?,
        };
        let text = String::from_utf8(self.fetch(&url)?)?;
        let mut playlist = hls::parse_media(&text, &url);
        date_archive(&mut playlist, &text);
        self.archive.url = Some(url);
        self.archive.leave_new(&mut playlist, self.next.map(|next| next + -DATE_ERROR))?;
        Ok(playlist)
    }

    /// What the viewer has to know about an ad break.
    fn ad_trouble(&self) -> Option<Trouble> {
        let is_large = self.variant.resolution.is_some_and(|(_, height)| height > SMALL_COPY);
        if self.archive.is_used { None } else { trouble_in(&self.blocker.status, is_large) }
    }

    /// Logs how late a segment came, and whether its loading or Twitch took the time.
    fn note_arrival(&self, end: Moment, duration: f64, listed: f64, loaded: f64) {
        let late = Moment::now() - end;
        let was_missing = f64::from(self.looks) * PLAYLIST_INTERVAL > duration + 2.0;
        let level = if was_missing || listed + loaded > 1.0 { log::Level::Info } else { log::Level::Debug };
        log::log!(
            level,
            "{} in {}: {duration:.1} s of video came {late:.1} s after their end, in playlist {}. That took {listed:.2} s, the segment {loaded:.2} s",
            self.session.channel,
            self.variant.name,
            self.looks
        );
    }

    /// Logs when an ad break begins, changes or ends.
    fn note_ads(&self, before: &AdStatus) {
        let now = &self.blocker.status;
        let state =
            |status: &AdStatus| (status.showing_ad, status.all_backups_ad_laden, status.backup_player_type.clone());
        if state(now) != state(before) {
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

    /// The text of a playlist of the stream. Twitch leaves single requests for one unanswered, so another one follows
    /// soon, over a new connection.
    fn fetch_playlist(&mut self, url: &str) -> Result<String> {
        let ask = |client: &Client, patience| {
            let answer = client.get(url).timeout(patience).send().and_then(Response::error_for_status);
            answer.and_then(Response::text).map_err(reqwest::Error::without_url)
        };
        match ask(&self.client, PLAYLIST_SILENCE) {
            Err(error) if error.is_timeout() => {
                self.connect_again()?;
                Ok(ask(&self.client, SILENCE)?)
            }
            text => Ok(text?),
        }
    }

    /// Opens new connections, because an old one is silent. The others are likely to be silent too.
    fn connect_again(&mut self) -> Result<()> {
        (self.client, self.hasty) = (client(SILENCE)?, client(SEGMENT_SILENCE)?);
        Ok(())
    }

    /// Downloads a segment. When nothing more comes, it goes on over a new connection.
    fn fetch_segment(&mut self, url: &str) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        match self.download(&self.hasty, url, &mut bytes) {
            Err(error) if is_timeout(&error) => {
                log::info!(
                    "{} in {}: a segment stopped after {} bytes and goes on over another connection",
                    self.session.channel,
                    self.variant.name,
                    bytes.len()
                );
                self.connect_again()?;
                self.download(&self.client, url, &mut bytes)?;
            }
            result => result?,
        }
        Ok(bytes)
    }

    /// Downloads this.
    fn fetch(&self, url: &str) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        self.download(&self.client, url, &mut bytes)?;
        Ok(bytes)
    }

    /// Downloads what follows after `bytes`. It takes as long as something comes and somebody wants it.
    fn download(&self, client: &Client, url: &str, bytes: &mut Vec<u8>) -> Result<()> {
        let mut request = client.get(url);
        if !bytes.is_empty() {
            request = request.header(RANGE, format!("bytes={}-", bytes.len()));
        }
        let answer = request.send().and_then(Response::error_for_status);
        // The addresses are signed, so they stay out of the log.
        let mut answer = answer.map_err(reqwest::Error::without_url)?;
        if answer.status() != StatusCode::PARTIAL_CONTENT {
            bytes.clear();
        }
        while answer.by_ref().take(PIECE).read_to_end(bytes)? > 0 && !self.ended.load(Ordering::Relaxed) {}
        Ok(())
    }
}

/// What an ad break does to a stream that is large or small.
fn trouble_in(status: &AdStatus, is_large: bool) -> Option<Trouble> {
    match status.backup_player_type.as_deref() {
        _ if !status.showing_ad => None,
        _ if status.all_backups_ad_laden => Some(Trouble::NoCopy),
        None => Some(Trouble::NoCopy),
        Some("autoplay" | "picture-by-picture" | "archive") if is_large => Some(Trouble::SmallCopy),
        Some(_) => None,
    }
}

/// Whether a request got no answer, or only a part of one.
pub fn is_unreachable(error: &anyhow::Error) -> bool {
    error.is::<io::Error>() || error.downcast_ref::<reqwest::Error>().is_some_and(|error| error.status().is_none())
}

/// Whether nothing came for too long.
fn is_timeout(error: &anyhow::Error) -> bool {
    let read = error.downcast_ref::<io::Error>().and_then(|error| error.get_ref()?.downcast_ref());
    error.downcast_ref().or(read).is_some_and(reqwest::Error::is_timeout)
}

/// How many seconds are missing between `next` and what a playlist still has.
fn gap(playlist: &MediaPlaylist, next: Option<Moment>) -> f64 {
    let first = new_segments(playlist, next).first().map(|(start, _)| *start);
    next.zip(first).map_or(0.0, |(next, first)| first - next)
}

/// The segment where the clock of the stream says that it belongs, which had its zero at `origin`.
///
/// The dates of an archive are not exact, and those of a stream jump around ad breaks and interruptions, once by 10 s.
/// They were wrong by `shift` seconds before. The segment is from the same clock if its date says about the same as
/// before, or if it is close to `next` by that clock. Otherwise the stream started its clock again.
fn on_the_clock_of(origin: Moment, segment: Segment, shift: f64, next: Option<Moment>) -> Segment {
    let error = origin - segment.origin;
    let is_close = next.is_some_and(|next| (segment.start + error - next).abs() < SAME_CLOCK);
    if is_close || (error - shift).abs() < DATE_ERROR { segment.moved(error) } else { segment }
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
        .filter(|segment| !segment.prefetch)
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
    use std::io::{BufRead, BufReader, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::Arc;
    use std::sync::atomic::AtomicU32;

    use super::*;
    use crate::segment::Arrived;

    #[test]
    fn an_ad_in_every_copy_is_no_smaller_copy() {
        let status = |copy: &str, all_have_ads| AdStatus {
            showing_ad: true,
            backup_player_type: Some(copy.to_owned()),
            all_backups_ad_laden: all_have_ads,
            ..AdStatus::default()
        };
        assert!(matches!(trouble_in(&status("autoplay", false), true), Some(Trouble::SmallCopy)));
        assert!(trouble_in(&status("autoplay", false), false).is_none());
        for (copy, is_large) in [("autoplay", true), ("autoplay", false), ("site", true)] {
            assert!(matches!(trouble_in(&status(copy, true), is_large), Some(Trouble::NoCopy)));
        }
        assert!(trouble_in(&AdStatus::default(), true).is_none());
    }

    #[test]
    fn the_login_opens_a_stream_only_if_it_gets_more() {
        let offer = |height: u32, has_no_ads, uses_login| {
            let text = format!("#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1,RESOLUTION=1x{height}\n{height}.m3u8\n");
            Ok(Offer { variants: hls::parse_master(&text, "https://example.com/"), has_no_ads, uses_login })
        };
        let signed_out = || offer(1080, false, false);
        let gone = || Err(anyhow::anyhow!("only for subscribers"));
        let uses_login = |signed_out, website| better_offer(signed_out, website).map(|offer| offer.uses_login).ok();
        assert_eq!(uses_login(signed_out(), None), Some(false));
        assert_eq!(uses_login(signed_out(), Some(offer(1080, false, true))), Some(false));
        assert_eq!(uses_login(signed_out(), Some(offer(1440, false, true))), Some(true));
        assert_eq!(uses_login(signed_out(), Some(offer(1080, true, true))), Some(true), "Turbo or a subscription");
        assert_eq!(uses_login(signed_out(), Some(gone())), Some(false));
        assert_eq!(uses_login(gone(), Some(offer(1080, false, true))), Some(true));
        assert_eq!(uses_login(gone(), None), None);
    }

    /// Five segments of two seconds.
    const PLAYLIST: &str = "#EXTM3U
#EXT-X-PROGRAM-DATE-TIME:1970-01-01T00:00:00.000Z
#EXTINF:2.000,live
0.ts
#EXT-X-PROGRAM-DATE-TIME:1970-01-01T00:00:02.000Z
#EXTINF:2.000,live
1.ts
#EXT-X-PROGRAM-DATE-TIME:1970-01-01T00:00:04.000Z
#EXTINF:2.000,live
2.ts
#EXT-X-PROGRAM-DATE-TIME:1970-01-01T00:00:06.000Z
#EXTINF:2.000,live
3.ts
#EXT-X-PROGRAM-DATE-TIME:1970-01-01T00:00:08.000Z
#EXTINF:2.000,live
4.ts
#EXT-X-TWITCH-PREFETCH:5.ts
";

    fn playlist() -> MediaPlaylist {
        hls::parse_media(PLAYLIST, "https://example.com/")
    }

    /// Answers requests on a port of its own. Returns its address.
    fn serve(answer: impl Fn(&str, &mut TcpStream) + Send + Sync + 'static) -> String {
        serve_parts(move |path, _, connection| answer(path, connection))
    }

    /// Like [`serve`], and also gets the byte from which on the answer is wanted.
    fn serve_parts(answer: impl Fn(&str, usize, &mut TcpStream) + Send + Sync + 'static) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let address = format!("http://{}", listener.local_addr().expect("an address"));
        let answer = Arc::new(answer);
        thread::spawn(move || {
            for mut connection in listener.incoming().flatten() {
                let answer = answer.clone();
                thread::spawn(move || {
                    let mut lines = BufReader::new(connection.try_clone().expect("a connection")).lines();
                    while let Some(Ok(request)) = lines.next() {
                        let headers = lines.by_ref().map_while(Result::ok).take_while(|line| !line.is_empty());
                        let range =
                            headers.filter_map(|line| Some(line.strip_prefix("range: bytes=")?.to_owned())).last();
                        let from = range.map_or(0, |range| range.trim_end_matches('-').parse().expect("a byte"));
                        answer(request.split(' ').nth(1).expect("a path"), from, &mut connection);
                    }
                });
            }
        });
        address
    }

    /// Sends an answer in this many pieces, with a pause before each.
    fn send(connection: &mut TcpStream, status: &str, bytes: &[u8], pieces: usize) {
        let _ = write!(connection, "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n", bytes.len());
        for piece in bytes.chunks(bytes.len().div_ceil(pieces).max(1)) {
            thread::sleep(Duration::from_millis(if pieces > 1 { 40 } else { 0 }));
            let _ = connection.write_all(piece);
        }
    }

    const VIDEO: &[u8] = include_bytes!("../tests/files/stage/ferry/three-keyframes.ts");

    /// The video of segment `path`, such as `/2.ts`.
    fn video(path: &str) -> Vec<u8> {
        numbered(VIDEO, path)
    }

    /// This video as segment `path`. By the clock of the stream, each one follows the one before.
    fn numbered(video: &[u8], path: &str) -> Vec<u8> {
        let index: u64 = path.trim_matches(|letter: char| !letter.is_ascii_digit()).parse().expect("a number");
        let mut bytes = video.to_vec();
        for packet in bytes.chunks_mut(188) {
            let payload = if packet[3] & 0x20 == 0 { 4 } else { 5 + usize::from(packet[4]) };
            if packet[1] & 0x40 == 0 || packet.get(payload..payload + 3) != Some(&[0, 0, 1]) {
                continue;
            }
            // Both times have 33 bits in 5 bytes, with a mark at the end of the bytes 0, 2 and 4.
            let count = usize::from(packet[payload + 7] >> 6).saturating_sub(1);
            for time in packet[payload + 9..][..5 * count].chunks_mut(5) {
                let [a, b, c, d, e] = [0, 1, 2, 3, 4].map(|place| u64::from(time[place]));
                let ticks = (a >> 1 & 7) << 30 | b << 22 | (c >> 1) << 15 | d << 7 | e >> 1;
                let ticks = ticks + index * 2 * 90_000;
                let mark = time[0] & 0xf0 | 1;
                time[0] = mark | ((ticks >> 30 & 7) << 1) as u8;
                time[1] = (ticks >> 22) as u8;
                time[2] = (ticks >> 15 << 1) as u8 | 1;
                time[3] = (ticks >> 7) as u8;
                time[4] = (ticks << 1) as u8 | 1;
            }
        }
        bytes
    }

    /// Follows the playlist at `url` until the test is over.
    fn follow(url: &str, client: Client, test: impl FnOnce(&Shelf, &mut Feed)) {
        let variant = &hls::parse_master(&format!("#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\n{url}\n"), url)[0];
        let (device, parameters, variants) = (String::new(), Vec::new(), Vec::new());
        let timeline = Mutex::default();
        let session =
            Session { channel: "test".to_owned(), client: client.clone(), device, parameters, variants, timeline };
        let (shelf, ended) = (Shelf::new(60.0, None, String::new()), AtomicBool::new(false));
        let mut feed = Feed {
            session: &session,
            client,
            hasty: super::client(SEGMENT_SILENCE).expect("a client"),
            blocker: AdBlocker::new(true, "test", Vec::new(), String::new(), Vec::new()),
            blocks_ads: &BLOCKS_ADS,
            is_close: &IS_CLOSE,
            downloads: &Downloads::new(),
            plays_ads: false,
            variant,
            address: variant.url.clone(),
            moved: None,
            shelf: &shelf,
            next: None,
            head: None,
            seen: VecDeque::new(),
            // Nothing asks Twitch for an archive.
            archive: Archive { failed: Some(Instant::now()), ..Archive::default() },
            copies: FreshCopies::default(),
            edge: None,
            wants_best: false,
            known_shift: None,
            has_playlist: false,
            refusals: 0,
            lost: None,
            looks: 0,
            ended: &ended,
        };
        test(&shelf, &mut feed);
    }

    fn arrived(shelf: &Shelf) -> Vec<i64> {
        shelf.stretch(Moment(0), Moment(i64::MAX)).iter().map(|segment| segment.start().0 / 1_000_000).collect()
    }

    #[test]
    fn a_segment_that_twitch_refuses_is_left_out() {
        let address = serve(|path, connection| match path {
            "/playlist" => send(connection, "200 OK", PLAYLIST.as_bytes(), 1),
            "/2.ts" => send(connection, "404 Not Found", b"", 1),
            _ => send(connection, "200 OK", &video(path), 1),
        });
        follow(&format!("{address}/playlist"), client(SILENCE).expect("a client"), |shelf, feed| {
            while feed.refusals < PATIENCE {
                assert!(feed.look().is_err(), "it may come after all");
            }
            assert!(!feed.look().expect("the segments after it"));
            assert_eq!(arrived(shelf), [0, 2, 6, 8]);
        });
    }

    #[test]
    fn a_session_without_a_playlist_is_given_up_sooner_than_a_segment() {
        let refused = |path: &'static str| {
            let address = serve(move |asked, connection| match asked {
                _ if asked == path => send(connection, "500 Internal Server Error", b"", 1),
                "/playlist" => send(connection, "200 OK", PLAYLIST.as_bytes(), 1),
                _ => send(connection, "200 OK", &video(asked), 1),
            });
            let mut looks = 0;
            follow(&format!("{address}/playlist"), client(SILENCE).expect("a client"), |_, feed| {
                while !feed.gives_up() && looks < PATIENCE {
                    assert!(feed.look().is_err());
                    looks += 1;
                }
            });
            looks
        };
        assert_eq!(refused("/playlist"), 2);
        assert_eq!(refused("/2.ts"), PATIENCE, "it may come after all");
    }

    #[test]
    fn an_ad_that_twitch_lists_as_the_stream_is_left_out() {
        const OLD: &[u8] = include_bytes!("../tests/files/encoded-2026-12-11.ts");
        let segments_on = |day: &str, is_old: fn(&str) -> bool| {
            let playlist = PLAYLIST.replace("1970-01-01T00", day);
            let address = serve(move |path, connection| match path {
                "/playlist" => send(connection, "200 OK", playlist.as_bytes(), 1),
                _ if is_old(path) => send(connection, "200 OK", &numbered(OLD, path), 1),
                _ => send(connection, "200 OK", &video(path), 1),
            });
            let mut count = 0;
            follow(&format!("{address}/playlist"), client(SILENCE).expect("a client"), |shelf, feed| {
                assert!(!feed.look().expect("the segments"));
                assert!(!feed.look().expect("nothing new"));
                count = arrived(shelf).len();
            });
            count
        };
        assert_eq!(segments_on("2026-12-31T08", |path| path == "/2.ts" || path == "/3.ts"), 3);
        assert_eq!(segments_on("2026-12-11T20", |path| path == "/2.ts" || path == "/3.ts"), 5);
        assert_eq!(segments_on("2026-12-31T08", |_| true), 5, "a stream can repeat an old one");
    }

    #[test]
    fn the_archive_has_a_segment_that_twitch_refuses() {
        const ARCHIVE: &str = "#EXTM3U\n#ID3-EQUIV-TDTG:1970-01-01T00:00:06\n#EXTINF:2.000,\nold2.ts\n";
        let address = serve(|path, connection| match path {
            "/playlist" => send(connection, "200 OK", PLAYLIST.as_bytes(), 1),
            "/archive" => send(connection, "200 OK", ARCHIVE.as_bytes(), 1),
            "/2.ts" => send(connection, "404 Not Found", b"", 1),
            _ => send(connection, "200 OK", &video(path), 1),
        });
        follow(&format!("{address}/playlist"), client(SILENCE).expect("a client"), |shelf, feed| {
            feed.archive = Archive { url: Some(format!("{address}/archive")), ..Archive::default() };
            while feed.refusals < PATIENCE {
                assert!(feed.look().is_err(), "it may come after all");
            }
            assert!(!feed.look().expect("the segment from the archive"));
            assert!(!feed.look().expect("the segments after it"));
            assert_eq!(arrived(shelf), [0, 2, 4, 6, 8]);
        });
    }

    #[test]
    fn a_piece_from_the_archive_does_not_wait_for_the_search_for_a_copy() {
        const ARCHIVE: &str = "#EXTM3U\n#ID3-EQUIV-TDTG:1970-01-01T00:00:12\n#EXTINF:2.000,\n5.ts\n";
        let ads = PLAYLIST.replace("#EXTM3U\n", "#EXTM3U\n#EXT-X-DATERANGE:CLASS=\"twitch-stitched-ad\"\n");
        let ads = ads.replace("2.000,live", "2.000,Amazon|1");
        let address = serve(move |path, connection| match path {
            "/playlist" => send(connection, "200 OK", ads.as_bytes(), 1),
            "/archive" => send(connection, "200 OK", ARCHIVE.as_bytes(), 1),
            path => send(connection, "200 OK", &video(path), 1),
        });
        let searches = Arc::new(AtomicU32::new(0));
        let twitch = serve({
            let searches = searches.clone();
            move |_, connection| {
                searches.fetch_add(1, Ordering::Relaxed);
                send(connection, "502 Bad Gateway", b"", 1);
            }
        });
        let proxy = reqwest::Proxy::https(twitch).expect("a proxy");
        let client = Client::builder().proxy(proxy).build().expect("a client");
        follow(&format!("{address}/playlist"), client, |shelf, feed| {
            feed.archive = Archive { url: Some(format!("{address}/archive")), is_used: true, ..Archive::default() };
            let full = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1,RESOLUTION=1920x1080,FRAME-RATE=60\nfull\n";
            feed.blocker.set_target_variant(&hls::parse_master(full, &address)[0]);
            feed.blocker.status.showing_ad = true;
            feed.next = Some(Moment(10_000_000));
            feed.looks = 1;
            assert!(!feed.look().expect("the piece"));
            assert_eq!((arrived(shelf), searches.load(Ordering::Relaxed)), (vec![10], 0));
            assert!(!feed.look().expect("nothing new"));
            assert_ne!(searches.load(Ordering::Relaxed), 0, "now there is time");
        });
    }

    #[test]
    fn close_to_the_stream_ads_play_for_viewers_without_a_login() {
        static CLOSE: AtomicBool = AtomicBool::new(true);
        let ads = PLAYLIST.replacen(",live", ",Amazon", 2);
        let address = serve(move |path, connection| match path {
            "/playlist" => send(connection, "200 OK", ads.as_bytes(), 1),
            path => send(connection, "200 OK", &video(path), 1),
        });
        follow(&format!("{address}/playlist"), client(SILENCE).expect("a client"), |shelf, feed| {
            feed.is_close = &CLOSE;
            assert!(!feed.look().expect("the stream and its ads"));
            assert_eq!(arrived(shelf), [0, 2, 4, 6, 8], "nothing without ads comes in time");
            assert!(feed.plays_ads);
            feed.wants_best = true;
            assert!(!feed.look().expect("the stream"));
            assert!(!feed.plays_ads, "a recording can wait for the archive");
        });
    }

    #[test]
    fn an_ad_break_plays_if_the_viewer_wants_it() {
        static BLOCKS_THEM: AtomicBool = AtomicBool::new(false);
        let ads = PLAYLIST
            .replacen("EXTINF:2.000,live", "EXTINF:2.000,Amazon|1", 3)
            .replace("#EXTM3U\n", "#EXTM3U\n#EXT-X-DATERANGE:ID=\"stitched-ad-1\",CLASS=\"twitch-stitched-ad\"\n");
        // The same ad can come twice in a row.
        let address = serve(move |path, connection| match path {
            "/playlist" => send(connection, "200 OK", ads.as_bytes(), 1),
            "/1.ts" => send(connection, "200 OK", &video("/0.ts"), 1),
            _ => send(connection, "200 OK", &video(path), 1),
        });
        follow(&format!("{address}/playlist"), client(SILENCE).expect("a client"), |shelf, feed| {
            shelf.put(Segment::empty(Moment(-10_000_000), 10.0));
            shelf.begin();
            feed.blocks_ads = &BLOCKS_THEM;
            assert!(!feed.look().expect("the segments"));
            assert_eq!(arrived(shelf), [0, 2, 4, 6, 8]);
            assert!(feed.ad_trouble().is_none());
            assert!(shelf.live(4.0) > Some(Moment(5_000_000)), "no long segment is to be expected");
        });
    }

    #[test]
    fn an_ad_that_comes_again_plays_again() {
        static BLOCKS_THEM: AtomicBool = AtomicBool::new(false);
        let mut playlist = PLAYLIST.replacen("EXTINF:2.000,live", "EXTINF:2.000,Amazon|1", 4);
        playlist = playlist.replace("\n2.ts", "\n0.ts").replace("\n3.ts", "\n1.ts");
        let address = serve(move |path, connection| match path {
            "/playlist" => send(connection, "200 OK", playlist.as_bytes(), 1),
            _ => send(connection, "200 OK", &video(path), 1),
        });
        follow(&format!("{address}/playlist"), client(SILENCE).expect("a client"), |shelf, feed| {
            feed.blocks_ads = &BLOCKS_THEM;
            assert!(!feed.look().expect("the segments"));
            assert!(!feed.look().expect("nothing new"));
            assert_eq!(arrived(shelf), [0, 2, 4, 6, 8]);
        });
    }

    #[test]
    fn an_ad_that_is_listed_early_does_not_move_what_is_live() {
        static BLOCKS_THEM: AtomicBool = AtomicBool::new(false);
        let (live, ads) = PLAYLIST.split_at(PLAYLIST.find("4.000Z").expect("the third segment"));
        let playlist = live.to_owned() + &ads.replace(",live", ",Amazon|1");
        let address = serve(move |path, connection| match path {
            "/playlist" => send(connection, "200 OK", playlist.as_bytes(), 1),
            _ => send(connection, "200 OK", &video(path), 1),
        });
        follow(&format!("{address}/playlist"), client(SILENCE).expect("a client"), |shelf, feed| {
            feed.blocks_ads = &BLOCKS_THEM;
            assert!(!feed.look().expect("the segments"));
            shelf.begin();
            assert_eq!(arrived(shelf), [0, 2, 4, 6, 8]);
            assert!(shelf.live(0.0) < Some(Moment(6_000_000)), "the stream comes later than the ad");
        });
    }

    /// The starts by the clock of the stream of what arrives if the playlist has the segments with these numbers.
    fn starts_of(numbers: [u32; 5]) -> Vec<i64> {
        let address = serve(move |path, connection| match path {
            "/playlist" => send(connection, "200 OK", PLAYLIST.as_bytes(), 1),
            _ => {
                let place: usize = path[1..2].parse().expect("a number");
                send(connection, "200 OK", &video(&numbers[place].to_string()), 1);
            }
        });
        let mut starts = Vec::new();
        follow(&format!("{address}/playlist"), client(SILENCE).expect("a client"), |shelf, feed| {
            assert!(!feed.look().expect("the segments"));
            assert!(!feed.look().expect("nothing new"));
            assert_eq!(feed.looks, 1, "it asks for no segment again");
            starts = arrived(shelf);
        });
        starts
    }

    #[test]
    fn the_clock_of_the_stream_counts_and_not_the_dates() {
        // After an interruption, Twitch sends segments again under new dates.
        assert_eq!(starts_of([0, 1, 0, 1, 2]), [0, 2, 4]);
        // Something is missing, and the dates do not say so.
        assert_eq!(starts_of([0, 1, 7, 8, 9]), [0, 2, 14, 16, 18]);
        // The stream started its clock again.
        assert_eq!(starts_of([1000, 1001, 0, 1, 2]), [0, 2, 4, 6, 8]);
    }

    #[test]
    fn a_new_session_keeps_the_clock_of_the_stream() {
        let session = |timeline| Session {
            channel: String::new(),
            client: client(SILENCE).expect("a client"),
            device: String::new(),
            parameters: Vec::new(),
            variants: Vec::new(),
            timeline: Mutex::new(timeline),
        };
        let known = Timeline { origin: Moment(5), shift: 0.3, is_old: false };
        let next = session(None).after(&session(Some(known)));
        let kept = next.timeline.into_inner().expect("a lock").expect("a clock");
        assert_eq!((kept.origin, kept.shift), (Moment(5), 0.3));
    }

    #[test]
    fn both_qualities_stay_together_when_the_dates_jump() {
        let segment = |date: i64, number: i64| {
            let segment = Segment::empty(Moment(date * 1_000_000), 2.0);
            Segment { origin: segment.start + -(number as f64 * 2.0), ..segment }
        };
        follow("http://localhost/", client(SILENCE).expect("a client"), |shelf, feed| {
            let placed = feed.placed(segment(100, 50));
            feed.take(placed, false);
            // The dates jump by ten seconds, and another quality starts after that.
            let placed = feed.placed(segment(112, 51));
            feed.take(placed, false);
            (feed.next, feed.seen) = (Some(Moment(103_000_000)), VecDeque::new());
            assert_eq!(feed.shift(), -10.0);
            let placed = feed.placed(segment(114, 52));
            feed.take(placed, false);
            assert_eq!(shelf.stretch(Moment(0), Moment(i64::MAX))[2].start(), Moment(104_000_000));
            // The other quality may come from another session, whose dates are right.
            feed.timeline().as_mut().expect("a timeline").shift = 0.0;
            assert_eq!(feed.shift(), -10.0);
        });
    }

    #[test]
    fn after_a_silent_connection_no_other_one_is_trusted() {
        // Like after a change of networks: nothing comes from the connections that were open before.
        static UNANSWERED: AtomicU32 = AtomicU32::new(0);
        static NETWORK: AtomicU32 = AtomicU32::new(0);
        thread_local!(static OPENED_IN: u32 = NETWORK.load(Ordering::Relaxed));
        let is_silent = || OPENED_IN.with(|network| *network) != NETWORK.load(Ordering::Relaxed);
        let segments = serve(move |path, connection| {
            if is_silent() {
                UNANSWERED.fetch_add(1, Ordering::Relaxed);
            } else {
                send(connection, "200 OK", &video(path), 1);
            }
        });
        let first: String = PLAYLIST.lines().take(4).map(|line| format!("{line}\n")).collect();
        let playlists = serve(move |_, connection| {
            let text = if NETWORK.load(Ordering::Relaxed) == 0 { &first } else { PLAYLIST };
            if is_silent() {
                UNANSWERED.fetch_add(1, Ordering::Relaxed);
            } else {
                send(connection, "200 OK", text.replace("live\n", &format!("live\n{segments}/")).as_bytes(), 1);
            }
        });
        let client = Client::builder().timeout(Duration::from_secs(1)).build().expect("a client");
        follow(&format!("{playlists}/playlist"), client, |shelf, feed| {
            feed.look().expect("the first network");
            assert_eq!(arrived(shelf), [0]);
            NETWORK.store(1, Ordering::Relaxed);
            while feed.look().is_err() {}
            assert_eq!(arrived(shelf), [0, 2, 4, 6, 8]);
            assert_eq!(UNANSWERED.load(Ordering::Relaxed), 1);
        });
    }

    #[test]
    fn a_segment_that_stops_coming_goes_on_over_another_connection() {
        // Many servers of Twitch send the whole segment again instead of the rest.
        for sends_the_rest in [true, false] {
            let requests = AtomicU32::new(0);
            let address = serve_parts(move |path, from, connection| match path {
                "/playlist" => send(connection, "200 OK", PLAYLIST.as_bytes(), 1),
                "/2.ts" if requests.fetch_add(1, Ordering::Relaxed) == 0 => {
                    let video = video(path);
                    let _ = write!(connection, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", video.len());
                    let _ = connection.write_all(&video[..video.len() / 2]);
                }
                _ if sends_the_rest && from > 0 => {
                    send(connection, "206 Partial Content", &video(path)[from..], 1);
                }
                _ => send(connection, "200 OK", &video(path), 1),
            });
            follow(&format!("{address}/playlist"), client(SILENCE).expect("a client"), |shelf, feed| {
                let asked = Instant::now();
                assert!(!feed.look().expect("the segments"));
                assert!(asked.elapsed() < SILENCE, "the picture would stand still");
                assert_eq!(arrived(shelf), [0, 2, 4, 6, 8]);
                let segments = shelf.stretch(Moment(0), Moment(i64::MAX));
                assert!(segments.iter().all(|segment| segment.bytes().is_ok_and(|bytes| bytes.len() == VIDEO.len())));
            });
        }
    }

    #[test]
    fn a_segment_that_comes_slowly_is_not_given_up() {
        let address = serve(|path, connection| match path {
            "/playlist" => send(connection, "200 OK", PLAYLIST.as_bytes(), 1),
            "/2.ts" => send(connection, "200 OK", &video(path), 30),
            _ => send(connection, "200 OK", &video(path), 1),
        });
        let client = Client::builder().timeout(Duration::from_secs(1)).build().expect("a client");
        follow(&format!("{address}/playlist"), client, |shelf, feed| {
            assert!(feed.look().is_ok(), "something always comes");
            assert_eq!(arrived(shelf), [0, 2, 4, 6, 8]);
        });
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
    fn a_recording_misses_what_the_playlist_no_longer_has() {
        let second = |second: i64| Some(Moment(second * 1_000_000));
        let mut later = playlist();
        later.segments.drain(..2);
        assert!(gap(&later, None) <= GAP);
        assert!(gap(&later, second(4)) <= GAP);
        assert!(gap(&later, second(7)) <= GAP);
        assert!(gap(&later, second(20)) <= GAP);
        assert!(gap(&later, second(2)) > GAP);
    }

    #[test]
    fn a_segment_from_the_archive_goes_on_where_the_stream_broke_off() {
        let bytes = include_bytes!("../tests/files/stage/ferry/three-keyframes.ts");
        let second = |second: i64| Moment(second * 1_000_000);
        let read = |start| Segment::read(bytes.to_vec(), second(start), 6.0).expect("a segment");
        let placed = |start, shift| {
            let segment = on_the_clock_of(read(10).origin, read(start), shift, None);
            (segment.start - second(0)).round()
        };
        // The archive says that it starts at 11 s, but by the clock of the stream it is 10 s.
        assert_eq!(placed(11, 0.0), 10.0);
        // The stream broke off for a minute, and its clock began again.
        assert_eq!(placed(70, 0.0), 70.0);
        // After many ad breaks, the dates are wrong by more.
        assert_eq!(placed(20, -9.0), 10.0);
    }

    /// Needs the network, and the names of live channels in `CHANNELS`. Some channels keep no archive.
    #[test]
    #[ignore = "asks Twitch"]
    fn a_recording_gets_what_it_missed_in_full_quality() {
        let channels = std::env::var("CHANNELS").expect("channels");
        thread::scope(|scope| {
            for channel in channels.split(',') {
                scope.spawn(move || {
                    let session = Session::open(channel).expect("a live channel");
                    let lines = session.variant(Quality::Recorded).resolution.map(|(_, height)| height);
                    let (shelf, ended) = (Shelf::new(600.0, None, channel.to_owned()), AtomicBool::new(false));
                    let from = Moment::now() + -90.0;
                    thread::scope(|scope| {
                        scope.spawn(|| session.follow(Quality::Recorded, &shelf, Some(from), &ended));
                        thread::sleep(Duration::from_secs(55));
                        ended.store(true, Ordering::Relaxed);
                    });
                    let mut next = from;
                    while let Some(segment) = shelf.at(next, Duration::ZERO) {
                        let (start, missing) = (segment.start - from, segment.start - next);
                        println!(
                            "{channel}: {start:.2} s, {:.2} s long, {missing:.2} s missing, {}, clock {:.2}",
                            segment.duration,
                            segment.video.description(),
                            segment.start - segment.origin
                        );
                        next = segment.end();
                    }
                    assert_eq!(shelf.trouble(), None);
                    assert!(next - from > 90.0);
                    let segments = shelf.stretch(from, next);
                    for pair in segments.windows(2) {
                        assert!((pair[1].start() - (pair[0].start() + pair[0].duration())).abs() < 0.1, "{channel}");
                    }
                    for segment in segments {
                        let Arrived::Here(segment) = segment else { continue };
                        assert_eq!(Some(segment.video.size().1 as u32), lines);
                    }
                });
            }
        });
    }

    /// What arrives if the viewer has everything up to 2 s, the stream goes on at 4 s, and the archive has the rest.
    /// The newest video of the stream is at `edge` seconds, and its dates were wrong by `shift` before.
    fn starts_after(edge: i64, shift: f64, archive: Archive) -> Vec<i64> {
        const ARCHIVE: &str =
            "#EXTM3U\n#ID3-EQUIV-TDTG:1970-01-01T00:00:06\n#EXTINF:2.000,\nold1.ts\n#EXTINF:2.000,\nold2.ts\n";
        let mut live = PLAYLIST.lines().collect::<Vec<_>>();
        let third = live.iter().position(|line| line.ends_with("04.000Z")).expect("a segment");
        let first = live.iter().position(|line| line.ends_with("00.000Z")).expect("a segment");
        live.drain(first..third);
        let live = live.join("\n");
        let address = serve(move |path, connection| match path {
            "/playlist" => send(connection, "200 OK", live.as_bytes(), 1),
            "/archive" => send(connection, "200 OK", ARCHIVE.as_bytes(), 1),
            path => send(connection, "200 OK", &video(path), 1),
        });
        let mut starts = Vec::new();
        follow(&format!("{address}/playlist"), client(SILENCE).expect("a client"), |shelf, feed| {
            feed.next = Some(Moment(2_000_000));
            let origin = Segment::read(video("/0.ts"), Moment(0), 2.0).expect("a segment").origin;
            *feed.timeline() = Some(Timeline { origin, shift, is_old: false });
            feed.archive = Archive { url: Some(format!("{address}/archive")), ..archive };
            feed.edge = Some((Instant::now(), Moment(edge * 1_000_000)));
            assert!(!feed.look().expect("segments"));
            assert!(!feed.look().expect("segments"));
            starts = arrived(shelf);
        });
        starts
    }

    #[test]
    fn the_archive_fills_a_gap_until_the_picture_gets_there() {
        assert_eq!(starts_after(10, 0.0, Archive::default()), [2, 4, 6, 8]);
        assert_eq!(starts_after(17, 0.0, Archive::default()), [2, 4, 6, 8], "the archive can take that long");
        assert_eq!(starts_after(10, -1.5, Archive::default()), [2, 4, 6, 8], "the dates hide the gap");
        assert_eq!(starts_after(60, 0.0, Archive::default()), [4, 6, 8], "the picture waits already");
        let failed = Archive { failed: Some(Instant::now()), ..Archive::default() };
        assert_eq!(starts_after(10, 0.0, failed), [4, 6, 8]);
    }

    #[test]
    fn a_segment_that_is_left_out_does_not_change_the_clock() {
        // The archive has the piece after 4 s, but its date is wrong by a second.
        const ARCHIVE: &str = "#EXTM3U\n#ID3-EQUIV-TDTG:1970-01-01T00:00:07\n#EXTINF:2.000,\n2.ts\n";
        const NO_ARCHIVE: &str = "#EXTM3U\n#ID3-EQUIV-TDTG:1970-01-01T00:00:04\n#EXTINF:2.000,\n1.ts\n";
        const LATER: &str = "#EXTM3U\n#EXT-X-PROGRAM-DATE-TIME:1970-01-01T00:00:08.000Z\n#EXTINF:2.000,live\n4.ts\n";
        let looks = AtomicU32::new(0);
        let address = serve(move |path, connection| match path {
            "/playlist" => send(connection, "200 OK", LATER.as_bytes(), 1),
            "/archive" => {
                let archive = if looks.fetch_add(1, Ordering::Relaxed) == 0 { NO_ARCHIVE } else { ARCHIVE };
                send(connection, "200 OK", archive.as_bytes(), 1);
            }
            // Ads have a clock of their own.
            "/4.ts" => send(connection, "200 OK", &video("/1000.ts"), 1),
            path => send(connection, "200 OK", &video(path), 1),
        });
        follow(&format!("{address}/playlist"), client(SILENCE).expect("a client"), |shelf, feed| {
            feed.next = Some(Moment(4_000_000));
            let origin = Segment::read(video("/0.ts"), Moment(0), 2.0).expect("a segment").origin;
            // The dates hide the gap, so the segment is fetched before it is left out.
            *feed.timeline() = Some(Timeline { origin, shift: -4.0, is_old: false });
            let taken = Some(format!("{address}/1.ts"));
            feed.archive = Archive { url: Some(format!("{address}/archive")), taken, ..Archive::default() };
            feed.edge = Some((Instant::now(), Moment(10_000_000)));
            assert!(!feed.look().expect("nothing yet"));
            assert!(arrived(shelf).is_empty());
            assert!(!feed.look().expect("the archive"));
            assert_eq!(shelf.stretch(Moment(0), Moment(i64::MAX))[0].start(), Moment(4_000_000));
        });
    }

    #[test]
    fn the_archive_goes_on_when_nothing_new_comes() {
        const ARCHIVE: &str = "#EXTM3U\n#ID3-EQUIV-TDTG:1970-01-01T00:00:12\n#EXTINF:2.000,\n5.ts\n";
        let address = serve(|path, connection| match path {
            "/playlist" => send(connection, "200 OK", PLAYLIST.as_bytes(), 1),
            "/archive" => send(connection, "200 OK", ARCHIVE.as_bytes(), 1),
            path => send(connection, "200 OK", &video(path), 1),
        });
        follow(&format!("{address}/playlist"), client(SILENCE).expect("a client"), |shelf, feed| {
            feed.archive = Archive { url: Some(format!("{address}/archive")), ..Archive::default() };
            for _ in 0..=QUIET_LOOKS {
                assert!(!feed.look().expect("a playlist"));
                assert_eq!(arrived(shelf), [0, 2, 4, 6, 8], "it may only be a little late");
            }
            assert!(!feed.look().expect("the archive"));
            assert_eq!(arrived(shelf), [0, 2, 4, 6, 8, 10]);
        });
    }

    #[test]
    fn a_stream_that_ends_while_the_archive_helps_is_over() {
        const ARCHIVE: &str = "#EXTM3U\n#ID3-EQUIV-TDTG:1970-01-01T00:00:12\n#EXTINF:2.000,\n5.ts\n#EXT-X-ENDLIST\n";
        let looks = AtomicU32::new(0);
        let address = serve(move |path, connection| match path {
            "/playlist" => {
                let end = if looks.fetch_add(1, Ordering::Relaxed) > 0 { "#EXT-X-ENDLIST\n" } else { "" };
                send(connection, "200 OK", (PLAYLIST.to_owned() + end).as_bytes(), 1);
            }
            "/archive" => send(connection, "200 OK", ARCHIVE.as_bytes(), 1),
            path => send(connection, "200 OK", &video(path), 1),
        });
        follow(&format!("{address}/playlist"), client(SILENCE).expect("a client"), |shelf, feed| {
            feed.archive = Archive { url: Some(format!("{address}/archive")), ..Archive::default() };
            assert!(!feed.look().expect("the segments"));
            feed.archive.is_used = true;
            assert!(feed.look().expect("the rest from the archive"));
            assert_eq!(arrived(shelf), [0, 2, 4, 6, 8, 10]);
        });
    }

    #[test]
    fn a_new_session_goes_on_where_another_one_went_quiet() {
        const LATER: &str = "#EXT-X-PROGRAM-DATE-TIME:1970-01-01T00:00:10.000Z\n#EXTINF:2.000,live\n5.ts\n";
        let address = serve(|path, connection| match path {
            "/playlist" => send(connection, "200 OK", PLAYLIST.as_bytes(), 1),
            "/ads" => send(connection, "200 OK", (PLAYLIST.replace(",live", ",Amazon|1") + LATER).as_bytes(), 1),
            "/other" => send(connection, "200 OK", (PLAYLIST.to_owned() + LATER).as_bytes(), 1),
            path => send(connection, "200 OK", &video(path), 1),
        });
        follow(&format!("{address}/playlist"), client(SILENCE).expect("a client"), |shelf, feed| {
            assert!(!feed.look().expect("the segments"));
            assert!(!feed.is_overdue());
            for _ in 0..QUIET_LOOKS_CLOSE {
                assert!(!feed.look().expect("nothing new"));
            }
            assert!(feed.is_overdue());
            (feed.looks, feed.refusals) = (0, QUIET_LOOKS_CLOSE);
            assert!(feed.is_overdue(), "errors are no better than silence");
            feed.refusals = 0;
            assert!(feed.move_to(format!("{address}/playlist")).is_err(), "it is just as quiet");
            assert!(feed.move_to(format!("{address}/ads")).is_err());
            // What the quiet session said about its dates means nothing in the new one.
            feed.known_shift = Some(-20.0);
            assert!(feed.move_to(format!("{address}/other")).is_ok());
            assert!(!feed.look().expect("the next segment"));
            assert_eq!(arrived(shelf), [0, 2, 4, 6, 8, 10]);
        });
    }

    #[test]
    fn a_recording_takes_what_the_viewer_has() {
        static DOWNLOADS: Downloads = Downloads::new();
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let address = serve(|path, connection| match path {
            "/viewer" | "/recording" => {
                let playlist = PLAYLIST.replace(",live\n", &format!(",live\n{path}"));
                send(connection, "200 OK", playlist.as_bytes(), 1);
            }
            path => {
                COUNT.fetch_add(1, Ordering::Relaxed);
                send(connection, "200 OK", &video(path), 1);
            }
        });
        for (session, wants_best) in [("viewer", false), ("recording", true)] {
            follow(&format!("{address}/{session}"), client(SILENCE).expect("a client"), |shelf, feed| {
                (feed.downloads, feed.wants_best) = (&DOWNLOADS, wants_best);
                assert!(!feed.look().expect("the segments"));
                assert_eq!(arrived(shelf), [0, 2, 4, 6, 8]);
            });
        }
        assert_eq!(COUNT.load(Ordering::Relaxed), 5);
    }

    #[test]
    fn a_quiet_stream_that_may_have_ads_looks_for_a_new_session() {
        let address = serve(|path, connection| match path {
            "/playlist" => send(connection, "200 OK", PLAYLIST.as_bytes(), 1),
            path => send(connection, "200 OK", &video(path), 1),
        });
        static YES: AtomicBool = AtomicBool::new(true);
        static NO: AtomicBool = AtomicBool::new(false);
        for blocks_ads in [&YES, &NO] {
            follow(&format!("{address}/playlist"), client(SILENCE).expect("a client"), |_, feed| {
                (feed.is_close, feed.blocks_ads) = (&YES, blocks_ads);
                assert!(feed.lets_ads_through());
                assert!(!feed.look().expect("the segments"));
                assert!(feed.moved.is_none());
                for _ in 0..=QUIET_LOOKS_CLOSE {
                    assert!(!feed.look().expect("nothing new"));
                }
                assert!(feed.moved.is_some(), "it waits in the quiet session");
            });
        }
    }

    #[test]
    fn a_silent_session_is_given_up() {
        let address = serve(|path, connection| match path {
            "/playlist" => send(connection, "200 OK", PLAYLIST.as_bytes(), 1),
            path => send(connection, "200 OK", &video(path), 1),
        });
        follow(&format!("{address}/playlist"), client(SILENCE).expect("a client"), |_, feed| {
            let looks_until_silent = |feed: &mut Feed| {
                feed.looks = 0;
                (0..SILENT_LOOKS_IN_ADS * 2)
                    .take_while(|_| !feed.look().expect("a playlist") && !feed.is_silent())
                    .count()
            };
            assert!(!feed.look().expect("the segments"));
            assert_eq!(looks_until_silent(feed), SILENT_LOOKS as usize - 1);
            feed.wants_best = true;
            assert_eq!(looks_until_silent(feed), SILENT_LOOKS_IN_ADS as usize - 1, "a recording can wait");
        });
    }

    #[test]
    fn a_wrong_error_of_the_dates_does_not_keep_the_archive() {
        const ARCHIVE: &str = "#EXTM3U\n#ID3-EQUIV-TDTG:1970-01-01T00:00:04\n#EXTINF:2.000,\n1.ts\n";
        let address = serve(|path, connection| match path {
            "/playlist" => send(connection, "200 OK", PLAYLIST.as_bytes(), 1),
            "/archive" => send(connection, "200 OK", ARCHIVE.as_bytes(), 1),
            path => send(connection, "200 OK", &video(path), 1),
        });
        follow(&format!("{address}/playlist"), client(SILENCE).expect("a client"), |shelf, feed| {
            feed.next = Some(Moment(4_000_000));
            let origin = Segment::read(video("/0.ts"), Moment(0), 2.0).expect("a segment").origin;
            *feed.timeline() = Some(Timeline { origin, shift: -20.0, is_old: false });
            feed.archive = Archive { url: Some(format!("{address}/archive")), is_used: true, ..Archive::default() };
            feed.edge = Some((Instant::now(), Moment(10_000_000)));
            assert!(!feed.look().expect("segments"));
            assert_eq!(arrived(shelf), [4, 6, 8]);
            assert!(!feed.archive.is_used);
        });
    }

    #[test]
    fn the_archive_goes_on_while_the_stream_lists_only_what_is_old() {
        const ARCHIVE: &str = "#EXTM3U\n#ID3-EQUIV-TDTG:1970-01-01T00:00:12\n#EXTINF:2.000,\n5.ts\n";
        const OLD: &str = "#EXT-X-PROGRAM-DATE-TIME:1970-01-01T00:00:01.000Z\n#EXTINF:2.000,live\nold.ts\n";
        let playlists = AtomicU32::new(0);
        let address = serve(move |path, connection| match path {
            "/playlist" => {
                let old = if playlists.fetch_add(1, Ordering::Relaxed) == 0 { "" } else { OLD };
                send(connection, "200 OK", (PLAYLIST.to_owned() + old).as_bytes(), 1);
            }
            "/archive" => send(connection, "200 OK", ARCHIVE.as_bytes(), 1),
            path => send(connection, "200 OK", &video(path), 1),
        });
        follow(&format!("{address}/playlist"), client(SILENCE).expect("a client"), |shelf, feed| {
            feed.archive = Archive { url: Some(format!("{address}/archive")), ..Archive::default() };
            for _ in 0..=QUIET_LOOKS + 1 {
                assert!(!feed.look().expect("a playlist"));
            }
            assert_eq!(arrived(shelf), [0, 2, 4, 6, 8, 10]);
            assert!(!feed.look().expect("nothing new"));
            assert!(feed.archive.is_used, "what is old is no reason to leave the archive");
        });
    }

    #[test]
    fn a_playlist_that_does_not_come_is_asked_for_again_at_once() {
        let requests = AtomicU32::new(0);
        let address = serve(move |path, connection| match path {
            // Twitch left one request of many unanswered and answered the next one.
            "/playlist" if requests.fetch_add(1, Ordering::Relaxed) == 0 => {}
            "/playlist" => send(connection, "200 OK", PLAYLIST.as_bytes(), 1),
            _ => send(connection, "200 OK", &video(path), 1),
        });
        follow(&format!("{address}/playlist"), client(SILENCE).expect("a client"), |shelf, feed| {
            let asked = Instant::now();
            assert!(!feed.look().expect("the segments"));
            assert_eq!(arrived(shelf), [0, 2, 4, 6, 8]);
            assert!(asked.elapsed() < Duration::from_secs(2));
        });
    }

    #[test]
    fn waiting_in_one_ad_break_does_not_count_in_the_next() {
        let address = serve(|path, connection| match path {
            "/playlist" => send(connection, "200 OK", PLAYLIST.as_bytes(), 1),
            _ => send(connection, "200 OK", &video(path), 1),
        });
        follow(&format!("{address}/playlist"), client(SILENCE).expect("a client"), |_, feed| {
            feed.archive.waits_since = Some(Instant::now());
            assert!(!feed.look().expect("the stream goes on"));
            assert!(feed.archive.waits_since.is_none());
        });
    }

    #[test]
    fn an_archive_that_stopped_early_is_given_up() {
        let long_ago = Instant::now().checked_sub(ARCHIVE_PATIENCE + Duration::from_secs(1));
        let waits = |next: i64| {
            let mut archive = Archive { waits_since: long_ago, ..Archive::default() };
            archive.leave_new(&mut playlist(), Some(Moment(next * 1_000_000))).is_ok()
        };
        assert!(waits(8), "a segment is new");
        assert!(!waits(11), "the last one ends at 10 s");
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
