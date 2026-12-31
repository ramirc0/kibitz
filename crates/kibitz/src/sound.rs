//! The sound of one stream at a time, in step with its picture.

use std::collections::VecDeque;
use std::iter;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use ffmpeg_next::format::sample;
use ffmpeg_next::software::resampling;
use ffmpeg_next::{ChannelLayout, codec, format, frame};

use crate::decoder::have_one_format;
use crate::log_file::Problem;
use crate::moment::{Clock, Moment};
use crate::priority::raise_this_thread;
use crate::segment::{NOTICEABLE, Segment, Shelf};

/// Seconds of sound that are decoded ahead.
const AHEAD: f64 = 0.4;

/// Seconds by which sound may be off before it jumps. Eyes and ears notice more than about this.
const TOLERANCE: f64 = 0.04;

/// Seconds by which sound may be off before it plays a little faster or slower. The clock of the speakers is not quite
/// that of the computer, and a picture in step with the screen can run 0.1 % faster or slower.
const SLACK: f64 = 0.01;

/// How much faster or slower that is. Nobody hears it.
const CATCH_UP: f64 = 0.002;

/// Seconds until the next piece of sound from which it is left for later.
const GAP: f64 = 1.0;

/// How long the speakers are left alone after they failed.
const RETRY: Duration = Duration::from_secs(2);

/// How many more pairs than expected can come at once, when the resampler has kept some for its filter.
const SPARE_PAIRS: usize = 64;

/// One sample for the left ear and one for the right.
type Pair = [f32; 2];

/// Decoded sound that waits for its moment.
#[derive(Default)]
struct Waiting {
    /// The moment of the first pair.
    start: Option<Moment>,
    pairs: VecDeque<Pair>,
    /// Pairs that were missing when they were due, or jumped over.
    missing: usize,
}

impl Waiting {
    fn end(&self, rate: f64) -> Option<Moment> {
        self.start.map(|start| start + self.pairs.len() as f64 / rate)
    }

    /// Adds decoded sound that starts at `moment`. What is there already counts, and what is missing is silent.
    fn add(&mut self, moment: Moment, pairs: impl Iterator<Item = Pair>, rate: f64) {
        if self.pairs.is_empty() {
            self.start = Some(moment);
        }
        let missing = self.end(rate).map_or(0.0, |end| moment - end);
        let count = if missing.abs() > TOLERANCE { (missing.abs() * rate).round() as usize } else { 0 };
        if count == 0 {
            // The new sound knows best when it is due. What the speakers took is not a whole number of microseconds.
            self.start = self.start.map(|start| start + missing);
        }
        let (silent, known) = if missing > 0.0 { (count, 0) } else { (0, count) };
        self.missing += silent;
        self.pairs.extend(iter::repeat_n([0.0; 2], silent).chain(pairs.skip(known)));
    }

    /// Fills `out` with the sound from `due` on. What is missing stays silent.
    fn fill(&mut self, out: &mut [Pair], due: Moment, rate: f64) {
        out.fill([0.0; 2]);
        let Some(start) = self.start else {
            self.missing += out.len();
            return;
        };
        let off = start - due;
        let mut silent = 0;
        if off.abs() > TOLERANCE {
            log::debug!("sound was {off:.2} s ahead");
        }
        if off > TOLERANCE {
            silent = ((off * rate) as usize).min(out.len());
        } else if off < -TOLERANCE {
            let late = ((-off * rate) as usize).min(self.pairs.len());
            self.pairs.drain(..late);
            self.missing += late;
            self.start = Some(start + late as f64 / rate);
        }
        if (SLACK..=TOLERANCE).contains(&off.abs()) {
            let change = (out.len() as f64 * CATCH_UP).ceil() as usize;
            let count = if off > 0.0 { out.len().saturating_sub(change) } else { out.len() + change };
            if count > 1 && self.pairs.len() >= count {
                self.stretch(count, out);
                self.start = Some(start + count as f64 / rate);
                return;
            }
        }
        let count = self.pairs.len().min(out.len() - silent);
        for (place, pair) in out[silent..].iter_mut().zip(self.pairs.drain(..count)) {
            *place = pair;
        }
        self.missing += out.len() - count;
        self.start = self.start.map(|start| start + count as f64 / rate);
    }

