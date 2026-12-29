//! The recent past of a stream on disk, to go back to.

use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::disk::{self, if_there};

/// How long a look at the disk counts. What is written in between is subtracted.
const LOOK_INTERVAL: Duration = Duration::from_secs(10);

/// A piece of a stream on disk.
#[derive(Clone, Debug)]
pub struct Piece<K> {
    /// What the caller knows it by, such as the time at which it starts.
    pub key: K,
    /// Its length in seconds.
    pub seconds: f64,
    /// Its length in bytes.
    pub size: u64,
    /// Where it begins in its file.
    pub(crate) offset: u64,
    pub(crate) path: PathBuf,
}

impl<K> Piece<K> {
    /// Reads it from the disk.
    ///
    /// # Errors
    ///
    /// Fails if the file is gone, for example because the piece became too old.
    ///
    /// # Examples
    ///
    /// See [`Rewind::put`].
    pub fn read(&self) -> io::Result<Vec<u8>> {
        let mut file = File::open(&self.path)?;
        file.seek(SeekFrom::Start(self.offset))?;
        let mut bytes = vec![0; self.size as usize];
        file.read_exact(&mut bytes)?;
        Ok(bytes)
    }
}

/// The last minutes of a stream on disk. It gets shorter when the disk gets full, and is deleted when it is dropped.
pub struct Rewind<K> {
    folder: PathBuf,
    /// The bytes that stay free on the disk.
    floor: u64,
    /// The seconds that it keeps.
    kept: f64,
    pieces: VecDeque<Piece<K>>,
    written: u64,
    /// When the disk was looked at, and the bytes above the floor that are left since then. Below it, some are missing.
    room: Option<(Instant, i128)>,
}

impl<K> Rewind<K> {
    /// Keeps the last `seconds` of a stream in `folder`, which it creates. `floor` bytes stay free on the disk.
    ///
    /// # Errors
    ///
    /// Fails if the folder exists or cannot be created.
    ///
    /// # Examples
    ///
    /// See [`Rewind::put`].
    pub fn open(folder: &Path, floor: u64, seconds: f64) -> io::Result<Self> {
        fs::create_dir(folder)?;
        Ok(Self { folder: folder.to_owned(), floor, kept: seconds, pieces: VecDeque::new(), written: 0, room: None })
    }

    /// Adds the newest piece. The oldest ones go when they are too old, or when the disk has no room for both.
    ///
    /// Returns whether the piece was kept.
    ///
    /// # Errors
    ///
    /// Fails if the disk has a problem other than being full.
    ///
    /// # Examples
    ///
    /// ```
    /// let folder = std::env::temp_dir().join(format!("rewind-example-{}", std::process::id()));
    /// let mut rewind = recorder::Rewind::open(&folder, 0, 4.0)?;
    /// for start in [0, 2, 4] {
    ///     assert!(rewind.put(start, b"two seconds", 2.0)?);
    /// }
    /// let starts: Vec<i32> = rewind.pieces().map(|piece| piece.key).collect();
    /// assert_eq!(starts, [2, 4]);
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn put(&mut self, key: K, piece: &[u8], seconds: f64) -> io::Result<bool> {
        let size = piece.len() as u64;
        let mut length: f64 = self.pieces.iter().map(|piece| piece.seconds).sum::<f64>() + seconds;
        while length > self.kept
            && let Some(dropped) = self.drop_oldest()?
        {
            length -= dropped.seconds;
        }
        while self.room()? < i128::from(size) {
            if self.drop_oldest()?.is_none() {
                return Ok(false);
            }
        }
        let path = self.folder.join(format!("{:08}", self.written));
        self.written += 1;
        if let Err(error) = fs::write(&path, piece) {
            if_there(fs::remove_file(&path))?;
            let is_full = matches!(error.kind(), io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded);
            return if is_full { Ok(false) } else { Err(error) };
        }
        if let Some((_, room)) = &mut self.room {
            *room -= i128::from(size);
        }
        self.pieces.push_back(Piece { key, seconds, offset: 0, size, path });
        Ok(true)
    }

