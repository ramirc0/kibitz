//! Playing a stream: a thread decodes ahead, and the window takes the picture that is due.

use std::collections::VecDeque;
use std::ops::Add;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;
use ffmpeg_next::Packet;

use crate::decoder::Decoder;
use crate::log_file::Problem;
use crate::moment::{Clock, Moment};
use crate::picture::Picture;
use crate::priority::raise_this_thread;
use crate::segment::{Facts, Segment, Shelf};

/// Pictures decoded ahead of time.
const AHEAD: usize = 5;

/// Seconds after the end of a segment up to which its pictures count. Its length is rounded.
const ROUNDING: f64 = 1.0;

/// How long the picture may take to be in step again after the viewer moved in the stream, or after the window was out of
/// sight.
pub const SETTLING: Duration = Duration::from_secs(1);

/// How many pictures were due, and how many of them came late or were left out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Punctuality {
    /// Pictures that were due.
    pub due: u64,
    /// Pictures that showed more than one refresh late, or were left out.
    pub late: u64,
}

impl Add for Punctuality {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self { due: self.due + other.due, late: self.late + other.late }
    }
}

/// Pictures between the thread that decodes them and the window that shows them.
#[derive(Default)]
struct Queue {
    pictures: Mutex<VecDeque<Picture>>,
    room: Condvar,
    /// Pictures that were decoded too late to show.
    left_out: AtomicU64,
    /// Whether the window has shown a picture.
    showing: AtomicBool,
    stopped: AtomicBool,
}

impl Queue {
    fn pictures(&self) -> MutexGuard<'_, VecDeque<Picture>> {
        self.pictures.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn stopped(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
    }

    /// Adds a picture as soon as there is room.
    fn push(&self, picture: Picture) {
        let mut pictures = self
            .room
            .wait_while(self.pictures(), |pictures| pictures.len() >= AHEAD && !self.stopped())
            .unwrap_or_else(PoisonError::into_inner);
        pictures.push_back(picture);
    }
}

/// Plays one stream in one quality.
pub struct Playback {
    /// The segments that it plays.
    pub shelf: Arc<Shelf>,
    clock: Arc<Clock>,
    queue: Arc<Queue>,
    current: Option<Picture>,
    punctuality: Punctuality,
    /// Until when nothing counts as late.
    settles_until: Instant,
}

impl Playback {
    /// Starts to decode the segments on `shelf`: what is due on `clock`, or what follows after the picture `stopped`.
    pub fn start(shelf: Arc<Shelf>, clock: Arc<Clock>, stopped: Option<Moment>) -> Self {
        let queue = Arc::new(Queue { showing: AtomicBool::new(stopped.is_some()), ..Queue::default() });
        thread::spawn({
            let (shelf, clock, queue) = (shelf.clone(), clock.clone(), queue.clone());
            move || decode(&shelf, &clock, &queue, stopped, raise_this_thread)
        });
        let punctuality = Punctuality::default();
        Self { shelf, clock, queue, current: None, punctuality, settles_until: Instant::now() }
    }

    /// Whether another picture is due at `now`.
    pub fn is_due(&self, now: Instant) -> bool {
        let due = self.clock.due(now);
        self.queue.pictures().front().is_some_and(|picture| picture.moment <= due)
    }

    /// The picture that is due at `now`. The screen refreshes every `refresh` seconds.
    pub fn picture(&mut self, now: Instant, refresh: f64) -> Option<Picture> {
        let due = self.clock.due(now);
        let mut pictures = self.queue.pictures();
        let count = pictures.iter().take_while(|picture| picture.moment <= due).count();
        let picture = pictures.drain(..count).next_back();
        drop(pictures);
        if let Some(picture) = picture {
            self.queue.room.notify_one();
            let delay = due - picture.moment;
            // The first picture after changing channels is not late. Its past was left out on purpose.
            let left_out = self.queue.left_out.swap(0, Ordering::Relaxed);
            if self.current.is_some() && now > self.settles_until {
                self.punctuality.due += count as u64 + left_out;
                self.punctuality.late += count as u64 - 1 + left_out + u64::from(delay > refresh);
            }
            self.current = Some(picture);
            self.queue.showing.store(true, Ordering::Relaxed);
            self.clock.keep_in_step(delay, refresh);
        }
        self.current.clone()
    }

    /// Notes that the window comes back into sight at `now`. What was due before is not late, because nobody missed it.
    pub fn settle(&mut self, now: Instant) {
        self.settles_until = now + SETTLING;
    }

    /// How punctual the pictures were so far.
    pub fn punctuality(&self) -> Punctuality {
        self.punctuality
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        self.queue.stopped.store(true, Ordering::Relaxed);
        self.queue.room.notify_all();
    }
}