    /// Takes the first `count` pairs and spreads them evenly over `out`.
    fn stretch(&mut self, count: usize, out: &mut [Pair]) {
        let step = (count - 1) as f32 / (out.len() - 1) as f32;
        for (index, place) in out.iter_mut().enumerate() {
            let position = index as f32 * step;
            let before = (position as usize).min(count - 2);
            let share = position - before as f32;
            let [from, to] = [self.pairs[before], self.pairs[before + 1]];
            *place = [0, 1].map(|ear| from[ear] + (to[ear] - from[ear]) * share);
        }
        self.pairs.drain(..count);
    }
}

/// Mean square of samples that are as loud as every channel should be, which is 20 dB below the loudest.
const EVEN: f32 = 0.01;

/// Mean square below which nobody speaks or plays. Making that louder would only bring up noise.
const SILENCE: f32 = 1e-5;

/// Seconds of sound that count for how loud a channel is.
const LISTENED: f32 = 4.0;

/// How loud a channel has been.
struct Loudness {
    mean_square: f32,
    /// Seconds that it has listened, silence left out.
    listened: f32,
    /// The factor for the last sample.
    factor: f32,
}

impl Default for Loudness {
    fn default() -> Self {
        Self { mean_square: EVEN, listened: 0.0, factor: 1.0 }
    }
}

impl Loudness {
    /// Brings a short piece of sound closer to the loudness that all channels should have.
    ///
    /// A `share` of 1 brings it there, and 0 changes nothing.
    fn even_out(&mut self, pairs: &mut [Pair], share: f32, rate: f32) {
        let samples = pairs.as_flattened();
        let count = samples.len().max(1) as f32;
        let mean_square = samples.iter().map(|sample| sample * sample).sum::<f32>() / count;
        let peak = samples.iter().fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
        if mean_square > SILENCE {
            let seconds = pairs.len() as f32 / rate;
            self.listened = (self.listened + seconds).min(LISTENED);
            self.mean_square += (mean_square - self.mean_square) * (seconds / self.listened).min(1.0);
        }
        let wanted = (EVEN / self.mean_square).sqrt().clamp(0.1, 4.0).powf(share);
        // Louder than the loudest would crackle, unless the channel sent it like that.
        let factor = wanted.min((1.0 / peak.max(1e-3)).max(1.0));
        let step = (factor - self.factor) / pairs.len().max(1) as f32;
        for pair in pairs {
            self.factor += step;
            pair.iter_mut().for_each(|sample| *sample = (*sample * self.factor).clamp(-1.0, 1.0));
        }
        self.factor = factor;
    }
}

/// A short sound for an alert.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// Two high notes.
    Chime,
    /// Two low beats.
    Knock,
}

impl Tone {
    /// Its samples at `rate` per second.
    fn samples(self, rate: f64) -> impl Iterator<Item = f32> {
        let (notes, length) = match self {
            Self::Chime => ([880.0, 1318.5], 0.35),
            Self::Knock => ([150.0, 120.0], 0.12),
        };
        notes.into_iter().flat_map(move |note| {
            (0..(length * rate) as u32).map(move |sample| {
                let time = f64::from(sample) / rate;
                let fades = (-time * 5.0 / length).exp() * (time * 500.0).min(1.0);
                ((time * note * std::f64::consts::TAU).sin() * fades * 0.25) as f32
            })
        })
    }
}

/// A stream that is heard.
#[derive(Clone)]
pub struct Heard {
    /// The segments with its sound.
    pub warm: Arc<Shelf>,
    /// Those in full quality, which help out where one is missing.
    pub full: Option<Arc<Shelf>>,
    /// The clock that says what is due.
    pub clock: Arc<Clock>,
}

impl Heard {
    /// The first segment that ends after `moment`. It waits a little for one that is late.
    fn at(&self, moment: Moment) -> Option<Arc<Segment>> {
        let warm = self.warm.at(moment, Duration::from_millis(100));
        if warm.as_ref().is_some_and(|segment| segment.start - moment < NOTICEABLE) {
            return warm;
        }
        let full = self.full.as_ref().and_then(|full| full.at(moment, Duration::ZERO));
        warm.into_iter().chain(full).min_by_key(|segment| segment.start)
    }
}

