//! Writes a recording into one MP4 file that other programs play. Nothing is encoded again.

use std::fs;
use std::io::{self, Seek, Write};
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

/// The ending of a file that is not whole yet.
const UNFINISHED: &str = "part";

/// Segments that are looked at to find out how large the pictures of a recording are.
const SAMPLES: usize = 9;

/// The MP4 file that was saved with the recording in `folder`.
pub fn saved_in(folder: &Path) -> Option<PathBuf> {
    files_with(folder, "mp4").next()
}

/// Deletes the MP4 files that are not whole, and that nobody has written to since `start`.
///
/// # Errors
///
/// Fails if the recordings cannot be read, or if a file cannot be deleted.
pub fn delete_unfinished(library: &Library, start: SystemTime) -> io::Result<()> {
    let is_old = |path: &PathBuf| path.metadata().and_then(|file| file.modified()).is_ok_and(|written| written < start);
    let saved = library.saved()?;
    saved.iter().flat_map(|saved| files_with(&saved.folder, UNFINISHED)).filter(is_old).try_for_each(fs::remove_file)
}

/// The files with this ending that lie beside the video of a recording.
fn files_with(folder: &Path, ending: &str) -> impl Iterator<Item = PathBuf> {
    let files = fs::read_dir(folder.join("notes")).into_iter().flatten().flatten().map(|entry| entry.path());
    files.filter(move |path| path.extension().is_some_and(|extension| extension == ending))
}

/// Saves the recording in `folder` as an MP4 file beside it. Returns how many seconds of it are missing there.
///
/// Ad breaks can have smaller pictures than the rest. One file cannot hold both, so it holds the more frequent ones.
///
/// # Errors
///
/// Fails if there is no room for the file, or if the recording cannot be read.
pub fn save(library: &Arc<Library>, folder: &Path, name: &str, started: SystemTime) -> Result<f64> {
    if files_with(folder, UNFINISHED).next().is_some() {
        bail!("It is being saved already");
    }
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
    let Some((path, file)) =
        library.add_file(folder, &format!("{name} {day}.{UNFINISHED}"), bytes + bytes / 50 + 1_000_000)?
    else {
        bail!("There is no room for an MP4")
    };
    let written = write(file, model, pieces.iter().filter_map(read));
    match written {
        Ok(_) => fs::rename(&path, path.with_extension("mp4"))?,
        Err(_) => fs::remove_file(path)?,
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
    let mut segments = segments.filter(|segment| segment.video.description() == kind).peekable();
    while let Some(segment) = segments.next() {
        seconds += segment.duration;
        // After an ad break, a segment can repeat the end of the last one.
        let next = segments.peek().map(|next| next.start).filter(|next| segment.start < *next);
        let first = segment.video.packets.iter().chain(segment.audio.iter().flat_map(|audio| &audio.packets));
        let first = first.filter_map(Packet::dts).min().unwrap_or(segment.start.0);
        let missing = end.map_or(0.0, |end: Moment| segment.start - end);
        let shift = shift.get_or_insert(first);
        if missing > GAP {
            *shift += (missing * 1e6) as i64;
        }
        video.write(before(&segment.video.packets, next), *shift, &mut output)?;
        if let (Some(lane), Some(track)) = (&mut audio, &segment.audio) {
            lane.write(before(&track.packets, next), *shift, &mut output)?;
        }
        end = Some(segment.end());
    }
    output.write_trailer().context("the end is missing")?;
    Ok(seconds)
}

/// The packets that can be shown without anything from `end` on.
fn before(packets: &[Packet], end: Option<Moment>) -> &[Packet] {
    let is_late = |packet: &Packet| end.zip(packet.pts()).is_some_and(|(end, shown)| shown >= end.0);
    &packets[..packets.iter().position(is_late).unwrap_or(packets.len())]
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

    fn write(&mut self, packets: &[Packet], shift: i64, output: &mut Output) -> Result<()> {
        let unit = output.stream(self.index).context("no stream")?.time_base();
        // Two moments that are this far apart stay apart in the unit of the file.
        let step = 1 + 1_000_000 / i64::from(self.unit.denominator());
        for packet in packets {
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

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use recorder::Rules;

    use super::*;

    #[test]
    fn what_a_crash_left_goes_and_what_is_being_saved_stays() {
        let folder = std::env::temp_dir().join(format!("unfinished-{}", std::process::id()));
        fs::create_dir_all(&folder).expect("a folder");
        let library = Library::open(&folder, Rules { floor: 0, ..Rules::default() }).expect("a library");
        let mut recording = library.record("channel", 1.0);
        recording.write(&[0; 10], 0, 2.0).expect("a disk");
        let start = SystemTime::now();
        let [left, saved] = ["left", "saved"].map(|name| {
            let (path, _) =
                library.add_file(recording.folder(), &format!("{name}.part"), 10).expect("a disk").expect("room");
            path
        });
        let file = fs::File::options().write(true).open(&left).expect("a file");
        file.set_modified(start - Duration::from_secs(60)).expect("a date");
        fs::File::options().write(true).open(&saved).expect("a file").set_modified(start).expect("a date");
        delete_unfinished(&library, start).expect("a disk");
        assert_eq!([left, saved].map(|path| path.exists()), [false, true]);
        fs::remove_dir_all(folder).expect("cleaned up");
    }

    #[test]
    fn a_segment_ends_where_the_next_one_begins() {
        // In the order of decoding, the picture for 40 ms comes before the one for 20 ms.
        let packets = [0, 40, 20, 80, 60].map(|shown| {
            let mut packet = Packet::empty();
            packet.set_pts(Some(shown * 1000));
            packet
        });
        let shown = |end: Option<i64>| before(&packets, end.map(|end| Moment(end * 1000))).len();
        assert_eq!((shown(None), shown(Some(100))), (5, 5));
        assert_eq!(shown(Some(80)), 3);
        assert_eq!(shown(Some(40)), 1);
    }
}