    /// What it holds, the oldest first.
    ///
    /// # Examples
    ///
    /// See [`Rewind::put`].
    pub fn pieces(&self) -> impl DoubleEndedIterator<Item = &Piece<K>> {
        self.pieces.iter()
    }

    fn drop_oldest(&mut self) -> io::Result<Option<Piece<K>>> {
        let Some(oldest) = self.pieces.pop_front() else { return Ok(None) };
        if_there(fs::remove_file(&oldest.path))?;
        if let Some((_, room)) = &mut self.room {
            *room += i128::from(oldest.size);
        }
        Ok(Some(oldest))
    }

    /// Bytes that can be written before the disk reaches its floor, or that are missing below it.
    fn room(&mut self) -> io::Result<i128> {
        match self.room {
            Some((looked, room)) if looked.elapsed() < LOOK_INTERVAL => Ok(room),
            _ => {
                let room = i128::from(disk::free_space_lately(&self.folder)?) - i128::from(self.floor);
                self.room = Some((Instant::now(), room));
                Ok(room)
            }
        }
    }
}

impl<K> Drop for Rewind<K> {
    fn drop(&mut self) {
        // What stays behind is deleted at the next start.
        let _ = fs::remove_dir_all(&self.folder);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("rewind-{name}-{}", std::process::id()))
    }

    #[test]
    fn a_disk_at_its_floor_gets_nothing() {
        let folder = folder("floor");
        let mut rewind = Rewind::open(&folder, u64::MAX, 60.0).expect("a folder");
        assert!(!rewind.put(0, &[0; 1000], 2.0).expect("a disk"));
        assert_eq!(fs::read_dir(&folder).expect("a folder").count(), 0);
        drop(rewind);
        assert!(!folder.exists());
    }

    #[test]
    fn a_disk_that_somebody_fills_gets_its_room_back() {
        let folder = folder("filled");
        let mut rewind = Rewind::open(&folder, 0, 60.0).expect("a folder");
        for start in 0..4 {
            assert!(rewind.put(start, &[0; 1000], 2.0).expect("a disk"));
        }
        (rewind.floor, rewind.room) = (u64::MAX, None);
        assert!(!rewind.put(4, &[0; 1000], 2.0).expect("a disk"));
        assert_eq!(fs::read_dir(&folder).expect("a folder").count(), 0);
    }

    #[test]
    fn it_goes_on_when_somebody_deletes_its_files() {
        let folder = folder("deleted");
        let mut rewind = Rewind::open(&folder, 0, 4.0).expect("a folder");
        for start in 0..2 {
            assert!(rewind.put(start, &[0; 1000], 2.0).expect("a disk"));
        }
        for file in fs::read_dir(&folder).expect("a folder") {
            fs::remove_file(file.expect("a file").path()).expect("deleted");
        }
        assert!(rewind.put(2, &[0; 1000], 2.0).expect("a disk"));
        assert_eq!(rewind.pieces().next_back().expect("a piece").key, 2);
    }

    #[test]
    fn the_oldest_goes_when_there_is_no_room_for_both() {
        let folder = folder("room");
        let mut rewind = Rewind::open(&folder, 0, 60.0).expect("a folder");
        rewind.room = Some((Instant::now(), 2_500));
        for start in 0..4 {
            assert!(rewind.put(start, &[start; 1000], 2.0).expect("a disk"));
        }
        assert_eq!(rewind.pieces().map(|piece| piece.key).collect::<Vec<_>>(), [2, 3]);
        assert_eq!(rewind.pieces().next().expect("a piece").read().expect("a file"), [2; 1000]);
        assert_eq!(fs::read_dir(&folder).expect("a folder").count(), 2);
    }
}
