//! The recent past of a stream on disk, to go back to.

use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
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

/// What all [`Rewind`]s that share it may keep. A change counts from the next piece of each one on.
#[derive(Debug)]
pub struct RewindLimits(Mutex<(u64, f64)>);

impl RewindLimits {
    /// Leaves `floor` bytes free on the disk, and keeps the last `seconds` of a stream.
    ///
    /// # Examples
    ///
    /// See [`RewindLimits::change`].
    pub fn new(floor: u64, seconds: f64) -> Self {
        Self(Mutex::new((floor, seconds)))
    }

    /// Changes both limits.
    ///
    /// # Examples
    ///
    /// ```
    /// let folder = std::env::temp_dir().join(format!("rewind-limits-{}", std::process::id()));
    /// let limits = std::sync::Arc::new(recorder::RewindLimits::new(0, 60.0));
    /// let mut rewind = recorder::Rewind::open(&folder, limits.clone())?;
    /// for start in [0, 2, 4] {
    ///     rewind.put(start, b"two seconds", 2.0)?;
    /// }
    /// limits.change(0, 4.0);
    /// rewind.put(6, b"two seconds", 2.0)?;
    /// let starts: Vec<i32> = rewind.pieces().map(|piece| piece.key).collect();
    /// assert_eq!(starts, [4, 6]);
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn change(&self, floor: u64, seconds: f64) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = (floor, seconds);
    }

    fn now(&self) -> (u64, f64) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The last minutes of a stream on disk. It gets shorter when the disk gets full, and is deleted when it is dropped.
pub struct Rewind<K> {
    folder: PathBuf,
    limits: Arc<RewindLimits>,
    pieces: VecDeque<Piece<K>>,
    written: u64,
    /// When the disk was looked at, and the bytes that are free since then.
    free: Option<(Instant, i128)>,
}

impl<K> Rewind<K> {
    /// Keeps the past of a stream in `folder`, which it creates.
    ///
    /// # Errors
    ///
    /// Fails if the folder exists or cannot be created.
    ///
    /// # Examples
    ///
    /// See [`Rewind::put`].
    pub fn open(folder: &Path, limits: Arc<RewindLimits>) -> io::Result<Self> {
        fs::create_dir(folder)?;
        Ok(Self { folder: folder.to_owned(), limits, pieces: VecDeque::new(), written: 0, free: None })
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
    /// let limits = std::sync::Arc::new(recorder::RewindLimits::new(0, 4.0));
    /// let mut rewind = recorder::Rewind::open(&folder, limits)?;
    /// for start in [0, 2, 4] {
    ///     assert!(rewind.put(start, b"two seconds", 2.0)?);
    /// }
    /// let starts: Vec<i32> = rewind.pieces().map(|piece| piece.key).collect();
    /// assert_eq!(starts, [2, 4]);
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn put(&mut self, key: K, piece: &[u8], seconds: f64) -> io::Result<bool> {
        let (size, (floor, most)) = (piece.len() as u64, self.limits.now());
        let mut length: f64 = self.pieces.iter().map(|piece| piece.seconds).sum::<f64>() + seconds;
        while length > most
            && let Some(dropped) = self.drop_oldest()?
        {
            length -= dropped.seconds;
        }
        while self.free()? < i128::from(floor) + i128::from(size) {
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
        if let Some((_, free)) = &mut self.free {
            *free -= i128::from(size);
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
        if let Some((_, free)) = &mut self.free {
            *free += i128::from(oldest.size);
        }
        Ok(Some(oldest))
    }

    /// Bytes that are free on the disk.
    fn free(&mut self) -> io::Result<i128> {
        match self.free {
            Some((looked, free)) if looked.elapsed() < LOOK_INTERVAL => Ok(free),
            _ => {
                let free = disk::free_space_lately(&self.folder)?.into();
                self.free = Some((Instant::now(), free));
                Ok(free)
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

    fn rewind(folder: &Path, floor: u64, seconds: f64) -> Rewind<u8> {
        Rewind::open(folder, Arc::new(RewindLimits::new(floor, seconds))).expect("a folder")
    }

    #[test]
    fn a_disk_at_its_floor_gets_nothing() {
        let folder = folder("floor");
        let mut rewind = rewind(&folder, u64::MAX, 60.0);
        assert!(!rewind.put(0, &[0; 1000], 2.0).expect("a disk"));
        assert_eq!(fs::read_dir(&folder).expect("a folder").count(), 0);
        drop(rewind);
        assert!(!folder.exists());
    }

    #[test]
    fn a_disk_that_somebody_fills_gets_its_room_back() {
        let folder = folder("filled");
        let mut rewind = rewind(&folder, 0, 60.0);
        for start in 0..4 {
            assert!(rewind.put(start, &[0; 1000], 2.0).expect("a disk"));
        }
        rewind.limits.change(u64::MAX, 60.0);
        assert!(!rewind.put(4, &[0; 1000], 2.0).expect("a disk"));
        assert_eq!(fs::read_dir(&folder).expect("a folder").count(), 0);
    }

    #[test]
    fn it_goes_on_when_somebody_deletes_its_files() {
        let folder = folder("deleted");
        let mut rewind = rewind(&folder, 0, 4.0);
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
        let mut rewind = rewind(&folder, 0, 60.0);
        rewind.free = Some((Instant::now(), 2_500));
        for start in 0..4 {
            assert!(rewind.put(start, &[start; 1000], 2.0).expect("a disk"));
        }
        assert_eq!(rewind.pieces().map(|piece| piece.key).collect::<Vec<_>>(), [2, 3]);
        assert_eq!(rewind.pieces().next().expect("a piece").read().expect("a file"), [2; 1000]);
        assert_eq!(fs::read_dir(&folder).expect("a folder").count(), 2);
    }
}
