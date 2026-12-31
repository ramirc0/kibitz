//! Pieces of a stream, and the shelf that keeps the recent ones in memory.

use std::collections::VecDeque;
use std::io::Cursor;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use ffmpeg_next::format::context::{Input, StreamIo};
use ffmpeg_next::{Packet, Rational, codec, format, media};
use recorder::{Piece, Rewind};

use crate::log_file::Problem;
use crate::moment::{Clock, Moment};

/// Seconds by which a keyframe may come after the moment from which it is needed.
const KEYFRAME_ERROR: f64 = 0.1;

/// Seconds after which a stream has surely arrived.
const FRESH: f64 = 600.0;

/// The packets of one kind in a segment. Their timestamps are moments.
pub struct Track {
    /// What a decoder needs to know before the first packet.
    pub parameters: codec::Parameters,
    /// The packets in the order in which they are decoded.
    pub packets: Vec<Packet>,
}

impl Track {
    /// The width and height of the pictures.
    pub fn size(&self) -> (i32, i32) {
        // SAFETY: the parameters stay valid as long as this track.
        unsafe { ((*self.parameters.as_ptr()).width, (*self.parameters.as_ptr()).height) }
    }

    /// The codec and the size of the pictures.
    pub fn description(&self) -> String {
        let (width, height) = self.size();
        format!("{:?}, {width} x {height}", self.parameters.id())
    }
}

/// In which form a stream is sent, in words for the viewer.
#[derive(Debug, PartialEq, Eq)]
pub struct Facts {
    /// The lines and pictures per second, such as 1080p60.
    pub quality: String,
    /// The codec and the size of the pictures.
    pub format: String,
    /// The pictures per second.
    pub frame_rate: String,
    /// The bits per second.
    pub bitrate: String,
}

/// A piece of a stream, usually two seconds, that starts with a keyframe.
pub struct Segment {
    /// The moment of its first picture.
    pub start: Moment,
    /// Its length in seconds.
    pub duration: f64,
    /// The pictures.
    pub video: Track,
    /// The sound, if there is any.
    pub audio: Option<Track>,
    /// The segment as it arrived, for recording.
    pub bytes: Vec<u8>,
    /// The moment at which the clock of the stream itself was at zero. Every copy of a stream has the same clock.
    pub origin: Moment,
    /// When Twitch encoded it, if it says so.
    pub encoded: Option<Moment>,
}

// SAFETY: `codec::Parameters` is the only part that is not `Sync` on its own. A segment never changes after
// it was made, and reading the parameters from several threads is sound.
unsafe impl Sync for Segment {}

impl Segment {
    /// Takes apart what arrived for one segment, whose playlist says that it starts at `start`.
    pub fn read(bytes: Vec<u8>, start: Moment, duration: f64) -> Result<Self> {
        let io = StreamIo::from_read_seek(Cursor::new(bytes.clone()))?;
        let mut input = format::input_from_stream(io, None, None)?;
        let (video, audio, notes) = tracks(&mut input)?;
        let first = first_time(&video)?;
        Ok(Self {
            start,
            duration,
            video: dated(video, first, start),
            audio: audio.map(|track| dated(track, first, start)),
            bytes,
            origin: start + -first,
            encoded: encoding_time(&notes),
        })
    }

    /// In which form the stream is sent here.
    pub fn facts(&self) -> Facts {
        let (_, lines) = self.video.size();
        let rate = self.video.packets.len() as f64 / self.duration;
        let bits = self.bytes.len() as f64 * 8.0 / self.duration;
        Facts {
            quality: if rate > 45.0 { format!("{lines}p{rate:.0}") } else { format!("{lines}p") },
            format: self.video.description(),
            frame_rate: format!("{rate:.0} fps"),
            bitrate: format!("{:.1} Mbps", bits / 1e6),
        }
    }

