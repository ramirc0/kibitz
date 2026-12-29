//! Records onto tiny disks until they are full, and checks that the recorder keeps its promise.
//!
//! `tiny_disk` runs six kinds of disk with four seeds each, in memory and without root. Everything is a hundred
//! times smaller than in life, and 36 hours pass in seconds. `tiny_disk FOLDER` runs on the real disk of `FOLDER`
//! instead. It takes less than 2 GB there, and removes it at the end.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::thread;

use anyhow::{Context, Result, ensure};
use fastrand::Rng;
use recorder::{Library, Outcome, Recording, Rules, WhenFull};
use rustix::fs::statvfs;

const KINDS: [&str; 6] = ["plenty of room", "nearly full", "slow growth", "bursts", "runaway program", "snapshots"];
const SEEDS: u64 = 4;
/// A gigabyte in this small world.
const GB: f64 = 1e7;
/// Seconds in a segment.
const SEGMENT: f64 = 2.0;

fn main() -> Result<()> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match &arguments[..] {
        [] => run_all(),
        [folder] => {
            for kind in ["nearly full", "bursts", "snapshots"] {
                let folder = Path::new(folder).join(format!("tiny-disk-{}", std::process::id()));
                fs::create_dir(&folder)?;
                let result = run(&folder, kind, 1, 3.0);
                fs::remove_dir_all(&folder)?;
                println!("{}", result?);
            }
            Ok(())
        }
        [folder, kind, seed] => {
            println!("{}", run(Path::new(folder), kind, seed.parse()?, 36.0)?);
            Ok(())
        }
        _ => anyhow::bail!("give a folder, or nothing"),
    }
}

/// Runs every case on a disk of its own, eight at a time.
fn run_all() -> Result<()> {
    let program = std::env::current_exe()?;
    let cases: Vec<(&str, u64)> = KINDS.iter().flat_map(|kind| (0..SEEDS).map(move |seed| (*kind, seed))).collect();
    let mut held = true;
    for group in cases.chunks(8) {
        let runs: Vec<_> = group
            .iter()
            .map(|(kind, seed)| {
                let size = Plan::new(kind, *seed).disk() as u64;
                let script = format!("mount -t tmpfs -o size={size} none /mnt && exec \"$0\" /mnt '{kind}' {seed}");
                let program = program.clone();
                thread::spawn(move || Command::new("unshare").args(["-rm", "sh", "-c", &script]).arg(program).output())
            })
            .collect();
        for run in runs {
            let output = run.join().ok().context("a run ended early")??;
            print!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            held &= output.status.success();
        }
    }
    ensure!(held, "the promise was broken");
    println!("the promise held in all {} cases", cases.len());
    Ok(())
}

/// How a case begins.
struct Plan {
    limit: f64,
    floor: f64,
    /// Bytes above the floor that are free at the start.
    room: f64,
    /// The sizes of older recordings, and whether they are kept.
    older: Vec<(f64, bool)>,
}

impl Plan {
    fn new(kind: &str, seed: u64) -> Self {
        let mut random = Rng::with_seed(seed);
        let limit = [60.0, 100.0, 150.0][random.usize(..3)] * GB;
        let floor = [5.0, 20.0, 50.0][random.usize(..3)] * GB;
        let room = if kind == "plenty of room" { 400.0 * GB } else { between(&mut random, 0.5, 30.0) * GB };
        let mut older: Vec<(f64, bool)> =
            (0..random.u32(3..=9)).map(|_| (between(&mut random, 4.0, 22.0) * GB, random.f64() < 0.25)).collect();
        while older.iter().map(|(size, _)| size).sum::<f64>() > limit {
            older.pop();
        }
        Self { limit, floor, room, older }
    }

    fn disk(&self) -> f64 {
        self.floor + self.room + self.older.iter().map(|(size, _)| size).sum::<f64>()
    }
}

fn between(random: &mut Rng, least: f64, most: f64) -> f64 {
    least + random.f64() * (most - least)
}

