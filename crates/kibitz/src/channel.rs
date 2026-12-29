//! Open channels, which stay warm in the background, and the screens that show them.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;
use recorder::{Piece, Rewind};

use crate::info::duration;
use crate::moment::{Clock, Moment};
use crate::picture::Picture;
use crate::playback::{Playback, Punctuality};
use crate::segment::{Arrived, Segment, Shelf, Trouble};
use crate::source::{Quality, Source};

/// Seconds between the newest segment and the picture. Copies without ads come in pieces of ten seconds.
pub const DELAY: f64 = 12.0;

/// The same for somebody who talks with the streamer. Most ad breaks stop the picture then.
pub const SHORT_DELAY: f64 = 4.0;

/// Seconds behind the usual delay that nobody has to know about. Segments arrive a little early or late.
const NEARLY_LIVE: f64 = 2.5;

/// How long the picture runs well before it makes up for a stop. A shaky connection would only stop it again.
const CALM: Duration = Duration::from_secs(20);

/// Seconds of a stream that stay in memory.
const KEPT: f64 = 30.0;

/// Seconds of the first segment in full quality that must still be ahead, so that the second one arrives in time.
const HEAD_START: f64 = 0.75;

/// How long an offline channel is left alone.
const RETRY: Duration = Duration::from_secs(30);

/// The folder in which open channels keep their past.
pub struct PastFolder {
    folder: PathBuf,
    /// Bytes that stay free on the disk.
    floor: u64,
    /// Seconds of each stream that stay on disk.
    seconds: f64,
    count: AtomicU32,
}

impl PastFolder {
    /// A folder of its own for this run, inside `cache`. It keeps the last `seconds` of each stream.
    ///
    /// What runs that crashed have left there goes away.
    pub fn open(cache: &Path, floor: u64, seconds: f64) -> Result<Self> {
        let parent = cache.join("rewind");
        fs::create_dir_all(&parent)?;
        for left in fs::read_dir(&parent)?.flatten() {
            let process = left.file_name().to_string_lossy().parse::<u32>();
            if process.is_ok_and(|process| !is_running(process)) {
                fs::remove_dir_all(left.path())?;
            }
        }
        let folder = parent.join(std::process::id().to_string());
        fs::create_dir(&folder)?;
        Ok(Self { folder, floor, seconds, count: AtomicU32::new(0) })
    }

    /// Deletes it with all that it has. Streams that still load keep nothing more.
    ///
    /// The threads of the streams own it too, and at the end of the app they do not get to drop it.
    pub fn delete(&self) {
        // A segment that arrives in between keeps the folder from going at once.
        let _ = fs::remove_dir_all(&self.folder).or_else(|_| fs::remove_dir_all(&self.folder));
    }

    fn rewind(&self) -> Option<Rewind<Moment>> {
        let number = self.count.fetch_add(1, Ordering::Relaxed);
        Rewind::open(&self.folder.join(number.to_string()), self.floor, self.seconds)
            .inspect_err(|error| log::warn!("going back is short: {error}"))
            .ok()
    }
}

impl Drop for PastFolder {
    fn drop(&mut self) {
        self.delete();
    }
}

fn is_running(process: u32) -> bool {
    let answer = Command::new("kill").args(["-0", &process.to_string()]).stderr(Stdio::null()).status();
    answer.is_ok_and(|status| status.success())
}

/// Sets a flag when it is dropped, to end the threads that watch it.
#[derive(Default)]
pub struct EndOnDrop(pub Arc<AtomicBool>);

impl Drop for EndOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// A stream that runs right now, with its warm quality in memory.
pub struct Stream {
    /// Where its segments come from.
    pub source: Source,
    warm: Arc<Shelf>,
    past: Arc<PastFolder>,
}

impl Stream {
    /// The moment that is `delay` seconds behind the newest one, or the end of a recording.
    pub fn live(&self, delay: f64) -> Option<Moment> {
        self.warm.live(delay)
    }

    /// The oldest segment in warm quality.
    pub fn warm_segment(&self) -> Option<Arc<Segment>> {
        self.warm.at(Moment(0), Duration::ZERO)
    }
}