    /// The same segment from the last keyframe on that is needed to show `moment`.
    pub fn starting_at(self, moment: Moment) -> Self {
        let is_early = |packet: &&Packet| {
            packet.is_key() && packet.pts().is_some_and(|time| Moment(time) - moment < KEYFRAME_ERROR)
        };
        let keyframe = self.video.packets.iter().skip(1).rfind(is_early);
        let shorter = keyframe.and_then(|packet| {
            let start = Moment(packet.pts()?);
            let bytes = without_start(&self.bytes, usize::try_from(packet.position()).ok()?)?;
            Self::read(bytes, start, self.end() - start).ok()
        });
        shorter.unwrap_or(self)
    }

    /// The same segment, moved by `seconds`.
    pub fn moved(&self, seconds: f64) -> Self {
        let moved = |track: &Track| {
            let mut track = Track { parameters: track.parameters.clone(), packets: track.packets.clone() };
            for packet in &mut track.packets {
                packet.set_pts(packet.pts().map(|time| (Moment(time) + seconds).0));
                packet.set_dts(packet.dts().map(|time| (Moment(time) + seconds).0));
            }
            track
        };
        Self {
            start: self.start + seconds,
            duration: self.duration,
            video: moved(&self.video),
            audio: self.audio.as_ref().map(moved),
            bytes: self.bytes.clone(),
            origin: self.origin + seconds,
            encoded: self.encoded,
        }
    }

    /// Whether Twitch had this video long before the moment that it is said to show, like that of an ad.
    pub fn is_old(&self) -> bool {
        self.encoded.is_some_and(|encoded| self.start - encoded > FRESH)
    }

    /// The moment right after its last picture.
    pub fn end(&self) -> Moment {
        self.start + self.duration
    }

    /// A segment without anything in it, for tests.
    #[cfg(test)]
    pub fn empty(start: Moment, duration: f64) -> Self {
        let video = Track { parameters: codec::Parameters::new(), packets: Vec::new() };
        Self { start, duration, video, audio: None, bytes: Vec::new(), origin: Moment(0), encoded: None }
    }
}

/// The bytes of a segment from the part on that holds the packet at `position`.
///
/// Twitch puts longer segments together from shorter ones, and each of these can be read without the ones before.
fn without_start(bytes: &[u8], position: usize) -> Option<Vec<u8>> {
    const TS_PACKET: usize = 188;
    if bytes.first() == Some(&0x47) {
        // Every part begins with the table of what the stream has, which is packet 0.
        let is_table =
            |start: &usize| bytes.get(start + 1..start + 3).is_some_and(|id| id[0] & 0x1f == 0 && id[1] == 0);
        let part = (0..=position / TS_PACKET).rev().map(|index| index * TS_PACKET).find(is_table)?;
        return Some(bytes[part..].to_vec());
    }
    // An MP4 has boxes. The ones before the first `moof` are its head, and each part begins with a `moof`.
    let (mut start, mut parts) = (0, Vec::new());
    while let Some(head) = bytes.get(start..start + 8) {
        if &head[4..] == b"moof" {
            parts.push(start);
        }
        let length = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        if length < 8 {
            return None;
        }
        start += length;
    }
    let part = parts.iter().rfind(|part| **part <= position)?;
    Some([&bytes[..parts[0]], &bytes[*part..]].concat())
}

/// Packets together with the unit of their timestamps.
struct Raw {
    track: Track,
    unit: Rational,
}

/// Collects the packets of the picture and of the sound, and what Twitch notes next to them.
fn tracks(input: &mut Input) -> Result<(Raw, Option<Raw>, Vec<u8>)> {
    let find = |kind| {
        input.streams().best(kind).map(|stream| {
            let raw = Raw {
                track: Track { parameters: stream.parameters().clone(), packets: Vec::new() },
                unit: stream.time_base(),
            };
            (stream.index(), raw)
        })
    };
    let mut video = find(media::Type::Video).context("no picture")?;
    let mut audio = find(media::Type::Audio);
    let mut notes = Vec::new();
    for (stream, packet) in input.packets() {
        if stream.index() == video.0 {
            video.1.track.packets.push(packet);
        } else if let Some(audio) = audio.as_mut().filter(|audio| audio.0 == stream.index()) {
            audio.1.track.packets.push(packet);
        } else if stream.parameters().medium() == media::Type::Data {
            notes.extend_from_slice(packet.data().unwrap_or_default());
        }
    }
    Ok((video.1, audio.map(|audio| audio.1), notes))
}