/// A stream that is being recorded.
struct Stream {
    recording: Recording,
    rate: f64,
    ends: f64,
    /// The number of the next segment.
    next: u32,
    has_stopped: bool,
}

impl Stream {
    fn new(library: &Arc<Library>, now: f64, random: &mut Rng) -> Self {
        Self {
            recording: library.record("channel", 3.5 * GB / 3600.0),
            rate: between(random, 2.8, 4.2) * GB / 3600.0,
            ends: now + between(random, 4.0, 10.0) * 3600.0,
            next: 0,
            has_stopped: false,
        }
    }
}

/// Other programs on the same disk. They write to one large file.
struct Others {
    file: File,
    size: u64,
}

impl Others {
    /// Writes `size` bytes, or as many as fit.
    fn write(&mut self, size: f64) {
        let mut block = [0; 4096];
        for _ in 0..(size / 4096.0) as u64 {
            // A disk that compresses has to store these too.
            fastrand::fill(&mut block);
            if self.file.write_all_at(&block, self.size).is_err() {
                break;
            }
            self.size += 4096;
        }
    }

    fn delete(&mut self, size: f64) -> Result<()> {
        self.size = self.size.saturating_sub(size as u64) / 4096 * 4096;
        Ok(self.file.set_len(self.size)?)
    }
}

/// Records for `hours` on the disk of `disk`, and checks the promise whenever room was taken.
fn run(disk: &Path, kind: &str, seed: u64, hours: f64) -> Result<String> {
    let plan = Plan::new(kind, seed);
    let mut random = Rng::with_seed(seed + 1000);
    let (recordings, links) = (disk.join("recordings"), disk.join("links"));
    fs::create_dir(&recordings)?;
    fs::create_dir(&links)?;

    // Older recordings come from the recorder too.
    let roomy = Rules { limit: u64::MAX, floor: 0, step: 160 << 10, notes: 40 << 10, ..Rules::default() };
    let library = Library::open(&recordings, roomy)?;
    for (size, is_kept) in &plan.older {
        let mut recording = library.record("older", 10_000.0);
        for number in 0..(size / 20_000.0) as u32 {
            ensure!(recording.write(&segment(number, 20_000), 0, SEGMENT)? == Outcome::Saved, "no room at the start");
        }
        if *is_kept {
            library.keep(recording.folder())?;
        }
    }
    let floor = free(disk)?.saturating_sub(plan.room as u64);
    let rules = Rules { limit: plan.limit as u64, floor, when_full: WhenFull::DeleteOldest, ..roomy };
    let library = Library::open(&recordings, rules)?;
    let mut others = Others { file: File::create(disk.join("others"))?, size: 0 };
    let mut streams: Vec<Stream> = (0..random.u32(1..=3)).map(|_| Stream::new(&library, 0.0, &mut random)).collect();

    let mut before = free(disk)?;
    let mut seen: BTreeSet<PathBuf> = folders(&recordings)?.into_iter().collect();
    let (mut recorded, mut stops, mut into_floor, mut refused, mut over_limit) = (0.0, 0, 0, 0, 0);
    for step in 0..(hours * 3600.0 / SEGMENT) as u32 {
        let now = f64::from(step) * SEGMENT;
        let size_of_others = others.size;
        match kind {
            "slow growth" => others.write(2.0 * GB / 3600.0 * SEGMENT),
            "runaway program" if now > 3600.0 => others.write(0.15 * GB * SEGMENT),
            "bursts" if random.f64() < 0.0006 => {
                if random.bool() {
                    others.write(between(&mut random, 1.0, 10.0) * GB);
                } else {
                    others.delete(between(&mut random, 5.0, 20.0) * GB)?;
                }
            }
            "snapshots" if step % 150 == 0 => link_all(&recordings, &links)?,
            _ => {}
        }
        if others.size != size_of_others {
            before = free(disk)?;
        }
        for stream in &mut streams {
            if now > stream.ends {
                if stream.recording.folder().exists() && random.f64() < 0.1 {
                    library.keep(stream.recording.folder())?;
                }
                *stream = Stream::new(&library, now, &mut random);
                before = free(disk)?;
            }
            let size = (stream.rate * SEGMENT * between(&mut random, 0.7, 1.3)) as usize;
            let outcome = stream.recording.write(&segment(stream.next, size), i64::from(stream.next), SEGMENT)?;
            stream.recording.write_note("chat", &[b'a'; 30])?;
            stream.next += 1;
            let after = free(disk)?;
            if after < before && after < floor {
                into_floor = into_floor.max(floor - after);
            }
            before = after;
            refused += u32::from(outcome == Outcome::Refused);
            let is_saved = outcome == Outcome::Saved;
            stops += u32::from(!is_saved && !stream.has_stopped);
            if is_saved && (stream.next == 1 || stream.has_stopped) {
                seen.insert(stream.recording.folder().to_owned());
            }
            stream.has_stopped = !is_saved;
            recorded += if is_saved { size as f64 } else { 0.0 };
        }
        if step % 50 == 0 {
            over_limit = over_limit.max(library.size()?.saturating_sub(rules.limit));
        }
    }
    drop(streams);
    let left = check_recordings(&recordings)?;
    let line = format!(
        "{kind:16} {seed}: recorded {:5.1} GB, deleted {:2} of {}, stopped {stops:3} times, into the floor {into_floor} B, over the limit {over_limit} B, refused {refused}",
        recorded / GB,
        seen.len() - left,
        seen.len(),
    );
    ensure!(into_floor == 0 && over_limit == 0 && refused == 0, "BROKEN {line}");
    Ok(line)
}