/// A channel that is open in the app. While it is warm, its stream loads in the background.
pub struct Channel {
    /// The name in its address on Twitch, or the files of a recording.
    pub name: String,
    stream: Arc<Mutex<Option<Arc<Stream>>>>,
    /// Whether its stream should not load now.
    is_cold: Arc<AtomicBool>,
    is_closed: Arc<AtomicBool>,
    /// The thread that loads it. A recording needs none.
    loader: Option<thread::Thread>,
}

impl Channel {
    /// Opens a channel. It is cold until [`Channel::stay_warm`] says otherwise.
    pub fn open(name: &str, past: &Arc<PastFolder>) -> Self {
        let stream = Arc::default();
        let (is_cold, is_closed) = (Arc::new(AtomicBool::new(true)), Arc::new(AtomicBool::new(false)));
        let loader = thread::spawn({
            let (name, past, stream) = (name.to_owned(), past.clone(), Arc::clone(&stream));
            let (is_cold, is_closed) = (is_cold.clone(), is_closed.clone());
            move || {
                let mut problem = String::new();
                while !is_closed.load(Ordering::Relaxed) {
                    if is_cold.load(Ordering::Relaxed) {
                        thread::park();
                        continue;
                    }
                    let ended = keep_warm(&name, &past, &stream, &is_cold);
                    let now = ended.map_or_else(|error| format!("{error:#}"), |()| String::new());
                    // While a channel is offline, every try fails in the same way.
                    if now != problem && !now.is_empty() {
                        log::warn!("{name}: {now}");
                    }
                    problem = now;
                    if !is_cold.load(Ordering::Relaxed) {
                        thread::park_timeout(RETRY);
                    }
                }
            }
        });
        Self { name: name.to_owned(), stream, is_cold, is_closed, loader: Some(loader.thread().clone()) }
    }

    /// Opens a recording, whose pieces are in order.
    pub fn saved(name: &str, pieces: Vec<Piece<Moment>>, past: &Arc<PastFolder>) -> Self {
        let warm = Arc::new(Shelf::saved(pieces, name.to_owned()));
        let stream = Stream { source: Source::Saved, warm, past: past.clone() };
        Self {
            name: name.to_owned(),
            stream: Arc::new(Mutex::new(Some(Arc::new(stream)))),
            is_cold: Arc::default(),
            is_closed: Arc::default(),
            loader: None,
        }
    }

    /// Loads its stream in the background, or stops that.
    pub fn stay_warm(&self, is_warm: bool) {
        if self.is_cold.swap(!is_warm, Ordering::Relaxed) == is_warm
            && let Some(loader) = &self.loader
        {
            loader.unpark();
        }
    }