/// The time in the notes of Twitch at which it began to encode a segment.
fn encoding_time(notes: &[u8]) -> Option<Moment> {
    let notes = String::from_utf8_lossy(notes);
    let (_, rest) = notes.split_once("\"transc_r\":")?;
    let milliseconds: i64 = rest.split(|letter: char| !letter.is_ascii_digit()).next()?.parse().ok()?;
    Some(Moment(milliseconds.checked_mul(1000)?)).filter(|time| time.0 > 0)
}

/// The time of the first picture in seconds, on the clock of the stream.
fn first_time(video: &Raw) -> Result<f64> {
    let first = video.track.packets.iter().filter_map(Packet::pts).min().context("no timestamps")?;
    Ok(first as f64 * f64::from(video.unit))
}

/// Turns the timestamps of the stream into moments.
fn dated(raw: Raw, first: f64, start: Moment) -> Track {
    let mut track = raw.track;
    for packet in &mut track.packets {
        let moment = |time: i64| (start + (time as f64 * f64::from(raw.unit) - first)).0;
        packet.set_pts(packet.pts().map(moment));
        packet.set_dts(packet.dts().map(moment));
    }
    track
}

/// Reads a recording and cuts it into segments at its keyframes. The first one starts at `start`.
pub fn read_recording(path: &Path, start: Moment) -> Result<Vec<Segment>> {
    let mut input = format::input(path).with_context(|| path.display().to_string())?;
    let (video, audio, _) = tracks(&mut input)?;
    let first = first_time(&video)?;
    let (video, audio) = (dated(video, first, start), audio.map(|track| dated(track, first, start)));
    let starts: Vec<Moment> =
        video.packets.iter().filter(|packet| packet.is_key()).filter_map(Packet::pts).map(Moment).collect();
    if starts.len() < 2 {
        bail!("{} has fewer than two keyframes", path.display());
    }

    let within = |track: &Track, from: Moment, to: Moment| Track {
        parameters: track.parameters.clone(),
        packets: track
            .packets
            .iter()
            .filter(|packet| packet.pts().is_some_and(|time| (from.0..to.0).contains(&time)))
            .cloned()
            .collect(),
    };
    Ok(starts
        .windows(2)
        .map(|pair| Segment {
            start: pair[0],
            duration: pair[1] - pair[0],
            video: within(&video, pair[0], pair[1]),
            audio: audio.as_ref().map(|audio| within(audio, pair[0], pair[1])),
            bytes: Vec::new(),
            origin: start + -first,
            encoded: None,
        })
        .collect())
}

/// Seconds without video that a viewer notices.
pub const NOTICEABLE: f64 = 0.5;

/// A segment as it arrived, in memory or on disk.
pub enum Arrived {
    /// In memory.
    Here(Arc<Segment>),
    /// On disk.
    OnDisk(Piece<Moment>),
}

impl Arrived {
    /// The moment at which it starts.
    pub fn start(&self) -> Moment {
        match self {
            Self::Here(segment) => segment.start,
            Self::OnDisk(piece) => piece.key,
        }
    }

    /// Its length in seconds.
    pub fn duration(&self) -> f64 {
        match self {
            Self::Here(segment) => segment.duration,
            Self::OnDisk(piece) => piece.seconds,
        }
    }

    /// Its bytes. This can take a moment.
    pub fn bytes(&self) -> Result<Vec<u8>> {
        match self {
            Self::Here(segment) => Ok(segment.bytes.clone()),
            Self::OnDisk(piece) => Ok(piece.read()?),
        }
    }
}

/// What keeps a stream from going on as usual.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// There is an ad break. The copy without the ad has fewer pixels.
    SmallCopy,
    /// There is an ad break, and every copy has the ad.
    NoCopy,
    /// There is no connection since then.
    Lost(Instant),
    /// The stream is over.
    Over,
}

