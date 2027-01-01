//! Open channels, which stay warm in the background, and the screens that show them.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use std::{fs, process, thread};

use anyhow::Result;
use recorder::{Piece, Rewind, RewindLimits};

use crate::info::duration;
use crate::live::Silence;
use crate::log_file::Problem;
use crate::moment::{Clock, Moment};
use crate::picture::Picture;
use crate::playback::{Playback, Punctuality};
use crate::segment::{Arrived, NOTICEABLE, Segment, Shelf, Trouble};
use crate::sound::Heard;
use crate::source::{Quality, Source};

/// Seconds between the newest segment and the picture. During ads, video comes in pieces of 10 to 12 s, up to 4 s after
/// their end.
pub const DELAY: f64 = 16.0;

/// The same for somebody who talks with the streamer. One slow download can take 2 s.
pub const SHORT_DELAY: f64 = 5.0;

/// Seconds without a picture in an ad break that are over before a cover would help.
const BRIEF: f64 = 1.0;

/// Seconds behind the usual delay that nobody has to know about. Segments arrive a little early or late.
const NEARLY_LIVE: f64 = 2.5;

/// The share of the delay by which a picture may be late and still count as live.
const NEARLY_LIVE_SHARE: f64 = 0.4;

/// How long the picture runs well before it makes up for a stop. A shaky connection would only stop it again.
const CALM: Duration = Duration::from_secs(20);

/// Seconds of a stream that stay in memory.
const KEPT: f64 = 30.0;

/// Seconds of the first segment in full quality that must still be ahead, so that the second one arrives in time.
const HEAD_START: f64 = 0.75;

/// How long after its last segment a stream is over, whatever the reason.
const GONE_AFTER: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 30_000 });

/// How long an offline channel is left alone.
const RETRY: Duration = Duration::from_secs(30);

/// Seconds that a quality still has when the other one gets ready to step in.
const SPARE: f64 = 0.25;

/// Seconds by which a segment may be later than in the other quality before that one steps in.
const GRACE: f64 = 1.0;

/// The folder in which open channels keep their past.
pub struct PastFolder {
    /// There is none once it is deleted.
    folder: Mutex<Option<PathBuf>>,
    /// How much of each stream stays, and how much of the disk stays free.
    pub limits: Arc<RewindLimits>,
    count: AtomicU32,
}

impl PastFolder {
    /// A folder of its own for this run, inside `cache`. What runs that crashed have left there goes away.
    pub fn open(cache: &Path, limits: RewindLimits) -> Self {
        let (parent, own) = (cache.join("rewind"), process::id());
        for left in fs::read_dir(&parent).into_iter().flatten().flatten() {
            let process = left.file_name().to_string_lossy().parse();
            if process.is_ok_and(|process| process == own || !is_running(process))
                && let Err(error) = fs::remove_dir_all(left.path())
            {
                log::warn!("{} stays: {error}", left.path().display());
            }
        }
        let folder = Mutex::new(Some(parent.join(own.to_string())));
        Self { folder, limits: Arc::new(limits), count: AtomicU32::new(0) }
    }

    fn folder(&self) -> MutexGuard<'_, Option<PathBuf>> {
        self.folder.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Deletes it with all that it has. Streams that still load keep nothing more.
    ///
    /// The threads of the streams own it too, and at the end of the app they do not get to drop it.
    pub fn delete(&self) {
        if let Some(folder) = self.folder().take() {
            // A segment that arrives in between keeps the folder from going at once.
            let _ = fs::remove_dir_all(&folder).or_else(|_| fs::remove_dir_all(&folder));
        }
    }

    fn rewind(&self) -> Option<Rewind<Moment>> {
        let folder = self.folder();
        let folder = folder.as_ref()?;
        let own = folder.join(self.count.fetch_add(1, Ordering::Relaxed).to_string());
        fs::create_dir_all(folder)
            .and_then(|()| Rewind::open(&own, self.limits.clone()))
            .inspect_err(|error| log::warn!("going back is short: {error}"))
            .ok()
    }
}

impl Drop for PastFolder {
    fn drop(&mut self) {
        self.delete();
    }
}

/// Whether a process of this user has the number.
fn is_running(process: u32) -> bool {
    // SAFETY: signal 0 is never sent.
    process.try_into().is_ok_and(|process| unsafe { libc::kill(process, 0) == 0 })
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
    /// The name of its channel.
    name: String,
    /// Where its segments come from.
    source: Mutex<Arc<Source>>,
    warm: Arc<Shelf>,
    past: Arc<PastFolder>,
}

