//! What the operating system says about a disk, and booking room on it.

use std::fs::File;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use rustix::fs::{FallocateFlags, fallocate, statvfs};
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
    let disk = statvfs(folder)?;
    Ok(disk.f_bavail * disk.f_frsize)
}

/// The smallest number of bytes that the disk of `folder` hands out.
pub fn block_size(folder: &Path) -> io::Result<u64> {
    Ok(statvfs(folder)?.f_frsize)
}

/// Bytes that a file takes on the disk, with the room that it has booked.
pub fn taken_by(file: &Path) -> io::Result<u64> {
    Ok(file.metadata()?.blocks() * 512)
}

/// How much room a file got.
pub enum Booked {
    /// These bytes can be written, whatever other programs do.
    Bytes(u64),
    /// This disk cannot book room.
    Impossible,
}

/// Books up to `wanted` bytes for an empty file, in steps of `step`.
///
/// Btrfs gives back only whole blocks. Small steps make small blocks.
pub fn book(file: &File, wanted: u64, step: u64) -> io::Result<Booked> {
    let mut booked = 0;
    while booked < wanted {
        let size = step.min(wanted - booked);
        match fallocate(file, FallocateFlags::KEEP_SIZE, booked, size) {
            Ok(()) => booked += size,
            Err(Errno::INTR) => {}
            Err(Errno::NOSPC | Errno::DQUOT) => break,
            Err(Errno::OPNOTSUPP) if booked == 0 => return Ok(Booked::Impossible),
            Err(error) => return Err(error.into()),
        }
    }
    Ok(Booked::Bytes(booked))
}