/// The segment to decode after everything before `next`, and whether it follows without a jump.
///
/// Without a `next`, it is the one that is due. `has_waited` tells from one call to the next that it was not there.
fn segment_after(
    next: Option<Moment>,
    shelf: &Shelf,
    clock: &Clock,
    is_showing: bool,
    has_waited: &mut bool,
) -> Option<(Arc<Segment>, bool)> {
    let from = next.unwrap_or_else(|| clock.due(Instant::now()));
    let segment = shelf.at(from, Duration::ZERO).or_else(|| {
        *has_waited = true;
        shelf.at(from, Duration::from_millis(100))
    })?;
    let came_late = std::mem::take(has_waited);
    if next.is_none() || !is_showing {
        return Some((segment, next.is_some()));
    }
    let now = Instant::now();
    let due = clock.due(now);
    if came_late {
        // After an ad break, a segment can begin before the end of the last one.
        if let Some(late) = clock.go_on_from(segment.start.max(from), now) {
            log::warn!("{} stood still, because a segment came {late:.2} s late", shelf.name);
        }
    } else if due > from {
        // The window was busy or hidden and took no pictures. Time went on, and so did the sound.
        return Some((shelf.at(due, Duration::ZERO).unwrap_or(segment), false));
    }
    Some((segment, true))
}

/// The packets that it takes to show the picture at `moment` and those after it, which begin with a keyframe.
fn needed_from(packets: &[Packet], moment: Moment) -> &[Packet] {
    let is_start = |packet: &Packet| packet.is_key() && packet.pts().is_some_and(|time| Moment(time) <= moment);
    &packets[packets.iter().rposition(is_start).unwrap_or(0)..]
}

/// Decodes the segments one after the other until the playback is dropped. `raise` asks for a higher priority.
fn decode(shelf: &Shelf, clock: &Clock, queue: &Queue, stopped: Option<Moment>, raise: impl Fn()) {
    let mut decoding = Decoding { clock, queue, decoder: None, newest: Moment(i64::MIN) };
    let (mut next, mut has_waited) = (stopped, stopped.is_some());
    let (mut problem, mut is_raised) = (Problem::default(), false);
    while !queue.stopped() {
        let is_showing = queue.showing.load(Ordering::Relaxed);
        let Some((segment, follows)) = segment_after(next, shelf, clock, is_showing, &mut has_waited) else { continue };
        if let Some(problem) = problem.if_new(&decoding.play(&segment, follows)) {
            log::error!("{} cannot be decoded: {problem}", shelf.name);
        }
        next = Some(segment.end());
        // A viewer who looks through the channels leaves most of them before that.
        if follows && !queue.stopped() && !std::mem::replace(&mut is_raised, true) {
            raise();
        }
    }
}

/// Turns the segments of a stream into pictures.
struct Decoding<'a> {
    clock: &'a Clock,
    queue: &'a Queue,
    /// There is none at the start and after an error. Every segment begins with a keyframe, so a new one can start there.
    decoder: Option<Decoder>,
    /// The moment of the newest picture.
    newest: Moment,
}