/// How far behind the picture stays, in lengths of the longest segment. Twitch's archive has segments of ten seconds,
/// which come up to 3.5 s after their end.
const RESERVE: f64 = 1.4;

/// Keeps the segments of one quality: the newest in memory, and the older ones on disk.
pub struct Shelf {
    segments: Mutex<VecDeque<Arc<Segment>>>,
    arrival: Condvar,
    /// When the newest segment arrived, and what the stream had up to there.
    arrived: Mutex<(Instant, Moment)>,
    /// The length of its longest segment so far in seconds. The next ad break is likely to have some as long.
    longest: Mutex<f64>,
    /// How many seconds it keeps in memory.
    kept: f64,
    /// What is on disk, in order.
    on_disk: Mutex<Vec<Piece<Moment>>>,
    /// Keeps the last minutes of a live stream there, with what went wrong the last time.
    rewind: Mutex<Option<(Rewind<Moment>, Problem)>>,
    /// Whether it has a recording, all of which is on disk.
    is_saved: bool,
    /// Whether everything that was there when it began to load has arrived.
    has_begun: AtomicBool,
    trouble: Mutex<Option<Trouble>>,
    /// Why something on disk could not be read.
    problem: Mutex<Problem>,
    /// The channel and quality, for the log.
    pub name: String,
}

impl Shelf {
    /// An empty shelf that keeps the last `kept` seconds in memory, and more in `rewind`. The log calls it `name`.
    pub fn new(kept: f64, rewind: Option<Rewind<Moment>>, name: String) -> Self {
        Self {
            segments: Mutex::default(),
            arrival: Condvar::new(),
            arrived: Mutex::new((Instant::now(), Moment(0))),
            longest: Mutex::default(),
            kept,
            on_disk: Mutex::default(),
            rewind: Mutex::new(rewind.map(|rewind| (rewind, Problem::default()))),
            is_saved: false,
            has_begun: AtomicBool::new(false),
            trouble: Mutex::default(),
            problem: Mutex::default(),
            name,
        }
    }

    /// A shelf with a recording, which stays on disk. Its pieces are in order.
    pub fn saved(pieces: Vec<Piece<Moment>>, name: String) -> Self {
        let mut shelf = Self::new(0.0, None, name);
        shelf.is_saved = true;
        shelf.grow(pieces);
        shelf
    }

    /// Notes what a recording that still runs has by now.
    pub fn grow(&self, pieces: Vec<Piece<Moment>>) {
        *self.on_disk() = pieces;
    }

    /// The moment at which a recording ends, or nothing if this is a live stream.
    pub fn saved_until(&self) -> Option<Moment> {
        self.on_disk().last().filter(|_| self.is_saved).map(|piece| piece.key + piece.seconds)
    }

    /// The end of the last segment before `moment`, and the start of the first one that ends after it.
    pub fn around(&self, moment: Moment) -> (Option<Moment>, Option<Moment>) {
        let (segments, pieces) = (self.segments(), self.on_disk());
        let (here, there) = (
            segments.partition_point(|segment| segment.end() <= moment),
            pieces.partition_point(|piece| piece.key + piece.seconds <= moment),
        );
        let before = segments.range(..here).next_back().map(|segment| segment.end());
        let before = before.max(pieces[..there].last().map(|piece| piece.key + piece.seconds));
        let after = segments.get(here).map(|segment| segment.start);
        (before, after.into_iter().chain(pieces.get(there).map(|piece| piece.key)).min())
    }

    /// The end of the newest segment in memory.
    pub fn newest(&self) -> Option<Moment> {
        self.segments().back().map(|segment| segment.end())
    }

    fn segments(&self) -> MutexGuard<'_, VecDeque<Arc<Segment>>> {
        self.segments.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn on_disk(&self) -> MutexGuard<'_, Vec<Piece<Moment>>> {
        self.on_disk.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the picture of `moment` is here, or one so soon after it that nobody notices.
    pub fn holds(&self, moment: Moment) -> bool {
        let is_soon = |start: Moment| start - moment < NOTICEABLE;
        self.segments().iter().any(|segment| is_soon(segment.start) && moment < segment.end())
            || self.first_on_disk(moment).is_some_and(|piece| is_soon(piece.key))
    }

