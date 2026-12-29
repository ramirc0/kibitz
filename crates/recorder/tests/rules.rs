//! What the recorder does at its limit. `examples/tiny_disk.rs` covers full disks.

use std::collections::BTreeSet;
use std::fs;
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::thread;

use recorder::{Library, Outcome, Recording, Rules, WhenFull};

/// Room for four parts of ten segments each, and four blocks for what lies beside them.
fn rules(when_full: WhenFull) -> Rules {
    Rules { limit: (4 * 10 + 4) * 4096, floor: 0, when_full, part: 20.0, least: 2.0, step: 4096, notes: 4096 }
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
    // Each index takes a block.
    assert_eq!(library.size().expect("a size"), (4 * 10 + 2) * 4096);

    let first_folder = first.folder().to_owned();
    drop(first);
    fs::remove_dir_all(first_folder).expect("deleted by hand");
    assert_eq!(second.write(&[1; 4096], 0, 2.0).expect("a disk"), Outcome::Saved);
    assert!(second.folder().join("00002-after-gap.ts").exists());
    fs::remove_dir_all(folder).expect("cleaned up");
}

#[test]
fn recordings_that_start_together_have_folders_of_their_own() {
    let folder = folder("together");
    let library = Library::open(&folder, rules(WhenFull::Stop)).expect("a folder");
    let start = || (0..500).map(|_| library.record("channel", 2048.0)).collect::<Vec<_>>();
    let recordings: Vec<Recording> = thread::scope(|scope| {
        let starts = [&start; 4].map(|start| scope.spawn(start));
        starts.into_iter().flat_map(|start| start.join().expect("recordings")).collect()
    });
    let folders: BTreeSet<&Path> = recordings.iter().map(Recording::folder).collect();
    assert_eq!(folders.len(), recordings.len());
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
    assert!(library.size().expect("a size") <= rules(WhenFull::Stop).limit);
    fs::remove_dir_all(folder).expect("cleaned up");
}

#[test]
fn a_running_recording_that_is_kept_or_plays_does_not_lose_its_beginning() {
    let folder = folder("beginning");
    let library = Library::open(&folder, rules(WhenFull::DeleteOldest)).expect("a folder");
    let mut running = library.record("running", 2048.0);
    fill(&mut running, 1);
    let beginning = running.folder().join("00000.ts");

    library.keep(running.folder()).expect("a mark");
    assert!(fill(&mut running, 100) < 100);
    assert!(beginning.exists());

    let playing = library.play(running.folder());
    library.release(running.folder()).expect("no mark");
    assert_eq!(fill(&mut running, 100), 0);
    assert!(beginning.exists());

    drop(playing);
    assert_eq!(fill(&mut running, 100), 100);
    assert!(!beginning.exists());
    fs::remove_dir_all(folder).expect("cleaned up");
}