impl Stream {
    /// Whether every copy has an ad at the moment.
    pub fn has_only_ads(&self) -> bool {
        self.warm.trouble() == Some(Trouble::NoCopy)
    }

    /// The moment that is `delay` seconds behind the newest one, or the end of a recording.
    pub fn live(&self, delay: f64) -> Option<Moment> {
        self.warm.live(delay)
    }

    /// The oldest segment in warm quality.
    pub fn warm_segment(&self) -> Option<Arc<Segment>> {
        self.warm.at(Moment(0), Duration::ZERO)
    }

    fn source(&self) -> Arc<Source> {
        self.source.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Opens the source again if it is still the one that is `broken`. Every quality goes on there.
    fn reopen(&self, broken: &Arc<Source>) -> Result<()> {
        let mut source = self.source.lock().unwrap_or_else(PoisonError::into_inner);
        if Arc::ptr_eq(&source, broken) {
            *source = Arc::new(broken.again(&self.name)?);
        }
        Ok(())
    }

    /// Loads the warm quality until `ended` is set or the stream is over. When a session breaks, another one goes on.
    fn stay_warm(&self, ended: &AtomicBool) -> Result<()> {
        let mut alive = Instant::now();
        loop {
            let (source, newest) = (self.source(), self.warm.newest());
            let followed = source.follow(Quality::Warm, &self.warm, newest, ended);
            let Err(error) = &followed else { return followed };
            if self.warm.newest() != newest {
                alive = Instant::now();
            }
            if ended.load(Ordering::Relaxed) || alive.elapsed() > GONE_AFTER {
                self.warm.note_trouble(Some(Trouble::Over));
                return followed;
            }
            match self.reopen(&source) {
                Ok(()) => {
                    log::info!("{} goes on in a new session: {error:#}", self.name);
                    if error.is::<Silence>() {
                        alive = Instant::now();
                    }
                }
                Err(_) => thread::sleep(GONE_AFTER / 30),
            }
        }
    }

    /// Loads another quality from what is due on `clock`, until `ended` is set or the stream is over.
    fn load(&self, quality: Quality, shelf: &Shelf, clock: &Clock, ended: &AtomicBool) {
        let mut problem = Problem::default();
        loop {
            let (source, newest) = (self.source(), shelf.newest());
            let due = clock.due(Instant::now()) + HEAD_START;
            let from = newest.map_or(due, |newest| newest.max(due));
            let followed = source.follow(quality, shelf, Some(from), ended);
            if let Some(problem) = problem.if_new(&followed) {
                log::warn!("{}: {problem}", shelf.name);
            }
            if followed.is_err() && shelf.newest() != newest && self.reopen(&source).is_ok() {
                continue;
            }
            let retry = Instant::now() + if followed.is_err() { GONE_AFTER / 10 } else { RETRY };
            while Instant::now() < retry {
                if ended.load(Ordering::Relaxed) || self.warm.trouble() == Some(Trouble::Over) {
                    return;
                }
                thread::sleep(Duration::from_millis(500));
            }
            // Twitch gives new addresses then.
            let _ = self.reopen(&source);
        }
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
                // While a channel is offline, every try fails in the same way.
                let mut problem = Problem::default();
                while !is_closed.load(Ordering::Relaxed) {
                    if is_cold.load(Ordering::Relaxed) {
                        thread::park();
                        continue;
                    }
                    if let Some(problem) = problem.if_new(&keep_warm(&name, &past, &stream, &is_cold)) {
                        log::warn!("{name}: {problem}");
                    }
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
        let stream =
            Stream { name: name.to_owned(), source: Mutex::new(Arc::new(Source::Saved)), warm, past: past.clone() };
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
    let source = Mutex::new(Arc::new(Source::open(name)?));
    let warm = Arc::new(Shelf::new(KEPT, past.rewind(), format!("{name}, warm,")));
    let stream = Arc::new(Stream { name: name.to_owned(), source, warm, past: past.clone() });
    *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(stream.clone());
    let result = stream.stay_warm(ended);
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
    /// The playback in another quality, until its first picture is due.
    next: Option<Playback>,
    /// How punctual the playbacks before this one were.
    earlier: Punctuality,
    full: Option<Full>,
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
        let playback = Playback::start(stream.warm.clone(), clock.clone(), None);
        let earlier = Punctuality::default();
        Some(Self { stream, clock, playback, next: None, earlier, full: None, delay, wants_live: !is_saved })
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

    /// Keeps the picture going, whatever is missing or late. This belongs to every refresh.
    pub fn keep_going(&mut self, now: Instant) {
        self.skip_gaps();
        self.choose_quality(now);
        self.catch_up(now);
    }

    /// Lets the small stream step in where full quality is missing, and full quality where it goes on.
    fn choose_quality(&mut self, now: Instant) {
        let Some(full) = self.full.as_ref().map(|full| &full.shelf) else { return };
        let (warm, playing) = (&self.stream.warm, &self.playback.shelf);
        let due = self.clock.due(now);
        let soon = due + SPARE;
        let best = if full.holds(soon) {
            full
        } else if !playing.holds(soon) && warm.holds(soon) && (playing.holds(due) || !playing.holds(due + -GRACE)) {
            warm
        } else {
            return;
        };
        if Arc::ptr_eq(best, playing) {
            self.next = None;
        } else if self.next.as_ref().is_none_or(|next| !Arc::ptr_eq(best, &next.shelf)) {
            if Arc::ptr_eq(best, warm) {
                log::info!("{} has nothing at the moment, so the small stream steps in", playing.name);
            }
            let stopped = playing.newest().filter(|end| *end < due);
            self.next = Some(Playback::start(best.clone(), self.clock.clone(), stopped));
        }
    }

    /// Skips what is missing, and stops at the end of a recording. What is live and late is waited for.
    fn skip_gaps(&mut self) {
        if self.is_paused() {
            return;
        }
        let moment = self.moment();
        if self.wants_live && self.is_live() {
            // What follows may be decoded already, so only the clock moves.
            if let Some((_, next)) = self.gap_at(moment).filter(|(_, next)| Some(*next) <= self.live()) {
                self.clock.shift(next - moment);
            }
            return;
        }
        if let Some(end) = self.stream.warm.saved_until().filter(|end| *end <= moment) {
            self.go_to(end + -0.1);
            self.pause_or_go_on();
        } else if self.gap_at(moment).is_some() {
            self.go_to(if self.wants_live { Moment(i64::MAX / 2) } else { moment });
        }
    }

    /// Where something is missing in every quality around `moment`: the end of what comes before, if there is
    /// anything, and the start of what follows.
    fn gap_at(&self, moment: Moment) -> Option<(Option<Moment>, Moment)> {
        let warm = self.stream.warm.around(moment);
        let full = self.full.as_ref().map(|full| full.shelf.around(moment)).unwrap_or_default();
        let next = warm.1.into_iter().chain(full.1).min()?;
        (next - moment > NOTICEABLE).then(|| (warm.0.max(full.0), next))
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
    fn catch_up(&mut self, now: Instant) {
        if self.wants_live && !self.is_live() && self.clock.has_run(now) > CALM {
            log::info!("{} catches up", self.stream.warm.name);
            self.go_live();
        }
    }

    /// What counts as live in every quality that it shows. Full quality that stopped before that does not count.
    fn live(&self) -> Option<Moment> {
        let warm = self.stream.live(self.delay)?;
        let full = self.full.as_ref().map(|full| &full.shelf).filter(|shelf| shelf.newest() > Some(warm));
        Some(full.and_then(|shelf| shelf.live(self.delay)).map_or(warm, |full| full.min(warm)))
    }

    /// Whether it shows the newest picture that it can.
    pub fn is_live(&self) -> bool {
        self.live().is_none_or(|live| live - self.moment() < NEARLY_LIVE.max(self.delay * NEARLY_LIVE_SHARE))
    }

    /// Whether nothing follows the picture that shows.
    pub fn is_at_end(&self) -> bool {
        let full = self.full.as_ref().and_then(|full| full.shelf.newest());
        self.stream.warm.newest().max(full) <= Some(self.moment())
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
        let name = format!("{}, full,", self.stream.name);
        let shelf = Arc::new(Shelf::new(KEPT, self.stream.past.rewind(), name));
        let end = EndOnDrop::default();
        thread::spawn({
            let (stream, shelf, clock) = (self.stream.clone(), shelf.clone(), self.clock.clone());
            let ended = end.0.clone();
            move || stream.load(quality, &shelf, &clock, &ended)
        });
        self.full = Some(Full { quality, shelf, _end: end });
    }

    /// Whether another picture is due at `now`.
    pub fn is_due(&self, now: Instant) -> bool {
        self.playback.is_due(now) || self.next.as_ref().is_some_and(|next| next.is_due(now))
    }

    /// The picture that is due at `now`. The display refreshes every `refresh` seconds.
    pub fn picture(&mut self, now: Instant, refresh: f64) -> Option<Picture> {
        // Every quality runs on one clock. What is due in the next one is the picture that would have come anyway.
        if let Some(next) = self.next.take_if(|next| next.is_due(now)) {
            self.earlier = self.punctuality();
            self.playback = next;
        }
        self.playback.picture(now, refresh)
    }

    /// Goes back by `seconds`, or ahead if they are negative, as far as memory reaches.
    pub fn go_back(&mut self, seconds: f64) {
        // Without new segments, the clock runs past the last picture.
        let shown = self.live().map_or(self.moment(), |live| live.min(self.moment()));
        let mut moment = shown + -seconds;
        // Nobody would get back past a gap if it counted.
        while seconds > 0.0
            && let Some((Some(before), next)) = self.gap_at(moment)
        {
            moment = before + (moment - next);
        }
        self.go_to(moment);
    }

    /// Goes to a moment, or to the closest one that is there.
    pub fn go_to(&mut self, moment: Moment) {
        let now = Instant::now();
        let Some((oldest, live)) = self.range() else { return };
        let moment = moment.min(live).max(oldest);
        let moment = self.gap_at(moment).map_or(moment, |(_, next)| next.min(live));
        self.clock.shift(moment - self.clock.due(now));
        self.wants_live = !self.is_saved() && self.is_live();
        let full = self.full.as_ref().map(|full| &full.shelf).filter(|shelf| shelf.holds(moment));
        self.earlier = self.punctuality();
        self.playback = Playback::start(full.unwrap_or(&self.stream.warm).clone(), self.clock.clone(), None);
        self.next = None;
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

    /// Seconds of video that have arrived beyond the moment that shows, in full quality and in the small one. Below
    /// zero, it is missing.
    pub fn ahead(&self) -> (Option<f64>, Option<f64>) {
        let ahead = |shelf: &Shelf| shelf.newest().map(|newest| newest - self.moment());
        (self.full.as_ref().and_then(|full| ahead(&full.shelf)), ahead(&self.stream.warm))
    }

    /// What keeps the stream from going on as usual. The small stream steps in where full quality is missing.
    pub fn trouble(&self) -> Option<Trouble> {
        let warm = self.stream.warm.trouble();
        match self.full.as_ref().and_then(|full| full.shelf.trouble()) {
            Some(Trouble::NoCopy) if warm.is_none() => Some(Trouble::SmallCopy),
            Some(Trouble::Lost(_) | Trouble::Over) if warm.is_none() => None,
            full => full.or(warm),
        }
    }

    /// For how many seconds there has been nothing to show because every copy has the ad.
    pub fn without_picture_in_ad_break(&self) -> Option<f64> {
        let (full, warm) = self.ahead();
        let missing = -full.into_iter().chain(warm).reduce(f64::max)?;
        (self.trouble() == Some(Trouble::NoCopy) && missing > BRIEF).then_some(missing)
    }

    /// The moment that shows.
    pub fn moment(&self) -> Moment {
        self.clock.due(Instant::now())
    }

    /// What there is to hear.
    pub fn sound(&self) -> Heard {
        let full = self.full.as_ref().map(|full| full.shelf.clone());
        Heard { warm: self.stream.warm.clone(), full, clock: self.clock.clone() }
    }

    /// What arrived between two moments, in the best quality that is there for all of it.
    pub fn stretch(&self, from: Moment, to: Moment) -> Vec<Arrived> {
        let warm = self.stream.warm.stretch(from, to);
        let Some(full) = self.full.as_ref().map(|full| full.shelf.stretch(from, to)) else { return warm };
        let seconds = |stretch: &[Arrived]| -> f64 {
            stretch.iter().map(|piece| (piece.start() + piece.duration()).min(to) - piece.start().max(from)).sum()
        };
        if seconds(&full) + NOTICEABLE < seconds(&warm) { warm } else { full }
    }

    /// Whether the picture has the best quality.
    pub fn is_sharp(&self) -> bool {
        self.is_saved() || !Arc::ptr_eq(&self.playback.shelf, &self.stream.warm)
    }

    /// Notes that the window comes back into sight at `now`.
    pub fn settle(&mut self, now: Instant) {
        self.playback.settle(now);
        self.next.iter_mut().for_each(|next| next.settle(now));
    }

    /// How punctual the pictures were so far.
    pub fn punctuality(&self) -> Punctuality {
        self.earlier + self.playback.punctuality()
    }
}

#[cfg(test)]
mod tests {
    use std::ops::Range;

    use super::*;
    use crate::segment::{Track, read_recording};

    /// A stream that has these seconds of video in the background, and a screen that shows `moment` in full quality.
    struct Trial {
        cache: PathBuf,
        warm: Arc<Shelf>,
        full: Arc<Shelf>,
        screen: Screen,
    }

    impl Trial {
        fn start(warm: Range<i64>, full: Range<i64>, moment: f64) -> Self {
            static COUNT: AtomicU32 = AtomicU32::new(0);
            let number = COUNT.fetch_add(1, Ordering::Relaxed);
            let cache = std::env::temp_dir().join(format!("screen-{}-{number}", process::id()));
            let past = Arc::new(PastFolder::open(&cache, RewindLimits::new(0, 60.0)));
            let shelf = |seconds: Range<i64>| {
                let shelf = Arc::new(Shelf::new(KEPT, None, "test".to_owned()));
                video(seconds).for_each(|segment| shelf.put(segment));
                shelf.begin();
                shelf
            };
            let (warm, full) = (shelf(warm), shelf(full));
            let stream = Arc::new(Stream {
                name: String::new(),
                source: Mutex::new(Arc::new(Source::Saved)),
                warm: warm.clone(),
                past,
            });
            let mut screen = Screen::open(stream, SHORT_DELAY).expect("a screen");
            screen.full = Some(Full { quality: Quality::BEST, shelf: full.clone(), _end: EndOnDrop::default() });
            screen.clock.shift(Moment(0) + moment - screen.moment());
            screen.playback = Playback::start(full.clone(), screen.clock.clone(), None);
            Self { cache, warm, full, screen }
        }

        /// Shows what is due for this long. Returns the longest time between two new pictures in seconds.
        fn watch(&mut self, time: Duration) -> f64 {
            let (start, mut last, mut longest) = (Instant::now(), Instant::now(), 0.0_f64);
            let mut shown = self.screen.picture(start, 0.02).map(|picture| picture.moment);
            while start.elapsed() < time {
                thread::sleep(Duration::from_millis(5));
                let now = Instant::now();
                self.screen.keep_going(now);
                let moment = self.screen.picture(now, 0.02).map(|picture| picture.moment);
                if moment != shown {
                    (shown, last) = (moment, now);
                }
                longest = longest.max((now - last).as_secs_f64());
            }
            longest
        }
    }

    #[test]
    fn a_broken_session_does_not_end_the_stream() {
        let cache = std::env::temp_dir().join(format!("broken-session-{}", process::id()));
        let past = Arc::new(PastFolder::open(&cache, RewindLimits::new(0, 60.0)));
        let warm = Arc::new(Shelf::new(KEPT, None, "test".to_owned()));
        let source = Mutex::new(Arc::new(Source::Fragile(4)));
        let stream = Stream { name: "test".to_owned(), source, warm, past };
        assert!(stream.stay_warm(&AtomicBool::new(false)).is_err());
        assert_eq!(stream.warm.newest(), Some(Moment(8_000_000)), "every session goes on where the last one broke");
        assert_eq!(stream.warm.trouble(), Some(Trouble::Over), "now the channel is offline");
        let _ = fs::remove_dir_all(&cache);
    }

    #[test]
    fn a_streamer_who_is_away_does_not_end_the_stream() {
        let cache = std::env::temp_dir().join(format!("silent-session-{}", process::id()));
        let past = Arc::new(PastFolder::open(&cache, RewindLimits::new(0, 60.0)));
        let warm = Arc::new(Shelf::new(KEPT, None, "test".to_owned()));
        let source = Mutex::new(Arc::new(Source::Silent(6)));
        let stream = Stream { name: "test".to_owned(), source, warm, past };
        assert!(stream.stay_warm(&AtomicBool::new(false)).is_err());
        assert!(matches!(*stream.source(), Source::Silent(0)), "it stays as long as the channel is online");
        assert_eq!(stream.warm.trouble(), Some(Trouble::Over), "now the channel is offline");
        let _ = fs::remove_dir_all(&cache);
    }

    impl Drop for Trial {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.cache);
        }
    }

    /// Segments of two seconds with five pictures per second. The seconds are even.
    fn video(seconds: Range<i64>) -> impl Iterator<Item = Segment> {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/files/stage/ferry/three-keyframes.ts");
        let segment = read_recording(&file, Moment(0)).expect("a file with video").remove(0);
        seconds.step_by(2).map(move |second| segment.moved(second as f64))
    }

    /// After a restart of the computer, the app can get the number again that it had.
    #[test]
    fn what_a_crash_left_does_not_keep_the_app_from_starting() {
        let cache = std::env::temp_dir().join(format!("crashed-{}", process::id()));
        let left = cache.join("rewind").join(process::id().to_string()).join("0");
        fs::create_dir_all(&left).expect("a folder");
        let past = PastFolder::open(&cache, RewindLimits::new(0, 60.0));
        assert!(!left.exists());
        drop(past);
        fs::remove_dir_all(cache).expect("cleaned up");
    }

    #[test]
    fn the_small_stream_steps_in_where_full_quality_is_missing() {
        let mut trial = Trial::start(0..20, 0..6, 5.0);
        assert!(trial.screen.is_sharp());
        let longest = trial.watch(Duration::from_millis(1_800));
        assert!(longest < 0.6, "the picture stood still for {longest:.2} s");
        assert!(!trial.screen.is_sharp());
        assert!(trial.screen.punctuality().due >= 5, "both qualities count");
        video(6..20).for_each(|segment| trial.full.put(segment));
        let longest = trial.watch(Duration::from_millis(600));
        assert!(longest < 0.6, "the picture stood still for {longest:.2} s");
        assert!(trial.screen.is_sharp());
    }

    #[test]
    fn a_stream_that_comes_late_in_every_quality_stays_in_full_quality() {
        let mut trial = Trial::start(0..6, 0..6, 5.0);
        trial.watch(Duration::from_millis(1_200));
        video(6..8).for_each(|segment| trial.warm.put(segment));
        trial.watch(Duration::from_millis(300));
        assert!(trial.screen.is_sharp());
        video(6..8).for_each(|segment| trial.full.put(segment));
        trial.watch(Duration::from_millis(100));
        assert!(trial.screen.is_sharp() && trial.screen.clock.stands_still(Instant::now()));
        assert!((trial.screen.moment() - Moment(6_000_000)).abs() < 0.01, "nothing is left out");
    }

    #[test]
    fn an_ad_break_covers_the_picture_once_nothing_is_left_to_show() {
        let trial = Trial::start(0..10, 0..6, 8.0);
        assert_eq!(trial.screen.without_picture_in_ad_break(), None);
        for shelf in [&trial.warm, &trial.full] {
            shelf.note_trouble(Some(Trouble::NoCopy));
        }
        assert_eq!(trial.screen.without_picture_in_ad_break(), None, "the small stream has two seconds left");
        trial.screen.clock.shift(12.0);
        let missing = trial.screen.without_picture_in_ad_break().expect("nothing to show");
        assert!((missing - 10.0).abs() < 0.1, "{missing}");
        trial.warm.note_trouble(None);
        assert_eq!(trial.screen.without_picture_in_ad_break(), None, "the small stream has no ad");
    }

    #[test]
    fn a_viewer_who_went_back_gets_past_a_gap_both_ways() {
        let mut trial = Trial::start(0..6, 0..6, 5.0);
        for shelf in [&trial.warm, &trial.full] {
            video(10..30).for_each(|segment| shelf.put(segment));
        }
        trial.screen.go_to(Moment(5_400_000));
        let longest = trial.watch(Duration::from_millis(1_500));
        assert!(longest < 0.6, "the picture stood still for {longest:.2} s");
        assert!(trial.screen.moment() > Moment(10_000_000));

        trial.screen.go_to(Moment(11_000_000));
        trial.screen.go_back(2.0);
        assert!((trial.screen.moment() - Moment(5_000_000)).abs() < 0.1, "{:?}", trial.screen.moment());

        trial.screen.pause_or_go_on();
        for shelf in [&trial.warm, &trial.full] {
            video(30..50).for_each(|segment| shelf.put(segment));
        }
        trial.watch(Duration::from_millis(100));
        assert!((trial.screen.moment() - Moment(5_000_000)).abs() < 0.1, "it is paused");
        trial.screen.pause_or_go_on();
        trial.watch(Duration::from_millis(100));
        assert!(trial.screen.moment() >= Moment(18_000_000), "the rest is gone");
    }

    #[test]
    fn a_live_picture_does_not_wait_where_video_is_missing() {
        // The pictures after the hole are here already.
        let mut trial = Trial::start(0..20, 0..20, 19.6);
        for shelf in [&trial.warm, &trial.full] {
            video(21..27).for_each(|segment| shelf.put(segment));
        }
        assert!(trial.screen.is_live());
        let longest = trial.watch(Duration::from_millis(1_500));
        assert!(longest < 0.6, "the picture stood still for {longest:.2} s");
        assert!(trial.screen.is_live() && trial.screen.wants_live);
    }

    #[test]
    fn a_stream_that_is_over_still_plays_to_its_last_picture() {
        let trial = Trial::start(0..20, 0..18, 17.0);
        let clock = &trial.screen.clock;
        assert!(trial.screen.is_live() && !trial.screen.is_at_end());
        clock.shift(2.0);
        assert!(!trial.screen.is_at_end(), "the small stream still has a second");
        clock.shift(1.0);
        assert!(trial.screen.is_at_end());
    }

    #[test]
    fn a_clip_has_the_quality_that_is_there_for_all_of_it() {
        let trial = Trial::start(0..20, 0..12, 11.0);
        let clip = |from: i64, to: i64| {
            let pieces = trial.screen.stretch(Moment(from * 1_000_000), Moment(to * 1_000_000));
            let is_full = |piece: &Arrived| match piece {
                Arrived::Here(segment) => {
                    trial.full.at(segment.start, Duration::ZERO).is_some_and(|other| Arc::ptr_eq(segment, &other))
                }
                Arrived::OnDisk(_) => false,
            };
            (pieces.len(), pieces.iter().all(is_full))
        };
        assert_eq!(clip(4, 12), (4, true));
        assert_eq!(clip(4, 16), (6, false));
    }

    #[test]
    fn a_channel_loads_only_while_it_is_warm() {
        let cache = std::env::temp_dir().join(format!("channel-{}", process::id()));
        let past = Arc::new(PastFolder::open(&cache, RewindLimits::new(0, 60.0)));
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
        assert!(!cache.exists());
    }

    #[test]
    fn the_past_goes_while_streams_still_load() {
        let cache = std::env::temp_dir().join(format!("past-{}", process::id()));
        let past = Arc::new(PastFolder::open(&cache, RewindLimits::new(0, 60.0)));
        let mut stream = past.rewind().expect("a folder of its own");
        assert!(stream.put(Moment(0), b"video", 2.0).expect("a disk"));
        let _still_loading = past.clone();
        past.delete();
        assert!(stream.put(Moment(1), b"video", 2.0).is_err());
        assert!(past.rewind().is_none(), "a stream that opens now");
        assert_eq!(fs::read_dir(cache.join("rewind")).expect("a folder").count(), 0);
        fs::remove_dir_all(cache).expect("cleaned up");
    }

    #[test]
    fn a_picture_that_fell_behind_catches_up_unless_the_viewer_went_back() {
        let cache = std::env::temp_dir().join(format!("catching-up-{}", process::id()));
        let past = Arc::new(PastFolder::open(&cache, RewindLimits::new(0, 60.0)));
        let warm = Arc::new(Shelf::new(KEPT, None, "test".to_owned()));
        for start in 0..14 {
            let video = Track { parameters: ffmpeg_next::codec::Parameters::new(), packets: Vec::new() };
            let start = Moment(start * 2_000_000);
            warm.put(Segment {
                start,
                duration: 2.0,
                video,
                audio: None,
                bytes: Vec::new(),
                origin: Moment(0),
                encoded: None,
            });
        }
        warm.begin();
        let stream = Arc::new(Stream { name: String::new(), source: Mutex::new(Arc::new(Source::Saved)), warm, past });
        let mut screen = Screen::open(stream, DELAY).expect("a screen");
        let now = Instant::now();

        screen.clock.go_on_from(screen.moment() + -3.5, now).expect("a stop");
        let before = screen.moment();
        screen.catch_up(now + CALM * 2);
        assert!(screen.moment() - before < 0.5, "a jump is worse than being a little late");

        screen.stay_behind(SHORT_DELAY);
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