    /// The first piece on disk that ends after `moment`.
    fn first_on_disk(&self, moment: Moment) -> Option<Piece<Moment>> {
        let pieces = self.on_disk();
        pieces.get(pieces.partition_point(|piece| piece.key + piece.seconds <= moment)).cloned()
    }

    /// The moment at which its oldest segment starts.
    pub fn oldest(&self) -> Option<Moment> {
        let on_disk = self.on_disk().first().map(|piece| piece.key);
        on_disk.or_else(|| self.segments().front().map(|segment| segment.start))
    }

    /// What arrived for the time between two moments.
    pub fn stretch(&self, from: Moment, to: Moment) -> Vec<Arrived> {
        let is_wanted = |start: Moment, seconds: f64| start + seconds > from && start < to;
        let in_memory: Vec<Arc<Segment>> =
            self.segments().iter().filter(|segment| is_wanted(segment.start, segment.duration)).cloned().collect();
        let before = in_memory.first().map_or(to, |segment| segment.start);
        let pieces = self.on_disk();
        let on_disk = pieces.iter().filter(|piece| piece.key + piece.seconds > from && piece.key < before).cloned();
        on_disk.map(Arrived::OnDisk).chain(in_memory.into_iter().map(Arrived::Here)).collect()
    }

    /// Notes that everything that was there when it began to load has arrived.
    pub fn begin(&self) {
        self.has_begun.store(true, Ordering::Relaxed);
    }

    /// Expects no more segments as long as those that came.
    pub fn forget_long_segments(&self) {
        *self.longest.lock().unwrap_or_else(PoisonError::into_inner) = 0.0;
    }

