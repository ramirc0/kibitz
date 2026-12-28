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

use crate::moment::{Clock, Moment};

/// The packets of one kind in a segment. Their timestamps are moments.
pub struct Track {
    /// What a decoder needs to know before the first packet.
    pub parameters: codec::Parameters,
    /// The packets in the order in which they are decoded.
    pub packets: Vec<Packet>,
}

impl Track {
    /// The codec and the size of the pictures.
    pub fn description(&self) -> String {
        // SAFETY: the parameters stay valid as long as this track.
        let (width, height) = unsafe { ((*self.parameters.as_ptr()).width, (*self.parameters.as_ptr()).height) };
        format!("{:?}, {width} x {height}", self.parameters.id())
    }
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
}

// SAFETY: `codec::Parameters` is the only part that is not `Sync` on its own. A segment never changes after
// it was made, and reading the parameters from several threads is sound.
unsafe impl Sync for Segment {}

impl Segment {
    /// Takes apart what arrived for one segment, whose playlist says that it starts at `start`.
    pub fn read(bytes: Vec<u8>, start: Moment, duration: f64) -> Result<Self> {
        let io = StreamIo::from_read_seek(Cursor::new(bytes.clone()))?;
        let mut input = format::input_from_stream(io, None, None)?;
        let (video, audio) = tracks(&mut input)?;
        let first = first_time(&video)?;
        Ok(Self {
            start,
            duration,
            video: dated(video, first, start),
            audio: audio.map(|track| dated(track, first, start)),
            bytes,
        })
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
        }
    }

    /// The moment right after its last picture.
    pub fn end(&self) -> Moment {
        self.start + self.duration
    }
}

/// Packets together with the unit of their timestamps.
struct Raw {
    track: Track,
    unit: Rational,
}

/// Collects the packets of the picture and of the sound.
fn tracks(input: &mut Input) -> Result<(Raw, Option<Raw>)> {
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
    for (stream, packet) in input.packets() {
        if stream.index() == video.0 {
            video.1.track.packets.push(packet);
        } else if let Some(audio) = audio.as_mut().filter(|audio| audio.0 == stream.index()) {
            audio.1.track.packets.push(packet);
        }
    }
    Ok((video.1, audio.map(|audio| audio.1)))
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
    let (video, audio) = tracks(&mut input)?;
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
        })
        .collect())
}

/// A segment as it arrived, in memory or on disk.
pub enum Arrived {
    /// In memory.
    Here(Arc<Segment>),
    /// On disk.
    OnDisk(Piece<Moment>),
}

impl Arrived {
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

/// Keeps the segments of one quality: the newest in memory, and the older ones on disk.
pub struct Shelf {
    segments: Mutex<VecDeque<Arc<Segment>>>,
    arrival: Condvar,
    /// When the newest segment arrived.
    arrived: Mutex<Instant>,
    /// How many seconds it keeps in memory.
    kept: f64,
    past: Mutex<Option<Rewind<Moment>>>,
    /// Whether everything that was there when it began to load has arrived.
    has_begun: AtomicBool,
    /// The channel and quality, for the log.
    pub name: String,
}

impl Shelf {
    /// An empty shelf that keeps the last `kept` seconds in memory, and more of them in `past`. The log calls it `name`.
    pub fn new(kept: f64, past: Option<Rewind<Moment>>, name: String) -> Self {
        Self {
            segments: Mutex::default(),
            arrival: Condvar::new(),
            arrived: Mutex::new(Instant::now()),
            kept,
            past: Mutex::new(past),
            has_begun: AtomicBool::new(false),
            name,
        }
    }

    fn segments(&self) -> MutexGuard<'_, VecDeque<Arc<Segment>>> {
        self.segments.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Looks at what is on disk.
    fn past<T>(&self, look: impl FnOnce(&Rewind<Moment>) -> Option<T>) -> Option<T> {
        self.past.lock().unwrap_or_else(PoisonError::into_inner).as_ref().and_then(look)
    }

    /// Whether the segment that holds `moment` is here.
    pub fn holds(&self, moment: Moment) -> bool {
        self.segments().iter().any(|segment| segment.start <= moment && moment < segment.end())
            || self.on_disk(moment).is_some_and(|piece| piece.key <= moment)
    }

