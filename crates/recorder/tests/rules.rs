//! What the recorder does at its limit. `examples/tiny_disk.rs` covers full disks.

use std::fs;
use std::path::PathBuf;

use recorder::{Library, Outcome, Recording, Rules, WhenFull};

/// Room for four parts of ten segments each.
fn rules(when_full: WhenFull) -> Rules {
    Rules { limit: 4 * 10 * 4096, floor: 0, when_full, part: 20.0, least: 2.0, step: 4096 }
}

fn folder(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("recorder-{name}-{}", std::process::id()));
    fs::create_dir(&folder).expect("a new folder");
    folder
}

/// Writes segments until one is not saved, and says how many were.
fn fill(recording: &mut Recording, most: usize) -> usize {
    (0..most).take_while(|_| recording.write(&[1; 4096], 0, 2.0).expect("a disk") == Outcome::Saved).count()
}

#[test]
fn recording_stops_at_the_limit_and_goes_on_after_a_marked_gap() {
    let folder = folder("stop");
    let library = Library::open(&folder, rules(WhenFull::Stop)).expect("a folder");
    let mut first = library.record("first", 2048.0);
    assert_eq!(fill(&mut first, 15), 15);
    let mut second = library.record("second", 2048.0);
    assert_eq!(fill(&mut second, 100), 20);
    assert_eq!(library.size().expect("a size"), 4 * 10 * 4096);

    let first_folder = first.folder().to_owned();
    drop(first);
    fs::remove_dir_all(first_folder).expect("deleted by hand");
    assert_eq!(second.write(&[1; 4096], 0, 2.0).expect("a disk"), Outcome::Saved);
    assert!(second.folder().join("00002-after-gap.ts").exists());
    fs::remove_dir_all(folder).expect("cleaned up");
}

#[test]
fn the_loop_spares_kept_recordings_and_foreign_files() {
    let folder = folder("loop");
    fs::create_dir(folder.join("0 holiday")).expect("a folder");
    fs::write(folder.join("0 holiday/video.ts"), [0; 4096]).expect("a file");
    let library = Library::open(&folder, rules(WhenFull::DeleteOldest)).expect("a folder");
    let finished = |name| {
        let mut recording = library.record(name, 2048.0);
        fill(&mut recording, 10);
        recording.folder().to_owned()
    };
    let (kept, oldest) = (finished("kept"), finished("oldest"));
    library.keep(&kept).expect("a mark");

    let mut running = library.record("running", 2048.0);
    assert_eq!(fill(&mut running, 100), 100);
    assert!(kept.join("00000.ts").exists());
    assert!(!oldest.exists());
    assert!(folder.join("0 holiday/video.ts").exists());
    assert!(!running.folder().join("00000.ts").exists(), "its own beginning made room");
    assert!(library.size().expect("a size") <= 4 * 10 * 4096);
    fs::remove_dir_all(folder).expect("cleaned up");
}

#[test]
fn nothing_is_written_where_the_disk_was() {
    let folder = folder("missing");
    let library = Library::open(&folder, rules(WhenFull::Stop)).expect("a folder");
    let mut recording = library.record("channel", 2048.0);
    fs::remove_dir(&folder).expect("no longer there");
    assert_eq!(recording.write(&[1; 4096], 0, 2.0).expect("no error"), Outcome::DiskMissing);
    assert!(!folder.exists());
}

#[test]
fn a_lower_limit_deletes_nothing_until_somebody_says_so() {
    let folder = folder("lower");
    let library = Library::open(&folder, rules(WhenFull::DeleteOldest)).expect("a folder");
    let finished = |name| {
        let mut recording = library.record(name, 2048.0);
        fill(&mut recording, 10);
        recording.folder().to_owned()
    };
    let (oldest, newer) = (finished("oldest"), finished("newer"));
    library.follow(Rules { limit: 10 * 4096, ..rules(WhenFull::DeleteOldest) });
    let mut running = library.record("running", 2048.0);
    assert_eq!(running.write(&[1; 4096], 0, 2.0).expect("a disk"), Outcome::NoRoom);
    assert!(oldest.exists() && newer.exists());

    assert_eq!(library.beyond_limit().expect("a list"), std::slice::from_ref(&oldest));
    let playing = library.play(&oldest);
    assert_eq!(library.beyond_limit().expect("a list"), std::slice::from_ref(&newer));
    drop(playing);
    library.trim().expect("deleted");
    assert!(!oldest.exists() && newer.exists());
    fs::remove_dir_all(folder).expect("cleaned up");
}

#[test]
fn what_was_deleted_goes_when_its_room_is_needed() {
    let folder = folder("discarded");
    let library = Library::open(&folder, rules(WhenFull::Stop)).expect("a folder");
    let mut first = library.record("first", 2048.0);
    assert_eq!(fill(&mut first, 100), 40);
    let first_folder = first.folder().to_owned();
    drop(first);
    library.discard(&first_folder).expect("a mark");
    assert!(library.saved().expect("a list")[0].is_discarded);
    let mut second = library.record("second", 2048.0);
    assert_eq!(fill(&mut second, 10), 10);
    assert!(!first_folder.exists());
    fs::remove_dir_all(folder).expect("cleaned up");
}

#[test]
fn room_that_a_crash_left_booked_comes_back() {
    let folder = folder("crash");
    let library = Library::open(&folder, rules(WhenFull::Stop)).expect("a folder");
    let mut recording = library.record("channel", 2048.0);
    fill(&mut recording, 2);
    assert_eq!(library.size().expect("a size"), 10 * 4096);
    // Nothing tidies up after a process that was killed.
    std::mem::forget(recording);
    let library = Library::open(&folder, rules(WhenFull::Stop)).expect("a folder");
    assert_eq!(library.size().expect("a size"), 2 * 4096);
    fs::remove_dir_all(folder).expect("cleaned up");
}