/// A segment that says which one it is.
fn segment(number: u32, size: usize) -> Vec<u8> {
    let mut bytes = vec![0x47; size.max(8)];
    bytes[..4].copy_from_slice(&number.to_le_bytes());
    bytes[4..8].copy_from_slice(&(size as u32).to_le_bytes());
    bytes
}

/// Free bytes, after btrfs has written everything out. Its number is up to 30 seconds old otherwise.
fn free(disk: &Path) -> Result<u64> {
    #[cfg(target_os = "linux")]
    rustix::fs::syncfs(File::open(disk)?)?;
    let disk = statvfs(disk)?;
    Ok(disk.f_bavail * disk.f_frsize)
}

/// Holds on to every part, as a snapshot would.
fn link_all(recordings: &Path, links: &Path) -> Result<()> {
    for recording in folders(recordings)? {
        for part in parts(&recording)? {
            let name = format!("{}-{}", name_of(&recording), name_of(&part));
            if !links.join(&name).exists() {
                fs::hard_link(&part, links.join(name))?;
            }
        }
    }
    Ok(())
}

/// Checks that segments are missing only where a part says so, and counts the recordings.
fn check_recordings(recordings: &Path) -> Result<usize> {
    let all = folders(recordings)?;
    for recording in &all {
        let mut expected = None;
        for part in &parts(recording)? {
            let bytes = fs::read(part)?;
            let mut place = 0;
            if name_of(part).contains("after-gap") {
                expected = None;
            }
            while place < bytes.len() {
                let field = |at: usize| u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
                let number = field(place);
                ensure!(expected.is_none_or(|expected| expected == number), "a hidden gap in {}", part.display());
                expected = Some(number + 1);
                place += field(place + 4) as usize;
            }
            ensure!(place == bytes.len(), "{} ends within a segment", part.display());
        }
    }
    Ok(all.len())
}

/// The parts of a recording, in order.
fn parts(recording: &Path) -> Result<Vec<PathBuf>> {
    let mut parts = folders(recording)?;
    parts.retain(|part| part.extension().is_some_and(|kind| kind == "ts"));
    Ok(parts)
}

/// What is in a folder, in order.
fn folders(folder: &Path) -> Result<Vec<PathBuf>> {
    let mut paths = fs::read_dir(folder)?.map(|entry| Ok(entry?.path())).collect::<Result<Vec<_>>>()?;
    paths.sort();
    Ok(paths)
}

fn name_of(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}
