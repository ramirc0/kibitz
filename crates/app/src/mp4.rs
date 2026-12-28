//! Writes a recording into one MP4 file that other programs play. Nothing is encoded again.

use std::fs;
use std::io::{Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Local};
use ffmpeg_next::format::context::{Output, StreamIo};
use ffmpeg_next::{Packet, Rational, codec, format};
use recorder::{Library, Piece};

use crate::moment::Moment;
use crate::segment::{Segment, Track};

/// The unit of moments.
const MICROSECOND: Rational = Rational(1, 1_000_000);

/// The unit of the pictures in the file.
const PICTURE_UNIT: Rational = Rational(1, 90_000);

/// Seconds between two segments that close up, because something is missing there.
const GAP: f64 = 0.5;

/// Segments that are looked at to find out how large the pictures of a recording are.
const SAMPLES: usize = 9;

/// The MP4 file that was saved with the recording in `folder`.
pub fn saved_in(folder: &Path) -> Option<PathBuf> {
    let files = fs::read_dir(folder.join("notes")).ok()?.flatten().map(|entry| entry.path());
    files.into_iter().find(|path| path.extension().is_some_and(|extension| extension == "mp4"))
}

/// Saves the recording in `folder` as an MP4 file beside it. Returns how many seconds of it are missing there.
///
/// Ad breaks can have smaller pictures than the rest. One file cannot hold both, so it holds the more frequent ones.
///
/// # Errors
///
/// Fails if there is no room for the file, or if the recording cannot be read.
pub fn save(library: &Arc<Library>, folder: &Path, name: &str, started: SystemTime) -> Result<f64> {
    let _playing = library.play(folder);
    let pieces = library.pieces::<Moment>(folder)?;
    let read = |piece: &Piece<Moment>| {
        let segment = piece.read().map_err(Into::into);
        let segment = segment.and_then(|bytes| Segment::read(bytes, piece.key, piece.seconds));
        segment.inspect_err(|error| log::warn!("a segment of {name} is left out: {error:#}")).ok()
    };
    let samples: Vec<Segment> = pieces.iter().step_by(pieces.len().div_ceil(SAMPLES).max(1)).filter_map(read).collect();
    let frequency = |size| samples.iter().filter(|segment| segment.video.size() == size).count();
    let model = samples.iter().max_by_key(|segment| (frequency(segment.video.size()), segment.video.size()));
    let model = model.context("There is nothing to save")?;
    let bytes: u64 = pieces.iter().map(|piece| piece.size).sum();
    let day = DateTime::<Local>::from(started).format("%Y-%m-%d %H.%M.%S");
    // The file is smaller than what arrived. For a very short one, its table of contents could still add up.
    let Some((path, file)) = library.add_file(folder, &format!("{name} {day}.mp4"), bytes + bytes / 50 + 1_000_000)?
    else {
        bail!("There is no room for an MP4")
    };
    let written = write(file, model, pieces.iter().filter_map(read));
    if written.is_err() {
        fs::remove_file(path)?;
    }
    Ok(pieces.iter().map(|piece| piece.seconds).sum::<f64>() - written?)
}

/// Writes `segments` to `file`, all with pictures like those of `model`. Returns how many seconds that were.
fn write(
    file: impl Write + Seek + Send + 'static,
    model: &Segment,
    segments: impl Iterator<Item = Segment>,
) -> Result<f64> {
    let mut output = format::output_to_stream(StreamIo::from_write_seek(file)?, None, Some("mp4"))?;
    let mut video = Lane::open(&mut output, &model.video, PICTURE_UNIT)?;
    let mut audio = match &model.audio {
        Some(audio) => Some(Lane::open(&mut output, audio, Rational(1, rate_of(&audio.parameters)))?),
        None => None,
    };
    output.write_header().context("no header")?;

    let kind = model.video.description();
    let mut seconds = 0.0;
    // How far segments move to the front, and where the last one ended.
    let (mut shift, mut end) = (None, None);
    for segment in segments {
        if segment.video.description() != kind {
            continue;
        }
        seconds += segment.duration;
        let first = segment.video.packets.iter().chain(segment.audio.iter().flat_map(|audio| &audio.packets));
        let first = first.filter_map(Packet::dts).min().unwrap_or(segment.start.0);
        let missing = end.map_or(0.0, |end: Moment| segment.start - end);
        let shift = shift.get_or_insert(first);
        if missing > GAP {
            *shift += (missing * 1e6) as i64;
        }
        video.write(&segment.video, *shift, &mut output)?;
        if let (Some(lane), Some(track)) = (&mut audio, &segment.audio) {
            lane.write(track, *shift, &mut output)?;
        }
        end = Some(segment.end());
    }
    output.write_trailer().context("the end is missing")?;
    Ok(seconds)
}

/// Samples of sound in a second.
fn rate_of(parameters: &codec::Parameters) -> i32 {
    // SAFETY: the parameters are valid.
    unsafe { (*parameters.as_ptr()).sample_rate.max(1) }
}

/// A stream of the file.
struct Lane {
    index: usize,
    unit: Rational,
    /// The last time that was written, in microseconds.
    last: i64,
}

impl Lane {
    fn open(output: &mut Output, track: &Track, unit: Rational) -> Result<Self> {
        let mut stream = output.add_stream(codec::encoder::find(codec::Id::None))?;
        stream.set_parameters(track.parameters.clone());
        stream.set_time_base(unit);
        let index = stream.index();
        // Players from Apple know HEVC only by this name. The others get theirs from the format.
        let tag = if track.parameters.id() == codec::Id::HEVC { u32::from_le_bytes(*b"hvc1") } else { 0 };
        // SAFETY: the stream was just added, and nothing else holds its parameters.
        unsafe { (*(*stream.as_mut_ptr()).codecpar).codec_tag = tag };
        Ok(Self { index, unit, last: i64::MIN })
    }

    fn write(&mut self, track: &Track, shift: i64, output: &mut Output) -> Result<()> {
        let unit = output.stream(self.index).context("no stream")?.time_base();
        // Two moments that are this far apart stay apart in the unit of the file.
        let step = 1 + 1_000_000 / i64::from(self.unit.denominator());
        for packet in &track.packets {
            let Some(time) = packet.dts().or(packet.pts()) else { continue };
            // Segments can overlap by a millisecond, because their dates are rounded.
            let time = (time - shift).max(self.last.saturating_add(step));
            self.last = time;
            let mut packet = packet.clone();
            packet.set_pts(packet.pts().map(|shown| (shown - shift).max(time)));
            packet.set_dts(Some(time));
            packet.rescale_ts(MICROSECOND, unit);
            packet.set_stream(self.index);
            packet.set_position(-1);
            packet.write_interleaved(output)?;
        }
        Ok(())
    }
}