/// What the threads share.
#[derive(Default)]
struct Shared {
    /// What is left of a sound for an alert.
    ringing: Mutex<VecDeque<f32>>,
    /// The stream that is heard.
    playing: Mutex<Option<Heard>>,
    waiting: Mutex<Waiting>,
    /// From 0 to 1, as the bits of an `f32`.
    volume: AtomicU32,
    /// How much of the difference in loudness goes, from 0 to 1, as the bits of an `f32`.
    evenness: AtomicU32,
    /// Samples per second for each ear. Zero while there are no speakers.
    rate: AtomicU32,
    /// Microseconds of sound that were missing.
    missing: AtomicU64,
    ended: AtomicBool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    /// Fills `out` with what is heard at `time`.
    fn fill(&self, out: &mut [f32], time: Instant, rate: f64) {
        let clock = lock(&self.playing).as_ref().map(|heard| heard.clock.clone());
        let (pairs, _) = out.as_chunks_mut::<2>();
        match clock.filter(|clock| !clock.stands_still(Instant::now())) {
            Some(clock) => {
                let mut waiting = lock(&self.waiting);
                waiting.fill(pairs, clock.due(time), rate);
                let missing = std::mem::take(&mut waiting.missing);
                self.missing.fetch_add((missing as f64 / rate * 1e6) as u64, Ordering::Relaxed);
            }
            None => pairs.fill([0.0; 2]),
        }
        let volume = f32::from_bits(self.volume.load(Ordering::Relaxed));
        let mut ringing = lock(&self.ringing);
        for pair in pairs {
            let tone = ringing.pop_front().unwrap_or_default();
            pair.iter_mut().for_each(|sample| *sample = *sample * volume + tone);
        }
    }
}

/// The sound of the app.
pub struct Sound {
    shared: Arc<Shared>,
}

impl Sound {
    /// Plays through the speakers from now on, whenever there are any.
    pub fn start(volume: f32) -> Self {
        let shared = Arc::new(Shared { volume: AtomicU32::new(volume.to_bits()), ..Shared::default() });
        thread::spawn({
            let shared = shared.clone();
            move || {
                raise_this_thread();
                let mut problem = Problem::default();
                while !shared.ended.load(Ordering::Relaxed) {
                    if let Some(problem) = problem.if_new(&play(&shared)) {
                        log::warn!("sound: {problem}");
                    }
                    shared.rate.store(0, Ordering::Relaxed);
                    thread::sleep(RETRY);
                }
            }
        });
        Self { shared }
    }

    /// Plays the sound of this stream from now on, or none.
    pub fn follow(&self, stream: Option<Heard>) {
        let mut playing = lock(&self.shared.playing);
        let is_same = match (&*playing, &stream) {
            (Some(heard), Some(other)) => Arc::ptr_eq(&heard.clock, &other.clock),
            (None, None) => true,
            _ => false,
        };
        *playing = stream;
        if !is_same {
            *lock(&self.shared.waiting) = Waiting::default();
        }
    }

    /// Whether there are speakers that work.
    pub fn has_speakers(&self) -> bool {
        self.shared.rate.load(Ordering::Relaxed) > 0
    }

    /// Seconds of sound that were missing so far, while there were speakers.
    pub fn missing(&self) -> f64 {
        self.shared.missing.load(Ordering::Relaxed) as f64 / 1e6
    }

    /// Plays the sound of an alert over everything else.
    pub fn ring(&self, tone: Tone) {
        let rate = self.shared.rate.load(Ordering::Relaxed);
        *lock(&self.shared.ringing) = tone.samples(f64::from(rate)).collect();
    }

    /// Sets the volume, from 0 to 1.
    pub fn turn_to(&self, volume: f32) {
        self.shared.volume.store(volume.to_bits(), Ordering::Relaxed);
    }

    /// Makes channels about equally loud. A `share` of 1 takes away all of the difference, and 0 nothing.
    pub fn even_out(&self, share: f32) {
        self.shared.evenness.store(share.to_bits(), Ordering::Relaxed);
    }
}

impl Drop for Sound {
    fn drop(&mut self) {
        self.shared.ended.store(true, Ordering::Relaxed);
    }
}