#[test]
fn the_loop_goes_on_beside_a_large_recording_in_few_parts() {
    let folder = folder("few-parts");
    let library = Library::open(&folder, rules(WhenFull::DeleteOldest)).expect("a folder");
    let mut large = library.record("large", 5000.0);
    large.write(&[1; 10_000], 0, 2.0).expect("a disk");
    let mut small = library.record("small", 1024.0);
    for _ in 0..100 {
        assert_eq!(small.write(&[1; 2048], 0, 2.0).expect("a disk"), Outcome::Saved);
    }
    assert!(large.folder().join("00000.ts").exists());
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
fn a_recording_goes_on_after_an_error_with_a_marked_gap() {
    let folder = folder("error");
    let library = Library::open(&folder, rules(WhenFull::Stop)).expect("a folder");
    let mut recording = library.record("channel", 2048.0);
    // Its index cannot be made, because something else has the name.
    let in_the_way = recording.folder().join("index.tsv");
    fs::create_dir_all(&in_the_way).expect("a folder");
    recording.write(&[1; 4096], 0, 2.0).expect_err("no index");
    fs::remove_dir(&in_the_way).expect("no longer there");
    assert_eq!(fill(&mut recording, 10), 10);

    let path = recording.folder().to_owned();
    let allow = |mode| fs::set_permissions(&path, fs::Permissions::from_mode(mode)).expect("allowed");
    allow(0o500);
    recording.write(&[1; 4096], 0, 2.0).expect_err("no new part");
    allow(0o700);
    assert_eq!(fill(&mut recording, 1), 1);
    assert!(path.join("00002-after-gap.ts").exists());
    assert_eq!(library.saved().expect("a list")[0].seconds, 22.0);
    fs::remove_dir_all(folder).expect("cleaned up");
}

#[test]
fn a_running_recording_starts_over_when_its_folder_is_deleted() {
    let folder = folder("started-over");
    let library = Library::open(&folder, rules(WhenFull::Stop)).expect("a folder");
    let mut recording = library.record("channel", 2048.0);
    fill(&mut recording, 10);
    recording.write_note("chat", b"before").expect("a disk");
    fs::remove_dir_all(recording.folder()).expect("deleted by hand");
    assert_eq!(fill(&mut recording, 10), 10);
    assert!(recording.write_note("chat", b"after").expect("a disk"));
    assert_eq!(library.saved().expect("a list")[0].seconds, 20.0);
    assert_eq!(fs::read(recording.folder().join("notes/chat")).expect("a file"), b"after");
    fs::remove_dir_all(folder).expect("cleaned up");
}

#[test]
fn a_file_that_is_gone_takes_no_room() {
    let folder = folder("gone");
    let library = Library::open(&folder, rules(WhenFull::Stop)).expect("a folder");
    let mut recording = library.record("channel", 2048.0);
    fill(&mut recording, 1);
    recording.write_note("chat", b"hello").expect("a disk");
    // A link to nothing is on the list of files, like one that somebody deletes a moment later.
    std::os::unix::fs::symlink("nowhere", recording.folder().join("notes/link")).expect("a link");
    assert_eq!(fill(&mut recording, 20), 20);
    drop(recording);
    let library = Library::open(&folder, rules(WhenFull::Stop)).expect("a folder");
    assert_eq!(library.saved().expect("a list").len(), 1);
    fs::remove_dir_all(folder).expect("cleaned up");
}

#[test]
fn a_damaged_index_hides_only_what_it_lost() {
    let folder = folder("damaged");
    let library = Library::open(&folder, rules(WhenFull::Stop)).expect("a folder");
    let mut recording = library.record("channel", 2048.0);
    fill(&mut recording, 3);
    let index = recording.folder().join("index.tsv");
    drop(recording);
    let mut bytes = fs::read(&index).expect("an index");
    let first_line = bytes.iter().position(|byte| *byte == b'\n').expect("a line");
    bytes[..first_line].fill(0xff);
    fs::write(&index, bytes).expect("a file");
    assert_eq!(library.saved().expect("a list")[0].seconds, 4.0);
    fs::remove_dir_all(folder).expect("cleaned up");
}

#[test]
fn recordings_can_vanish_while_somebody_counts_them() {
    let folder = folder("vanishing");
    let library = Library::open(&folder, rules(WhenFull::Stop)).expect("a folder");
    let vanishing = thread::spawn({
        let library = library.clone();
        move || {
            for _ in 0..300 {
                let mut recording = library.record("channel", 2048.0);
                fill(&mut recording, 1);
                fs::remove_dir_all(recording.folder()).expect("deleted by hand");
            }
        }
    });
    while !vanishing.is_finished() {
        library.saved().expect("a list");
        library.room_left().expect("a size");
        library.beyond_limit().expect("a list");
    }
    vanishing.join().expect("no panic");
    fs::remove_dir_all(folder).expect("cleaned up");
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
    library.follow(Rules { limit: 11 * 4096, ..rules(WhenFull::DeleteOldest) });
    let mut running = library.record("running", 2048.0);
    assert_eq!(running.write(&[1; 4096], 0, 2.0).expect("a disk"), Outcome::NoRoom);
    assert!(oldest.exists() && newer.exists());

    assert_eq!(library.beyond_limit().expect("a list"), std::slice::from_ref(&oldest));
    let playing = library.play(&oldest);
    assert_eq!(library.beyond_limit().expect("a list"), std::slice::from_ref(&newer));
    drop(playing);
    library.trim(std::slice::from_ref(&oldest)).expect("deleted");
    assert!(!oldest.exists() && newer.exists());
    fs::remove_dir_all(folder).expect("cleaned up");
}

#[test]
fn what_was_deleted_goes_before_the_oldest() {
    let folder = folder("deleted-first");
    let library = Library::open(&folder, rules(WhenFull::Stop)).expect("a folder");
    let recordings = ["oldest", "deleted", "newest"].map(|name| {
        let mut recording = library.record(name, 2048.0);
        fill(&mut recording, 10);
        recording.folder().to_owned()
    });
    library.discard(&recordings[1]).expect("a mark");

    library.follow(Rules { limit: 22 * 4096, ..rules(WhenFull::Stop) });
    assert!(library.beyond_limit().expect("a list").is_empty());
    library.follow(Rules { limit: 11 * 4096, ..rules(WhenFull::Stop) });
    assert_eq!(library.beyond_limit().expect("a list"), recordings[..1]);

    library.follow(Rules { limit: 0, ..rules(WhenFull::Stop) });
    library.trim(&recordings[..1]).expect("deleted");
    assert_eq!(recordings.map(|recording| recording.exists()), [false, false, true], "nobody named the newest");
    fs::remove_dir_all(folder).expect("cleaned up");
}

#[test]
fn a_running_recording_follows_a_new_limit() {
    let folder = folder("changed");
    let library = Library::open(&folder, rules(WhenFull::DeleteOldest)).expect("a folder");
    let mut oldest = library.record("oldest", 2048.0);
    fill(&mut oldest, 10);
    let oldest_folder = oldest.folder().to_owned();
    drop(oldest);

    let mut running = library.record("running", 2048.0);
    assert_eq!(fill(&mut running, 5), 5);
    library.follow(Rules { limit: 11 * 4096, ..rules(WhenFull::DeleteOldest) });
    assert_eq!(fill(&mut running, 100), 5, "the part that runs is finished");
    assert!(oldest_folder.exists());

    library.follow(rules(WhenFull::Stop));
    assert_eq!(fill(&mut running, 10), 10);
    fs::remove_dir_all(folder).expect("cleaned up");
}

#[test]
fn what_was_deleted_goes_when_its_room_is_needed() {
    let folder = folder("discarded");
    let library = Library::open(&folder, rules(WhenFull::Stop)).expect("a folder");
    let mut first = library.record("first", 2048.0);
    assert_eq!(fill(&mut first, 100), 41);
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
    library.recover().expect("a disk");
    assert_eq!(library.size().expect("a size"), (10 + 1) * 4096, "it still runs");
    // Nothing tidies up after a process that was killed.
    std::mem::forget(recording);
    let library = Library::open(&folder, rules(WhenFull::Stop)).expect("a folder");
    library.recover().expect("a disk");
    assert_eq!(library.size().expect("a size"), (2 + 1) * 4096);
    fs::remove_dir_all(folder).expect("cleaned up");
}

/// Bytes that everything in a folder takes on the disk.
fn taken(folder: &Path) -> u64 {
    let entries = fs::read_dir(folder).expect("a folder").map(|entry| entry.expect("an entry").path());
    entries.map(|path| if path.is_dir() { taken(&path) } else { path.metadata().expect("a file").blocks() * 512 }).sum()
}

#[test]
fn what_lies_beside_the_video_counts_too() {
    let folder = folder("beside");
    let rules = rules(WhenFull::Stop);
    let library = Library::open(&folder, rules).expect("a folder");
    let mut recording = library.record("channel", 2048.0);
    let mut noted = 0;
    for _ in 0..200 {
        recording.write(&[1; 4096], 0, 2.0).expect("a disk");
        noted += u32::from(recording.write_note("chat", &[b'a'; 1000]).expect("a disk"));
        assert!(taken(&folder) <= rules.limit, "{} bytes", taken(&folder));
        assert_eq!(library.size().expect("a size"), taken(&folder));
    }
    assert!(noted > 5);
    fs::remove_dir_all(folder).expect("cleaned up");
}

#[test]
fn an_added_file_keeps_to_its_room_and_goes_with_its_recording() {
    let folder = folder("added");
    let library = Library::open(&folder, rules(WhenFull::Stop)).expect("a folder");
    let mut recording = library.record("channel", 2048.0);
    fill(&mut recording, 10);
    let before = library.size().expect("a size");

    let (path, mut file) = library.add_file(recording.folder(), "a.mp4", 9000).expect("a disk").expect("room");
    assert_eq!(library.size().expect("a size"), before + 3 * 4096);
    file.write_all(&[1; 9000]).expect("booked room");
    assert_eq!(file.write_all(&[1; 1]).expect_err("too much").kind(), ErrorKind::StorageFull);
    drop(file);
    assert_eq!(fs::metadata(&path).expect("a file").len(), 9000);

    let (path_of_small, file) = library.add_file(recording.folder(), "b.mp4", 9000).expect("a disk").expect("room");
    drop(file);
    assert_eq!(fs::metadata(path_of_small).expect("a file").blocks(), 0, "unused room comes back");
    assert!(library.add_file(recording.folder(), "c.mp4", 44 * 4096).expect("a disk").is_none());
    assert!(!recording.folder().join("notes/c.mp4").exists());

    let folder_of_recording = recording.folder().to_owned();
    drop(recording);
    library.discard(&folder_of_recording).expect("a mark");
    library.delete_discarded().expect("a disk");
    assert!(!path.exists() && !folder_of_recording.exists());
    fs::remove_dir_all(folder).expect("cleaned up");
}

#[test]
fn a_recording_that_plays_twice_is_safe_until_both_end() {
    let folder = folder("twice");
    let library = Library::open(&folder, rules(WhenFull::Stop)).expect("a folder");
    let mut recording = library.record("channel", 2048.0);
    fill(&mut recording, 1);
    let path = recording.folder().to_owned();
    drop(recording);
    let (first, second) = (library.play(&path), library.play(&path));
    library.discard(&path).expect("a mark");
    drop(first);
    library.delete_discarded().expect("a disk");
    assert!(path.exists());
    drop(second);
    library.delete_discarded().expect("a disk");
    assert!(!path.exists());
    fs::remove_dir_all(folder).expect("cleaned up");
}