    /// Adds the newest segment and drops those that are too old. This can take as long as the disk does.
    pub fn put(&self, segment: Segment) {
        let segment = self.hold(segment, 0.0);
        if let Some((rewind, problem)) = self.rewind.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
            let kept = rewind.put(segment.start, &segment.bytes, segment.duration).map_err(Into::into);
            if let Some(problem) = problem.if_new(&kept) {
                log::warn!("{} cannot be kept on disk: {problem}", self.name);
            }
            *self.on_disk() = rewind.pieces().cloned().collect();
        }
    }

    /// Adds a part of an ad, which came `lead` seconds earlier than what follows it will. It stays out of the disk.
    pub fn put_ad(&self, segment: Segment, lead: f64) {
        self.hold(segment, lead);
    }

    /// Adds the newest segment to memory.
    fn hold(&self, segment: Segment, lead: f64) -> Arc<Segment> {
        let segment = Arc::new(segment);
        let mut segments = self.segments();
        let oldest = segment.end() + -self.kept;
        segments.push_back(segment.clone());
        while segments.front().is_some_and(|segment| segment.end() < oldest) {
            segments.pop_front();
        }
        *self.arrived.lock().unwrap_or_else(PoisonError::into_inner) = (Instant::now(), segment.end() + -lead);
        let mut longest = self.longest.lock().unwrap_or_else(PoisonError::into_inner);
        *longest = longest.max(segment.duration);
        drop(longest);
        drop(segments);
        self.arrival.notify_all();
        segment
    }

    /// A clock that stays `delay` seconds behind the stream, once the first segments are here.
    ///
    /// Once a segment was too long for that, it stays as far behind as such a segment needs.
    /// The delay counts from the arrival of the newest segment, so it is the same whenever this is called.
    pub fn clock(&self, delay: f64) -> Option<Clock> {
        let segments = self.segments();
        let (arrived, newest) = *self.arrived.lock().unwrap_or_else(PoisonError::into_inner);
        if segments.is_empty() || !self.has_begun.load(Ordering::Relaxed) {
            return None;
        }
        let longest = *self.longest.lock().unwrap_or_else(PoisonError::into_inner);
        Some(Clock::new(arrived, newest + -delay.max(longest * RESERVE)))
    }

    /// The moment that is `delay` seconds behind the newest one, or the end if nothing follows.
    pub fn live(&self, delay: f64) -> Option<Moment> {
        if let Some(end) = self.saved_until() {
            return Some(end);
        }
        Some(self.clock(delay)?.due(Instant::now()).min(self.newest()?))
    }

    /// What keeps the stream from going on as usual.
    pub fn trouble(&self) -> Option<Trouble> {
        *self.trouble.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes what keeps the stream from going on as usual, or that nothing does.
    pub fn note_trouble(&self, trouble: Option<Trouble>) {
        *self.trouble.lock().unwrap_or_else(PoisonError::into_inner) = trouble;
    }

    /// The segment that holds `moment`, or else the first one after it. Waits up to `patience` for it to arrive.
    pub fn at(&self, moment: Moment, patience: Duration) -> Option<Arc<Segment>> {
        if let Some(segment) = self.read(moment) {
            return Some(Arc::new(segment));
        }
        let find = |segments: &VecDeque<Arc<Segment>>| segments.iter().find(|segment| segment.end() > moment).cloned();
        let (segments, _) = self
            .arrival
            .wait_timeout_while(self.segments(), patience, |segments| find(segments).is_none())
            .unwrap_or_else(PoisonError::into_inner);
        find(&segments)
    }

    /// The first segment on disk that ends after `moment` and is not damaged, unless memory begins before it.
    fn read(&self, mut moment: Moment) -> Option<Segment> {
        loop {
            let piece = self.first_on_disk(moment)?;
            if self.segments().front().is_some_and(|oldest| oldest.start <= moment.max(piece.key)) {
                return None;
            }
            let bytes = piece.read();
            let is_damaged = bytes.is_ok();
            let read = bytes.map_err(Into::into).and_then(|bytes| Segment::read(bytes, piece.key, piece.seconds));
            if let Some(problem) = self.problem.lock().unwrap_or_else(PoisonError::into_inner).if_new(&read) {
                log::warn!("{}, on disk: {problem}", self.name);
            }
            match read {
                Ok(segment) => return Some(segment),
                Err(_) if is_damaged => moment = piece.key + piece.seconds,
                Err(_) => return None,
            }
        }
    }
}