/// Plays through the speakers until they fail or the app ends.
fn play(shared: &Arc<Shared>) -> Result<()> {
    let device = cpal::default_host().default_output_device().context("no speakers")?;
    let config = cpal::StreamConfig { channels: 2, ..device.default_output_config()?.config() };
    let rate = config.sample_rate.0;
    *lock(&shared.waiting) = Waiting::default();
    lock(&shared.ringing).clear();
    let failure = Arc::new(OnceLock::new());
    let output = device.build_output_stream(
        &config,
        {
            let shared = shared.clone();
            move |out: &mut [f32], info: &cpal::OutputCallbackInfo| {
                let times = info.timestamp();
                let delay = times.playback.duration_since(&times.callback).unwrap_or_default();
                shared.fill(out, Instant::now() + delay, f64::from(rate));
            }
        },
        {
            let failure = failure.clone();
            // Speakers that are gone report it over and over.
            move |error| drop(failure.set(error))
        },
        None,
    )?;
    output.play()?;
    shared.rate.store(rate, Ordering::Relaxed);
    let is_over = || shared.ended.load(Ordering::Relaxed) || failure.get().is_some();
    let mut problem = Problem::default();
    while !is_over() {
        let decoded = decode(shared, rate, is_over);
        if let Some(problem) = problem.if_new(&decoded) {
            log::warn!("sound: {problem}");
        }
        if decoded.is_err() {
            thread::sleep(Duration::from_secs(1));
        }
    }
    failure.get().map_or(Ok(()), |failure| Err(anyhow!("the speakers are gone: {failure}")))
}

/// Decodes the stream that is heard, until another one is, `is_over` says so or an error occurs.
fn decode(shared: &Shared, rate: u32, is_over: impl Fn() -> bool) -> Result<()> {
    let Some(clock) = lock(&shared.playing).as_ref().map(|heard| heard.clock.clone()) else {
        thread::sleep(Duration::from_millis(20));
        return Ok(());
    };
    // Its shelves can change while it plays.
    let heard = || lock(&shared.playing).clone().filter(|heard| !is_over() && Arc::ptr_eq(&heard.clock, &clock));
    let is_heard = || heard().is_some();
    let mut decoder: Option<Decoder> = None;
    let mut next: Option<Moment> = None;
    while let Some(heard) = heard() {
        let due = clock.due(Instant::now());
        // After a jump on the timeline, what was decoded is of no use.
        let from = next.filter(|next| (-1.0..3.0).contains(&(*next - due))).unwrap_or_else(|| {
            *lock(&shared.waiting) = Waiting::default();
            decoder = None;
            due
        });
        let Some(segment) = heard.at(from) else { continue };
        if segment.start - due > GAP {
            // Something is missing before it, and the picture waits too.
            thread::sleep(Duration::from_millis(20));
            continue;
        }
        next = Some(segment.end());
        let Some(audio) = &segment.audio else {
            // The next segment may have sound.
            let is_due = |due: Moment| due < segment.end() && segment.start - due <= GAP;
            while is_heard() && is_due(clock.due(Instant::now())) {
                thread::sleep(Duration::from_millis(20));
            }
            continue;
        };
        decoder.take_if(|decoder| !have_one_format(&decoder.parameters, &audio.parameters));
        let decoder = match &mut decoder {
            Some(decoder) => decoder,
            None => decoder.insert(Decoder::open(&audio.parameters, rate)?),
        };
        if !decoder.play(&segment, shared, &clock, is_heard)? {
            next = None;
        }
    }
    Ok(())
}

struct Decoder {
    decoder: codec::decoder::Audio,
    /// The stream that it was opened for.
    parameters: codec::Parameters,
    resampler: Option<resampling::Context>,
    loudness: Loudness,
    rate: u32,
}

impl Decoder {
    fn open(parameters: &codec::Parameters, rate: u32) -> Result<Self> {
        let decoder = codec::Context::from_parameters(parameters.clone())?.decoder().audio()?;
        Ok(Self { decoder, parameters: parameters.clone(), resampler: None, loudness: Loudness::default(), rate })
    }