    /// The first piece on disk that ends after `moment`.
    fn on_disk(&self, moment: Moment) -> Option<Piece<Moment>> {
        self.past(|past| past.pieces().find(|piece| piece.key + piece.seconds > moment).cloned())
    }

    /// The moment at which its oldest segment starts.
    pub fn oldest(&self) -> Option<Moment> {
        let on_disk = self.past(|past| past.pieces().next().map(|piece| piece.key));
        on_disk.or_else(|| self.segments().front().map(|segment| segment.start))
    }

    /// What arrived for the time between two moments.
    pub fn stretch(&self, from: Moment, to: Moment) -> Vec<Arrived> {
        let is_wanted = |start: Moment, seconds: f64| start + seconds > from && start < to;
        let in_memory: Vec<Arc<Segment>> =
            self.segments().iter().filter(|segment| is_wanted(segment.start, segment.duration)).cloned().collect();
        let before = in_memory.first().map_or(to, |segment| segment.start);
        let on_disk = self.past(|past| {
            let pieces = past.pieces().filter(|piece| piece.key < before && is_wanted(piece.key, piece.seconds));
            Some(pieces.cloned().map(Arrived::OnDisk).collect::<Vec<_>>())
        });
        on_disk.into_iter().flatten().chain(in_memory.into_iter().map(Arrived::Here)).collect()
    }

    /// Notes that everything that was there when it began to load has arrived.
    pub fn begin(&self) {
        self.has_begun.store(true, Ordering::Relaxed);
    }

    /// Adds the newest segment and drops those that are too old.
    pub fn put(&self, segment: Segment) {
        if let Some(past) = self.past.lock().unwrap_or_else(PoisonError::into_inner).as_mut()
            && let Err(error) = past.put(segment.start, &segment.bytes, segment.duration)
        {
            log::warn!("{} cannot be kept on disk: {error}", self.name);
        }
        let mut segments = self.segments();
        let oldest = segment.end() + -self.kept;
        segments.push_back(Arc::new(segment));
        while segments.front().is_some_and(|segment| segment.end() < oldest) {
            segments.pop_front();
        }
        *self.arrived.lock().unwrap_or_else(PoisonError::into_inner) = Instant::now();
        self.arrival.notify_all();
    }

    /// A clock that stays `delay` seconds behind the stream, once the first segments are here.
    ///
    /// The delay counts from the arrival of the newest segment, so it is the same whenever this is called.
    pub fn clock(&self, delay: f64) -> Option<Clock> {
        let segments = self.segments();
        let arrived = *self.arrived.lock().unwrap_or_else(PoisonError::into_inner);
        segments
            .back()
            .filter(|_| self.has_begun.load(Ordering::Relaxed))
            .map(|newest| Clock::new(arrived, newest.end() + -delay))
    }

    /// The segment that holds `moment`, or else the first one after it. Waits up to `patience` for it to arrive.
    pub fn at(&self, moment: Moment, patience: Duration) -> Option<Arc<Segment>> {
        if self.segments().front().is_some_and(|oldest| oldest.start > moment)
            && let Some(piece) = self.on_disk(moment)
            && self.segments().front().is_some_and(|oldest| oldest.start > piece.key)
        {
            let read = || Segment::read(piece.read()?, piece.key, piece.seconds);
            match read() {
                Ok(segment) => return Some(Arc::new(segment)),
                Err(error) => log::info!("{}, on disk: {error:#}", self.name),
            }
        }
        let find = |segments: &VecDeque<Arc<Segment>>| segments.iter().find(|segment| segment.end() > moment).cloned();
        let (segments, _) = self
            .arrival
            .wait_timeout_while(self.segments(), patience, |segments| find(segments).is_none())
            .unwrap_or_else(PoisonError::into_inner);
        find(&segments)
    }
}

impl Drop for Shelf {
    fn drop(&mut self) {
        // Deleting many files takes a moment, and the window may be waiting.
        let past = self.past.lock().unwrap_or_else(PoisonError::into_inner).take();
        thread::spawn(move || drop(past));
    }
}
