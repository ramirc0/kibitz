//! What the operating system says about a disk, and booking room on it.

use std::fs::{self, File};
use std::io::{self, ErrorKind};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use rustix::fs::statvfs;
use rustix::io::Errno;

/// The disk that a path is on. It tells an unplugged disk from the empty folder that stays behind.
pub fn device_of(path: &Path) -> io::Result<u64> {
    Ok(path.metadata()?.dev())
}

/// Bytes that are free on the disk of `folder` right now.
///
/// Btrfs updates this number only every 30 seconds, unless it has to write everything out first.
pub fn free_space(folder: &Path) -> io::Result<u64> {
    #[cfg(target_os = "linux")]
    rustix::fs::syncfs(File::open(folder)?)?;
    free_space_lately(folder)
}

/// Bytes that are free on the disk of `folder`, as the system last counted them. On Btrfs, that can be 30 seconds ago.
///
/// # Errors
///
/// Fails if the folder is missing or its disk cannot be asked.
///
/// # Examples
///
/// ```
/// let free = recorder::free_space_lately(&std::env::temp_dir())?;
/// println!("{free} bytes are free");
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn free_space_lately(folder: &Path) -> io::Result<u64> {
    let disk = statvfs(folder)?;
    Ok(disk.f_bavail * disk.f_frsize)
}

/// The smallest number of bytes that the disk of `folder` hands out.
pub fn block_size(folder: &Path) -> io::Result<u64> {
    Ok(statvfs(folder)?.f_frsize)
}

/// Bytes that a file takes on the disk, with the room that it has booked. One that is gone takes none.
pub fn taken_by(file: &Path) -> io::Result<u64> {
    Ok(if_there(file.metadata())?.map_or(0, |found| found.blocks() * 512))
}

/// What came of looking at a file, or nothing if it is gone.
///
/// Files vanish at any moment: here because their room is needed, and in other programs by hand.
pub fn if_there<T>(looked: io::Result<T>) -> io::Result<Option<T>> {
    match looked {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        looked => looked.map(Some),
    }
}

/// How much room a file got.
pub enum Booked {
    /// These bytes can be written, whatever other programs do.
    Bytes(u64),
    /// This disk cannot book room.
    Impossible,
}

/// Creates a file with up to `wanted` booked bytes. There is none if fewer than `least` fit.
pub fn create_booked(path: &Path, wanted: u64, least: u64, step: u64) -> io::Result<Option<(File, Booked)>> {
    let file = File::create_new(path)?;
    let booked = match book(&file, 0, wanted, step) {
        Ok(Booked::Bytes(booked)) if booked < least => Ok(None),
        booked => booked.map(Some),
    };
    if !matches!(booked, Ok(Some(_))) {
        fs::remove_file(path)?;
    }
    Ok(booked?.map(|booked| (file, booked)))
}

/// Books up to `wanted` bytes behind the first `before` ones of a file, in steps of `step`.
///
/// Btrfs gives back only whole blocks. Small steps make small blocks.
pub fn book(file: &File, before: u64, wanted: u64, step: u64) -> io::Result<Booked> {
    let mut booked = 0;
    while booked < wanted {
        let size = step.min(wanted - booked);
        match book_step(file, before + booked, size) {
            Ok(()) => booked += size,
            Err(Errno::INTR) => {}
            Err(Errno::NOSPC | Errno::DQUOT) => break,
            // Linux has one number for both of these. A Mac has two, and answers with the first.
            Err(error) if booked == 0 && [Errno::NOTSUP, Errno::OPNOTSUPP].contains(&error) => {
                return Ok(Booked::Impossible);
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(Booked::Bytes(booked))
}

/// Ends a file after `length` bytes, and gives back what it has booked behind them.
pub fn give_back(file: &File, length: u64) -> io::Result<()> {
    if cfg!(target_os = "macos") {
        // APFS keeps the room unless the file gets shorter.
        file.set_len(length + 1)?;
    }
    file.set_len(length)
}

/// Books `size` bytes behind the first `booked` ones. The length of the file stays the same.
#[cfg(target_os = "linux")]
fn book_step(file: &File, booked: u64, size: u64) -> rustix::io::Result<()> {
    rustix::fs::fallocate(file, rustix::fs::FallocateFlags::KEEP_SIZE, booked, size)
}

/// Books `size` bytes behind everything that the file has booked. The length of the file stays the same.
#[cfg(target_os = "macos")]
fn book_step(file: &File, _: u64, size: u64) -> rustix::io::Result<()> {
    use std::os::fd::AsRawFd;

    let mut request = libc::fstore_t {
        fst_flags: libc::F_ALLOCATEALL,
        fst_posmode: libc::F_PEOFPOSMODE,
        fst_offset: 0,
        fst_length: size as libc::off_t,
        fst_bytesalloc: 0,
    };
    // SAFETY: the file is open, and the request outlives the call.
    match unsafe { libc::fcntl(file.as_raw_fd(), libc::F_PREALLOCATE, &mut request) } {
        -1 => Err(Errno::from_io_error(&io::Error::last_os_error()).unwrap_or(Errno::IO)),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_cannot_book_room_says_so() {
        let path = if cfg!(target_os = "macos") { "/dev/null" } else { "/proc/self/comm" };
        let file = File::options().write(true).open(path).expect("a file");
        assert!(matches!(book(&file, 0, 4096, 4096), Ok(Booked::Impossible)));
    }
}