    /// The stream, if the channel is live.
    pub fn stream(&self) -> Option<Arc<Stream>> {
        self.stream.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

impl Drop for Channel {
    fn drop(&mut self) {
        self.is_closed.store(true, Ordering::Relaxed);
        self.is_cold.store(true, Ordering::Relaxed);
        self.loader.iter().for_each(thread::Thread::unpark);
    }
}

/// Follows a channel in warm quality until its stream ends.
fn keep_warm(name: &str, past: &Arc<PastFolder>, slot: &Mutex<Option<Arc<Stream>>>, ended: &AtomicBool) -> Result<()> {
    let source = Source::open(name)?;
    let warm = Arc::new(Shelf::new(KEPT, past.rewind(), format!("{name}, warm,")));
    let stream = Arc::new(Stream { source, warm, past: past.clone() });
    *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(stream.clone());
    let result = stream.source.follow(Quality::Warm, &stream.warm, None, ended);
    *slot.lock().unwrap_or_else(PoisonError::into_inner) = None;
    result
}

/// Whether a channel runs another stream than the one that is `used`. While it is offline, the old one stays.
pub fn is_outdated<T>(used: Option<&Arc<T>>, live: Option<&Arc<T>>) -> bool {
    live.is_some_and(|live| used.is_none_or(|used| !Arc::ptr_eq(used, live)))
}

/// Shows a stream: at once in warm quality, and in full quality when asked to.
pub struct Screen {
    stream: Arc<Stream>,
    clock: Arc<Clock>,
    playback: Playback,
    /// The playback in full quality, until its first picture is due.
    sharper: Option<Playback>,
    full: Option<Full>,
    is_sharp: bool,
    /// Seconds between the newest segment and the picture.
    delay: f64,
    /// Whether the viewer wants what is live, and did not pause or go back.
    wants_live: bool,
}

/// The better quality of a stream, which loads while somebody watches.
struct Full {
    quality: Quality,
    shelf: Arc<Shelf>,
    _end: EndOnDrop,
}

impl Screen {
    /// Starts to decode what is in memory. There is no screen before the first segment.
    pub fn open(stream: Arc<Stream>, delay: f64) -> Option<Self> {
        let is_saved = stream.warm.saved_until().is_some();
        let clock = match is_saved {
            true => Clock::new(Instant::now(), stream.warm.oldest()?),
            false => stream.warm.clock(delay)?,
        };
        let clock = Arc::new(clock);
        clock.shift((stream.warm.oldest()? - clock.due(Instant::now())).max(0.0));
        let playback = Playback::start(stream.warm.clone(), clock.clone());
        Some(Self {
            stream,
            clock,
            playback,
            sharper: None,
            full: None,
            is_sharp: is_saved,
            delay,
            wants_live: !is_saved,
        })
    }

    /// Notes what a recording that still runs has by now.
    pub fn grow(&self, pieces: Vec<Piece<Moment>>) {
        self.stream.warm.grow(pieces);
    }

    /// Whether it shows a recording.
    pub fn is_saved(&self) -> bool {
        self.stream.warm.saved_until().is_some()
    }

    /// Where it is in a recording, and how long that is. The end shows the length alone.
    pub fn place(&self) -> Option<String> {
        let (start, end) = self.range()?;
        Some(format!("{} of {}", duration(self.moment() - start), duration(end - start)))
    }

    /// How long a recording is in seconds.
    pub fn length(&self) -> Option<f64> {
        let (start, end) = self.range().filter(|_| self.is_saved())?;
        Some(end - start)
    }

    /// Skips what is missing in a recording, and stops at its end.
    pub fn skip_gaps(&mut self) {
        let Some(end) = self.stream.warm.saved_until().filter(|_| !self.is_paused()) else { return };
        if self.moment() >= end {
            self.go_to(end + -0.1);
            self.pause_or_go_on();
        } else if let Some(gap) = self.stream.warm.gap_at(self.moment()) {
            self.go_to(self.moment() + gap);
        }
    }

    /// The stream that it shows.
    pub fn stream(&self) -> &Arc<Stream> {
        &self.stream
    }

    /// Changes how far behind it is. A picture that is live stays live.
    pub fn stay_behind(&mut self, delay: f64) {
        self.delay = delay;
        if self.wants_live {
            self.go_live();
        }
    }

    /// Goes back to what is live if the picture stopped for a late segment and has run well at `now` for a while.
    pub fn catch_up(&mut self, now: Instant) {
        if self.wants_live && !self.is_live() && self.clock.has_run(now) > CALM {
            log::info!("{} catches up", self.stream.warm.name);
            self.go_live();
        }
    }

    /// What counts as live in every quality that it shows.
    fn live(&self) -> Option<Moment> {
        let warm = self.stream.live(self.delay)?;
        let full = self.full.as_ref().and_then(|full| full.shelf.live(self.delay));
        Some(full.map_or(warm, |full| full.min(warm)))
    }

    /// Whether it shows the newest picture that it can.
    pub fn is_live(&self) -> bool {
        self.live().is_none_or(|live| live - self.moment() < NEARLY_LIVE)
    }

    /// The oldest and the newest moment that it can show.
    pub fn range(&self) -> Option<(Moment, Moment)> {
        Some((self.stream.warm.oldest()?, self.live()?))
    }

    /// Starts to download this quality. It takes over by itself.
    pub fn sharpen(&mut self, quality: Quality) {
        if self.full.as_ref().is_some_and(|full| full.quality == quality) || self.is_saved() {
            return;
        }
        let shelf =
            Arc::new(Shelf::new(KEPT, self.stream.past.rewind(), self.stream.warm.name.replace("warm", "full")));
        let end = EndOnDrop::default();
        let from = self.clock.due(Instant::now()) + HEAD_START;
        let (stream, ended) = (self.stream.clone(), end.0.clone());
        self.sharper = Some(Playback::start(shelf.clone(), self.clock.clone()));
        self.full = Some(Full { quality, shelf: shelf.clone(), _end: end });
        thread::spawn(move || {
            if let Err(error) = stream.source.follow(quality, &shelf, Some(from), &ended) {
                log::warn!("full quality ended: {error:#}");
            }
        });
    }

    /// Whether another picture is due at `now`.
    pub fn is_due(&self, now: Instant) -> bool {
        self.playback.is_due(now) || self.sharper.as_ref().is_some_and(|sharper| sharper.is_due(now))
    }

    /// The picture that is due at `now`. The display refreshes every `refresh` seconds.
    pub fn picture(&mut self, now: Instant, refresh: f64) -> Option<Picture> {
        // Both qualities run on one clock. What is due in full quality is the picture that would have come next.
        if let Some(sharper) = self.sharper.take_if(|sharper| sharper.is_due(now)) {
            self.playback = sharper;
            self.is_sharp = true;
        }
        self.playback.picture(now, refresh)
    }

    /// Goes back by `seconds`, or ahead if they are negative, as far as memory reaches.
    pub fn go_back(&mut self, seconds: f64) {
        // Without new segments, the clock runs past the last picture.
        let shown = self.live().map_or(self.moment(), |live| live.min(self.moment()));
        self.go_to(shown + -seconds);
    }

    /// Goes to a moment, or to the closest one in memory.
    pub fn go_to(&mut self, moment: Moment) {
        let now = Instant::now();
        let Some((oldest, live)) = self.range() else { return };
        let moment = moment.min(live).max(oldest);
        self.clock.shift(moment - self.clock.due(now));
        self.wants_live = !self.is_saved() && self.is_live();
        let full = self.full.as_ref().map(|full| &full.shelf);
        let sharp = full.filter(|shelf| shelf.holds(moment));
        self.playback = Playback::start(sharp.unwrap_or(&self.stream.warm).clone(), self.clock.clone());
        self.is_sharp = sharp.is_some() || self.is_saved();
        // Full quality comes back where its part in memory begins.
        self.sharper = full.filter(|_| sharp.is_none()).map(|shelf| Playback::start(shelf.clone(), self.clock.clone()));
    }

    /// Goes to the oldest moment in memory.
    pub fn go_to_oldest(&mut self) {
        self.go_to(Moment(0));
    }

    /// Goes back to what is live.
    pub fn go_live(&mut self) {
        self.go_to(Moment(i64::MAX / 2));
    }

    /// Stops at this picture, or goes on.
    pub fn pause_or_go_on(&mut self) {
        self.clock.pause_or_go_on(Instant::now());
        self.wants_live = !self.is_saved() && !self.is_paused() && self.is_live();
    }

    /// Whether the picture stands still because the viewer wanted it.
    pub fn is_paused(&self) -> bool {
        self.clock.is_paused()
    }

    /// Seconds between what the streamer does now and what shows, the way through Twitch included.
    pub fn behind(&self) -> f64 {
        (Moment::now() - self.moment()).max(0.0)
    }

    /// What keeps the stream from going on as usual.
    pub fn trouble(&self) -> Option<Trouble> {
        let full = self.full.as_ref().and_then(|full| full.shelf.trouble());
        full.or_else(|| self.stream.warm.trouble())
    }

    /// The moment that shows.
    pub fn moment(&self) -> Moment {
        self.clock.due(Instant::now())
    }

    /// The clock it runs on, and the segments with its sound.
    pub fn sound(&self) -> (Arc<Shelf>, Arc<Clock>) {
        (self.stream.warm.clone(), self.clock.clone())
    }

    /// What arrived between two moments, in the best quality that is there for all of it.
    pub fn stretch(&self, from: Moment, to: Moment) -> Vec<Arrived> {
        let full = self.full.as_ref().map(|full| &full.shelf).filter(|shelf| shelf.holds(from));
        full.unwrap_or(&self.stream.warm).stretch(from, to)
    }

    /// The format, size and bitrate of what shows, with a name for each.
    pub fn facts(&self) -> Vec<(String, String)> {
        let shelf = self.full.as_ref().filter(|_| self.is_sharp).map_or(&self.stream.warm, |full| &full.shelf);
        let Some(segment) = shelf.at(self.moment(), Duration::ZERO) else { return Vec::new() };
        let bits = segment.bytes.len() as f64 * 8.0;
        let rate = segment.video.packets.len() as f64 / segment.duration;
        vec![
            ("Format".to_owned(), segment.video.description()),
            ("Frame rate".to_owned(), format!("{rate:.0} fps")),
            ("Bitrate".to_owned(), format!("{:.1} Mbps", bits / segment.duration / 1e6)),
        ]
    }

    /// The lines and pictures per second of what shows, such as 1080p60.
    pub fn quality(&self) -> String {
        let shelf = self.full.as_ref().filter(|_| self.is_sharp).map_or(&self.stream.warm, |full| &full.shelf);
        let Some(segment) = shelf.at(self.moment(), Duration::ZERO) else { return String::new() };
        let rate = segment.video.packets.len() as f64 / segment.duration;
        let lines = segment.video.lines();
        if rate > 45.0 { format!("{lines}p{rate:.0}") } else { format!("{lines}p") }
    }

    /// Whether the picture has the best quality.
    pub fn is_sharp(&self) -> bool {
        self.is_sharp
    }

    /// How punctual the pictures were so far.
    pub fn punctuality(&self) -> Punctuality {
        self.playback.punctuality()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::segment::Track;

    #[test]
    fn a_channel_loads_only_while_it_is_warm() {
        let cache = std::env::temp_dir().join(format!("channel-{}", std::process::id()));
        let past = Arc::new(PastFolder::open(&cache, 0, 60.0).expect("a folder"));
        // There are no such files, so it would log a mistake and try again later.
        let channel = Channel::open("a:b", &past);
        assert!(channel.is_cold.load(Ordering::Relaxed) && channel.stream().is_none());
        channel.stay_warm(true);
        assert!(!channel.is_cold.load(Ordering::Relaxed));
        let is_closed = channel.is_closed.clone();
        drop(channel);
        while Arc::strong_count(&is_closed) > 1 {
            thread::sleep(Duration::from_millis(5));
        }
        fs::remove_dir_all(cache).expect("cleaned up");
    }

    #[test]
    fn the_past_goes_while_streams_still_load() {
        let cache = std::env::temp_dir().join(format!("past-{}", std::process::id()));
        let past = Arc::new(PastFolder::open(&cache, 0, 60.0).expect("a folder"));
        let mut stream = past.rewind().expect("a folder of its own");
        assert!(stream.put(Moment(0), b"video", 2.0).expect("a disk"));
        let _still_loading = past.clone();
        past.delete();
        assert_eq!(fs::read_dir(cache.join("rewind")).expect("a folder").count(), 0);
        assert!(stream.put(Moment(1), b"video", 2.0).is_err());
        fs::remove_dir_all(cache).expect("cleaned up");
    }

    #[test]
    fn a_picture_that_fell_behind_catches_up_unless_the_viewer_went_back() {
        let cache = std::env::temp_dir().join(format!("catching-up-{}", std::process::id()));
        let past = Arc::new(PastFolder::open(&cache, 0, 60.0).expect("a folder"));
        let warm = Arc::new(Shelf::new(KEPT, None, "test".to_owned()));
        for start in 0..14 {
            let video = Track { parameters: ffmpeg_next::codec::Parameters::new(), packets: Vec::new() };
            let start = Moment(start * 2_000_000);
            warm.put(Segment { start, duration: 2.0, video, audio: None, bytes: Vec::new(), origin: Moment(0) });
        }
        warm.begin();
        let stream = Arc::new(Stream { source: Source::Saved, warm, past });
        let mut screen = Screen::open(stream, SHORT_DELAY).expect("a screen");
        let now = Instant::now();

        screen.clock.go_on_from(screen.moment() + -8.0, now).expect("a stop");
        screen.catch_up(now + CALM / 2);
        assert!(!screen.is_live());
        screen.catch_up(now + CALM * 2);
        assert!(screen.is_live());

        screen.clock.go_on_from(screen.moment() + -8.0, now).expect("a stop");
        screen.stay_behind(SHORT_DELAY + 1.0);
        assert!(screen.is_live(), "another delay counts at once");

        screen.go_back(8.0);
        screen.catch_up(now + CALM * 2);
        assert!(!screen.is_live());
        fs::remove_dir_all(cache).ok();
    }

    #[test]
    fn a_stream_that_comes_back_replaces_the_old_one() {
        let (old, new) = (Arc::new(()), Arc::new(()));
        assert!(is_outdated(None, Some(&old)));
        assert!(!is_outdated(Some(&old), Some(&old)));
        assert!(!is_outdated(Some(&old), None));
        assert!(is_outdated(Some(&old), Some(&new)));
    }
}