impl Decoding<'_> {
    /// Decodes a segment. If it does not follow the last one, it begins shortly before the picture that is due.
    fn play(&mut self, segment: &Segment, follows: bool) -> Result<()> {
        let video = &segment.video;
        let facts = Arc::new(segment.facts());
        if let Some(mut last) = self.decoder.take_if(|decoder| !decoder.suits(&video.parameters)) {
            last.finish()?;
            self.show(&mut last, segment, &facts)?;
        }
        let mut decoder = match self.decoder.take() {
            Some(decoder) => decoder,
            None => Decoder::new(&video.parameters)?,
        };
        let packets = &video.packets;
        let packets = if follows { packets } else { needed_from(packets, self.clock.due(Instant::now())) };
        for packet in packets {
            // Nothing of it can show any more.
            if self.queue.stopped() || self.clock.due(Instant::now()) > segment.end() {
                break;
            }
            decoder.feed(packet)?;
            self.show(&mut decoder, segment, &facts)?;
        }
        self.decoder = Some(decoder);
        Ok(())
    }

    /// Queues the pictures that are ready. The first ones may still be from the segment before.
    fn show(&mut self, decoder: &mut Decoder, segment: &Segment, facts: &Arc<Facts>) -> Result<()> {
        let interval = segment.duration / segment.video.packets.len() as f64;
        while let Some(frame) = decoder.next_frame()? {
            // After an ad break, a segment can begin before the end of the last one. A picture with a date far ahead
            // would hold up all others.
            let is_next = |moment: &Moment| *moment > self.newest && *moment < segment.end() + ROUNDING;
            let Some(moment) = frame.pts().map(Moment).filter(is_next) else { continue };
            self.newest = moment;
            // The picture before the one that is due still shows until then.
            if moment + interval < self.clock.due(Instant::now()) {
                self.queue.left_out.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            self.queue.push(Picture::new(decoder.move_to_the_chip(frame)?, moment, facts.clone())?);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::iter;
    use std::path::Path;
    use std::sync::atomic::AtomicUsize;

    use ffmpeg_next::packet::Flags;

    use super::*;
    use crate::segment::read_recording;

    const SECOND: i64 = 1_000_000;

    /// Two segments of two seconds with five pictures per second. The first one starts at `start`, in seconds.
    fn video(file: &str, start: i64) -> Vec<Segment> {
        let files = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/files");
        read_recording(&files.join(file), Moment(start * SECOND)).expect("a file with video")
    }

    /// The moments of the first pictures of these segments, in tenths of a second. It does not wait until they are due.
    fn first_pictures(count: usize, segments: Vec<Segment>) -> Vec<i64> {
        let shelf = Arc::new(Shelf::new(1_000.0, None, "test".to_owned()));
        segments.into_iter().for_each(|segment| shelf.put(segment));
        let playback = Playback::start(shelf, Arc::new(clock(0)), None);
        let (start, mut moments) = (Instant::now(), Vec::new());
        while moments.len() < count && start.elapsed() < Duration::from_secs(5) {
            moments.extend(playback.queue.pictures().drain(..).map(|picture| (picture.moment.0 + 50_000) / 100_000));
            playback.queue.room.notify_one();
            thread::sleep(Duration::from_millis(1));
        }
        moments.truncate(count);
        moments
    }

    /// How often a playback asks for a higher priority if it ends after `count` pictures. Every segment has ten.
    fn requests_for_priority(count: usize) -> usize {
        let (shelf, queue, requests) = (shelf([].into_iter()), Queue::default(), AtomicUsize::new(0));
        let file = "stage/ferry/three-keyframes.ts";
        [0, 4].into_iter().flat_map(|start| video(file, start)).for_each(|segment| shelf.put(segment));
        let raise = || {
            requests.fetch_add(1, Ordering::Relaxed);
        };
        thread::scope(|scope| {
            scope.spawn(|| decode(&shelf, &clock(0), &queue, None, raise));
            for _ in 0..count {
                while queue.pictures().pop_front().is_none() {
                    thread::sleep(Duration::from_millis(1));
                }
                queue.room.notify_one();
            }
            queue.stopped.store(true, Ordering::Relaxed);
            queue.room.notify_all();
        });
        requests.into_inner()
    }

    fn segment(start: i64) -> Segment {
        Segment::empty(Moment(start * SECOND), 2.0)
    }

    fn shelf(starts: impl Iterator<Item = i64>) -> Shelf {
        let shelf = Shelf::new(1_000.0, None, "test".to_owned());
        starts.for_each(|start| shelf.put(segment(start)));
        shelf
    }

    /// A clock on which `moment`, in milliseconds, is due now.
    fn clock(moment: i64) -> Clock {
        Clock::new(Instant::now(), Moment(moment * SECOND / 1_000))
    }

    #[test]
    fn no_picture_is_missing_between_two_segments() {
        // The decoder keeps two pictures back until it knows what follows.
        let segments = video("stage/ferry/three-keyframes.ts", 0);
        assert_eq!(first_pictures(18, segments), (0..18).map(|index| index * 2).collect::<Vec<i64>>());
    }

    #[test]
    fn what_was_due_while_nobody_could_see_it_is_not_late() {
        let shelf = shelf([].into_iter());
        video("stage/ferry/three-keyframes.ts", 0).into_iter().for_each(|segment| shelf.put(segment));
        let mut playback = Playback::start(Arc::new(shelf), Arc::new(clock(0)), None);
        let watch = |playback: &mut Playback| {
            let start = Instant::now();
            while start.elapsed() < Duration::from_millis(400) {
                playback.picture(Instant::now(), 0.02);
                thread::sleep(Duration::from_millis(1));
            }
            playback.punctuality()
        };
        let before = watch(&mut playback);
        assert!(before.due > 0);
        thread::sleep(Duration::from_millis(500));
        playback.settle(Instant::now());
        assert_eq!(watch(&mut playback), before);
        playback.picture(Instant::now() + SETTLING, 0.02);
        assert!(playback.punctuality().late > before.late, "after a moment, it counts again");
    }

    #[test]
    fn a_picture_knows_in_which_form_it_was_sent() {
        let shelf = Arc::new(Shelf::new(1_000.0, None, "test".to_owned()));
        video("stage/ferry/three-keyframes.ts", 0).into_iter().for_each(|segment| shelf.put(segment));
        let mut playback = Playback::start(shelf, Arc::new(clock(0)), None);
        let picture = iter::repeat_with(|| playback.picture(Instant::now(), 0.02)).take(5_000).find_map(|picture| {
            thread::sleep(Duration::from_millis(1));
            picture
        });
        let facts = picture.expect("a picture").facts;
        assert_eq!((facts.quality.as_str(), facts.format.as_str()), ("48p", "H264, 64 x 48"));
        assert_eq!(facts.frame_rate, "5 fps");
    }

    #[test]
    fn the_picture_goes_on_in_another_format() {
        // Both files have H.264, but packed in different ways. An ad break can change the format like that.
        let mut segments = video("stage/ferry/three-keyframes.ts", 0);
        segments.extend(video("three-keyframes.mp4", 4));
        assert_eq!(first_pictures(38, segments), (0..38).map(|index| index * 2).collect::<Vec<i64>>());
    }

    #[test]
    fn the_cpu_decodes_what_the_chip_refuses() {
        // Their pictures are too small for the chip. Some chips know no AV1 at all.
        for file in ["stage/ferry/three-keyframes.ts", "tiny-av1.mp4"] {
            assert_eq!(
                first_pictures(8, video(file, 0)),
                (0..8).map(|index| index * 2).collect::<Vec<i64>>(),
                "{file}"
            );
        }
    }

    #[test]
    fn the_picture_goes_on_after_damaged_video() {
        let mut segments = video("stage/ferry/three-keyframes.ts", 0);
        segments[0].video.packets.iter_mut().for_each(|packet| {
            let mut damaged = Packet::copy(&[7; 64]);
            damaged.set_pts(packet.pts());
            *packet = damaged;
        });
        assert_eq!(first_pictures(8, segments), (10..18).map(|index| index * 2).collect::<Vec<i64>>());
    }

    #[test]
    fn a_playback_that_goes_on_asks_once_for_a_higher_priority() {
        assert_eq!([5, 11, 31].map(requests_for_priority), [0, 0, 1]);
    }

    #[test]
    fn a_long_segment_is_decoded_from_the_last_keyframe() {
        let packet = |index: i64| {
            let mut packet = Packet::empty();
            packet.set_pts(Some(index * SECOND));
            packet.set_flags(if index % 2 == 0 { Flags::KEY } else { Flags::empty() });
            packet
        };
        let packets: Vec<Packet> = (0..10).map(packet).collect();
        let first = |moment: i64| needed_from(&packets, Moment(moment * SECOND))[0].pts();
        assert_eq!((first(7), first(6), first(-3)), (Some(6 * SECOND), Some(6 * SECOND), Some(0)));
    }

    #[test]
    fn a_hitch_of_the_window_does_not_stop_the_picture() {
        // The next segment has been there for long, but the window was busy when it became due.
        let (shelf, clock) = (shelf([0, 2, 4].into_iter()), clock(2_020));
        let (segment, _) =
            segment_after(Some(Moment(2 * SECOND)), &shelf, &clock, true, &mut false).expect("a segment");
        assert_eq!(segment.start, Moment(2 * SECOND));
        assert!(!clock.stands_still(Instant::now()));
        assert!(clock.due(Instant::now()) >= Moment(2_020_000));
    }

    #[test]
    fn a_window_that_was_hidden_goes_on_with_what_is_due() {
        let (shelf, clock) = (shelf((0..50).map(|index| index * 2)), clock(75_000));
        let (segment, _) =
            segment_after(Some(Moment(4 * SECOND)), &shelf, &clock, true, &mut false).expect("a segment");
        assert_eq!(segment.start, Moment(74 * SECOND));
        assert!(clock.due(Instant::now()) >= Moment(75 * SECOND));
    }

    #[test]
    fn a_segment_that_comes_late_stops_the_picture() {
        let (shelf, clock) = (shelf([0].into_iter()), clock(1_990));
        let (next, mut has_waited) = (Some(Moment(2 * SECOND)), false);
        assert!(segment_after(next, &shelf, &clock, true, &mut has_waited).is_none());
        shelf.put(segment(2));
        let (segment, follows) = segment_after(next, &shelf, &clock, true, &mut has_waited).expect("a segment");
        assert_eq!((segment.start, follows), (Moment(2 * SECOND), true));
        assert!(clock.stands_still(Instant::now()));
        assert_eq!(clock.due(Instant::now()), Moment(2 * SECOND));
    }
}