    /// Decodes one segment, no faster than it is heard. Says whether it got to the end without a jump.
    fn play(&mut self, segment: &Segment, shared: &Shared, clock: &Clock, is_heard: impl Fn() -> bool) -> Result<bool> {
        let rate = f64::from(self.rate);
        for packet in segment.audio.iter().flat_map(|audio| &audio.packets) {
            self.decoder.send_packet(packet)?;
            let mut decoded = frame::Audio::empty();
            while self.decoder.receive_frame(&mut decoded).is_ok() {
                let Some(moment) = decoded.pts().map(Moment) else { continue };
                if moment < clock.due(Instant::now()) {
                    continue;
                }
                let pairs = self.resampled(&decoded)?;
                let mut pairs: Vec<Pair> = pairs.plane::<(f32, f32)>(0).iter().map(|&(l, r)| [l, r]).collect();
                let share = f32::from_bits(shared.evenness.load(Ordering::Relaxed));
                if share > 0.0 {
                    self.loudness.even_out(&mut pairs, share, self.rate as f32);
                }
                lock(&shared.waiting).add(moment, pairs.into_iter(), rate);
            }
            loop {
                let ahead = lock(&shared.waiting).end(rate).map_or(0.0, |end| end - clock.due(Instant::now()));
                if !is_heard() || ahead > 3.0 {
                    return Ok(false);
                }
                if ahead < AHEAD {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
        }
        Ok(true)
    }

    fn resampled(&mut self, decoded: &frame::Audio) -> Result<frame::Audio> {
        self.resampler.take_if(|resampler| {
            let input = resampler.input();
            (input.format, input.channel_layout, input.rate)
                != (decoded.format(), decoded.channel_layout(), decoded.rate())
        });
        let resampler = match &mut self.resampler {
            Some(resampler) => resampler,
            None => self.resampler.insert(resampling::Context::get(
                decoded.format(),
                decoded.channel_layout(),
                decoded.rate(),
                format::Sample::F32(sample::Type::Packed),
                ChannelLayout::STEREO,
                self.rate,
            )?),
        };
        // The resampler keeps what has no room for later, and an empty frame gets room for only as many as went in.
        let count = decoded.samples() as f64 * f64::from(self.rate) / f64::from(decoded.rate());
        let layout = ChannelLayout::STEREO;
        let mut pairs = frame::Audio::new(resampler.output().format, count.ceil() as usize + SPARE_PAIRS, layout);
        resampler.run(decoded, &mut pairs)?;
        Ok(pairs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 1000.0;

    /// Sound whose samples count the milliseconds.
    fn waiting(start: i64, count: i64) -> Waiting {
        let mut waiting = Waiting::default();
        waiting.add(Moment(start * 1000), (start..start + count).map(|time| [time as f32; 2]), RATE);
        waiting
    }

    fn heard(waiting: &mut Waiting, due: i64) -> Vec<f32> {
        let mut out = [[0.0; 2]; 100];
        waiting.fill(&mut out, Moment(due * 1000), RATE);
        out.iter().map(|pair| pair[0]).collect()
    }

    /// The loudness of ten seconds of a tone at this volume, once they are evened out.
    fn evened(volume: f32, share: f32) -> f32 {
        let mut loudness = Loudness::default();
        let mut last = 0.0;
        for piece in 0..500 {
            let tone = |sample: i32| [((piece * 20 + sample) as f32 * 0.7).sin() * volume; 2];
            let mut pairs: Vec<Pair> = (0..20).map(tone).collect();
            loudness.even_out(&mut pairs, share, RATE as f32);
            assert!(pairs.as_flattened().iter().all(|sample| sample.abs() <= 1.0));
            last = pairs.iter().map(|pair| pair[0] * pair[0]).sum::<f32>() / 20.0;
        }
        last.sqrt()
    }

    #[test]
    fn loud_and_quiet_channels_become_equally_loud() {
        for volume in [0.05, 0.15, 0.9] {
            assert!((evened(volume, 1.0) - 0.1).abs() < 0.02, "{volume}: {}", evened(volume, 1.0));
        }
        let (quiet, loud) = (evened(0.05, 0.5), evened(0.9, 0.5));
        assert!(quiet > 0.045 && loud < 0.4 && quiet < loud, "{quiet}, {loud}");
        assert!(evened(0.001, 1.0) < 0.002, "silence stays silent");
    }

    #[test]
    fn sound_that_is_nearly_in_step_plays_without_a_jump() {
        let mut waiting = waiting(1000, 500);
        assert_eq!(heard(&mut waiting, 1005)[0], 1000.0);
        assert_eq!(heard(&mut waiting, 1095)[0], 1100.0);
    }

    #[test]
    fn speakers_with_another_clock_never_make_the_sound_jump() {
        // Microseconds of the picture for every 100 ms of the speakers.
        for step in [99_900, 100_100] {
            let mut waiting = waiting(0, 110_000);
            let mut last = -1.0;
            for piece in 0..1000 {
                let due = Moment(piece * step);
                let mut out = [[0.0; 2]; 100];
                waiting.fill(&mut out, due, RATE);
                for [left, _] in out {
                    assert!((0.0..2.1).contains(&(left - last)), "{left} after {last}");
                    last = left;
                }
                assert!((f64::from(out[0][0]) / RATE - (due - Moment(0))).abs() < 0.015, "{} at {due:?}", out[0][0]);
            }
            assert_eq!(waiting.missing, 0);
        }
    }

    #[test]
    fn sound_follows_a_picture_that_is_shown_in_step_with_the_screen() {
        // A picture with 59.94 frames per second runs 0.1 % faster on a screen with 60. PipeWire asks for 32 ms at once.
        const BLOCK: usize = 1411;
        let rate = 44_100.0;
        for speed in [0.9985, 1.0015] {
            let mut waiting = Waiting::default();
            waiting.add(Moment(0), iter::repeat_n([1.0; 2], 300 * 44_100), rate);
            for piece in 0..9000 {
                let mut out = [[0.0; 2]; BLOCK];
                waiting.fill(&mut out, Moment(0) + (piece * BLOCK) as f64 / rate * speed, rate);
                assert!(out.iter().all(|pair| *pair == [1.0; 2]), "a hole in piece {piece} at {speed}");
            }
            assert_eq!(waiting.missing, 0, "{speed}");
        }
    }

    #[test]
    fn sound_stays_whole_for_hours() {
        // What the speakers ask for is a little more or less than a whole number of microseconds.
        let rate = 7_000.0;
        for count in [100, 102] {
            let mut waiting = Waiting::default();
            let moment = |piece: usize| Moment(0) + (piece * count) as f64 / rate;
            waiting.add(moment(0), iter::repeat_n([1.0; 2], count), rate);
            for piece in 0..250_000 {
                waiting.add(moment(piece + 1), iter::repeat_n([1.0; 2], count), rate);
                let mut out = vec![[0.0; 2]; count];
                waiting.fill(&mut out, moment(piece), rate);
                let error = waiting.end(rate).expect("sound") - moment(piece + 2);
                assert!(error.abs() < SLACK, "{error:.3} s off after {:.0} s", moment(piece) - Moment(0));
            }
            assert_eq!(waiting.missing, 0);
        }
    }

    #[test]
    fn early_sound_waits_and_late_sound_is_skipped() {
        let early = heard(&mut waiting(1000, 500), 950);
        assert_eq!((early[49], early[50], early[99]), (0.0, 1000.0, 1049.0));
        assert_eq!(heard(&mut waiting(1000, 500), 1300)[0], 1300.0);
    }

    #[test]
    fn sound_stays_in_step_when_pieces_overlap_or_are_missing() {
        // After an ad break, a piece starts before the end of the last one. After a lost connection, one is missing.
        for start in [1200, 1700] {
            let mut waiting = waiting(1000, 500);
            waiting.add(Moment(start * 1000), (start..start + 800).map(|time| [time as f32; 2]), RATE);
            for due in (1000..1500).step_by(100) {
                assert_eq!(heard(&mut waiting, due)[0], due as f32);
            }
            assert_eq!(heard(&mut waiting, 1500)[99], if start < 1500 { 1599.0 } else { 0.0 });
            assert_eq!(heard(&mut waiting, 1800)[0], 1800.0);
        }
    }

    #[test]
    fn the_sound_goes_on_in_another_form() {
        let bytes = include_bytes!("../tests/files/stage/ferry/three-keyframes.ts").to_vec();
        let audio = Segment::read(bytes, Moment(0), 6.0).expect("a segment").audio.expect("sound");
        let mut decoder = Decoder::open(&audio.parameters, 48_000).expect("a decoder");
        for (rate, layout) in
            [(48_000, ChannelLayout::STEREO), (44_100, ChannelLayout::STEREO), (44_100, ChannelLayout::MONO)]
        {
            let mut decoded = frame::Audio::new(format::Sample::F32(sample::Type::Planar), 1024, layout);
            decoded.set_rate(rate);
            assert!(decoder.resampled(&decoded).is_ok_and(|pairs| pairs.samples() > 900), "{rate}");
        }
    }

    #[test]
    fn no_sound_is_lost_between_the_rates_of_the_stream_and_the_speakers() {
        let bytes = include_bytes!("../tests/files/stage/ferry/three-keyframes.ts").to_vec();
        let audio = Segment::read(bytes, Moment(0), 6.0).expect("a segment").audio.expect("sound");
        for (stream, speakers) in [(44_100, 48_000), (48_000, 44_100), (22_050, 96_000), (48_000, 48_000)] {
            let mut decoder = Decoder::open(&audio.parameters, speakers).expect("a decoder");
            let pieces = stream as usize * 10 / 1024;
            let heard: usize = (0..pieces)
                .map(|_| {
                    let mut decoded =
                        frame::Audio::new(format::Sample::F32(sample::Type::Planar), 1024, ChannelLayout::STEREO);
                    decoded.set_rate(stream);
                    decoder.resampled(&decoded).expect("pairs").samples()
                })
                .sum();
            let seconds = (pieces * 1024) as f64 / f64::from(stream) - heard as f64 / f64::from(speakers);
            assert!(seconds.abs() < 0.005, "{seconds:.3} s missing from {stream} to {speakers}");
        }
    }

    #[test]
    fn a_stream_without_sound_costs_nothing() {
        let shelf = Arc::new(Shelf::new(60.0, None, "test".to_owned()));
        shelf.put(Segment::empty(Moment(0), 60.0));
        let clock = Arc::new(Clock::new(Instant::now(), Moment(0)));
        let shared = Arc::new(Shared {
            playing: Mutex::new(Some(Heard { warm: shelf, full: None, clock })),
            ..Shared::default()
        });
        let decoding = thread::spawn({
            let shared = shared.clone();
            move || decode(&shared, 1000, || shared.ended.load(Ordering::Relaxed))
        });
        thread::sleep(Duration::from_millis(100));
        assert!(!decoding.is_finished(), "it would start over and over");
        shared.ended.store(true, Ordering::Relaxed);
        assert!(decoding.join().expect("no panic").is_ok());
    }

    #[test]
    fn full_quality_is_heard_where_the_small_stream_is_missing() {
        let shelf = || Arc::new(Shelf::new(60.0, None, "test".to_owned()));
        let bytes = include_bytes!("../tests/files/stage/ferry/three-keyframes.ts").to_vec();
        let (warm, full) = (shelf(), shelf());
        warm.put(Segment::empty(Moment(30_000_000), 2.0));
        full.put(Segment::read(bytes, Moment(0), 6.0).expect("a segment"));
        let clock = Arc::new(Clock::new(Instant::now(), Moment(0)));
        let playing = Mutex::new(Some(Heard { warm, full: Some(full), clock }));
        let shared = Arc::new(Shared { playing, ..Shared::default() });
        let decoding = thread::spawn({
            let shared = shared.clone();
            move || decode(&shared, 48_000, || shared.ended.load(Ordering::Relaxed))
        });
        thread::sleep(Duration::from_millis(300));
        shared.ended.store(true, Ordering::Relaxed);
        assert!(decoding.join().expect("no panic").is_ok());
        assert!(lock(&shared.waiting).pairs.len() > 4800);
    }

    #[test]
    fn missing_sound_is_silent() {
        let end = heard(&mut waiting(1000, 50), 1000);
        assert_eq!((end[49], end[50]), (1049.0, 0.0));
        assert_eq!(heard(&mut Waiting::default(), 0), [0.0; 100]);
    }

    #[test]
    fn sound_that_the_viewer_misses_is_counted() {
        let mut in_step = waiting(1000, 200);
        heard(&mut in_step, 1000);
        assert_eq!(in_step.missing, 0);
        let mut late = waiting(1000, 500);
        heard(&mut late, 1300);
        assert_eq!(late.missing, 300);
        let mut short = waiting(1000, 50);
        heard(&mut short, 1000);
        assert_eq!(short.missing, 50);
    }
}