impl Drop for Shelf {
    fn drop(&mut self) {
        // Deleting many files takes a moment, and the window may be waiting.
        let rewind = self.rewind.lock().unwrap_or_else(PoisonError::into_inner).take();
        thread::spawn(move || drop(rewind));
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::sync::mpsc;

    use recorder::RewindLimits;

    use super::*;

    #[test]
    fn a_segment_can_begin_at_a_later_keyframe() {
        let files: [&[u8]; 2] = [
            include_bytes!("../tests/files/stage/ferry/three-keyframes.ts"),
            include_bytes!("../tests/files/three-keyframes.mp4"),
        ];
        for bytes in files {
            let read = || Segment::read(bytes.to_vec(), Moment(10_000_000), 6.0).expect("a segment");
            let whole = read();
            let last = read().starting_at(Moment(13_950_000));
            assert!((last.start - Moment(14_000_000)).abs() < 0.01);
            assert!((last.end() - whole.end()).abs() < 0.01);
            assert!((last.origin - whole.origin).abs() < 0.01);
            assert_eq!((whole.video.packets.len(), last.video.packets.len()), (30, 10));
            assert!(last.audio.expect("sound").packets.len() >= 14);
            assert!((read().starting_at(Moment(13_000_000)).start - Moment(12_000_000)).abs() < 0.01);
            assert_eq!(read().starting_at(Moment(11_000_000)).start, whole.start);
        }
    }

    #[test]
    fn nobody_waits_for_a_slow_disk() {
        let folder = std::env::temp_dir().join(format!("slow-{}", std::process::id()));
        let disk = Rewind::open(&folder, Arc::new(RewindLimits::new(0, 60.0))).expect("a folder");
        // Writing to a pipe takes until somebody reads it.
        let pipe = folder.join("00000000");
        assert!(Command::new("mkfifo").arg(&pipe).status().expect("a pipe").success());
        let shelf = Shelf::new(60.0, Some(disk), "test".to_owned());
        thread::scope(|scope| {
            scope.spawn(|| shelf.put(Segment { bytes: vec![1; 10], ..Segment::empty(Moment(0), 2.0) }));
            thread::sleep(Duration::from_millis(50));
            let (answer, answered) = mpsc::channel();
            let shelf = &shelf;
            scope.spawn(move || answer.send((shelf.oldest(), shelf.saved_until())));
            let answered = answered.recv_timeout(Duration::from_millis(500));
            assert_eq!(std::fs::read(&pipe).expect("a segment"), [1; 10]);
            assert_eq!(answered, Ok((Some(Moment(0)), None)));
        });
    }

    #[test]
    fn a_damaged_piece_is_skipped() {
        let folder = std::env::temp_dir().join(format!("damaged-{}", std::process::id()));
        let mut disk = Rewind::open(&folder, Arc::new(RewindLimits::new(0, 60.0))).expect("a folder");
        let video: &[u8] = include_bytes!("../tests/files/stage/ferry/three-keyframes.ts");
        for (start, bytes) in [(0, video), (6, b"damaged"), (12, video)] {
            assert!(disk.put(Moment(start * 1_000_000), bytes, 6.0).expect("a disk"));
        }
        let shelf = Shelf::saved(disk.pieces().cloned().collect(), "test".to_owned());
        let start_at =
            |seconds: i64| shelf.at(Moment(seconds * 1_000_000), Duration::ZERO).map(|segment| segment.start);
        assert_eq!((start_at(1), start_at(7)), (Some(Moment(0)), Some(Moment(12_000_000))));
        drop(disk);
        assert_eq!(start_at(1), None, "a disk that was unplugged can come back");
    }

    #[test]
    fn an_ad_never_gets_to_the_disk() {
        let folder = std::env::temp_dir().join(format!("ads-{}", std::process::id()));
        let disk = Rewind::open(&folder, Arc::new(RewindLimits::new(0, 60.0))).expect("a folder");
        let shelf = Shelf::new(60.0, Some(disk), "test".to_owned());
        let segment = |start: i64| Segment { bytes: vec![1; 2000], ..Segment::empty(Moment(start * 1_000_000), 2.0) };
        shelf.put(segment(0));
        shelf.put_ad(segment(2), 0.0);
        shelf.put(segment(4));
        let on_disk: Vec<i64> = shelf.on_disk().iter().map(|piece| piece.key.0 / 1_000_000).collect();
        assert_eq!(on_disk, [0, 4]);
        assert_eq!(shelf.newest(), Some(Moment(6_000_000)));
        assert!(shelf.holds(Moment(3_000_000)), "the ad still plays");
    }

    #[test]
    fn what_is_live_ends_with_the_last_segment() {
        let shelf = Shelf::new(60.0, None, String::new());
        shelf.put(Segment::empty(Moment(0), 2.0));
        shelf.begin();
        assert!(shelf.live(4.0) < Some(Moment(1_900_000)));
        shelf.arrived.lock().expect("a time").0 = Instant::now().checked_sub(Duration::from_secs(9)).expect("a time");
        assert_eq!(shelf.live(4.0), Some(Moment(2_000_000)));
    }

    #[test]
    fn live_stays_further_behind_once_segments_were_long() {
        let shelf = Shelf::new(60.0, None, String::new());
        shelf.begin();
        let mut end = 0.0;
        let mut behind_after = |durations: &[f64]| {
            for duration in durations {
                shelf.put(Segment::empty(Moment(0) + end, *duration));
                end += duration;
            }
            (Moment(0) + end - shelf.live(4.0).expect("a moment")).round()
        };
        assert_eq!(behind_after(&[2.0; 3]), 4.0);
        assert_eq!(behind_after(&[10.0]), 14.0);
        // The next ad break would only stop the picture again.
        assert_eq!(behind_after(&[2.0; 40]), 14.0);
    }
}
