//! Protect provisional assets until the song is published or rolled back.
use anyhow::{bail, Context, Result};
use std::{
    fs::File,
    io,
    path::Path,
    time::{Duration, Instant},
};

pub(super) fn acquire(dir: &Path) -> Result<File> {
    let start = Instant::now();
    loop {
        if let Some(guard) = try_acquire(dir).context("Cannot reserve the song folder")? {
            return Ok(guard);
        }
        if start.elapsed() >= Duration::from_secs(1) {
            bail!("Song folder is busy. Your working copy is intact. Try again.");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(not(windows))]
fn try_acquire(dir: &Path) -> io::Result<Option<File>> {
    // Lock the directory itself. No marker to unlink or recover.
    let file = File::open(dir)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

#[cfg(windows)]
fn try_acquire(dir: &Path) -> io::Result<Option<File>> {
    use std::os::windows::fs::OpenOptionsExt;

    // Windows can't byte-lock directories. Deny all sharing, including
    // deletion. Only our own new marker gets delete-on-close, so process
    // exit releases it and no waiter can hold an unlinked marker.
    const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x04000000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x00200000;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    let path = dir.join(".philoop-assets.saving");
    match File::options()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
        .open(&path)
    {
        Ok(file) => return Ok(Some(file)),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) if e.raw_os_error() == Some(ERROR_SHARING_VIOLATION) => return Ok(None),
        Err(e) => return Err(e),
    }
    // An empty marker surviving a power cut can still be locked. Never
    // truncate or remove an existing entry, even if it looks like ours.
    match File::options()
        .read(true)
        .share_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    {
        Ok(file) => {
            let meta = file.metadata()?;
            if !meta.is_file() || meta.len() != 0 {
                return Err(io::Error::other("Invalid song folder reservation"));
            }
            Ok(Some(file))
        }
        Err(e)
            if e.raw_os_error() == Some(ERROR_SHARING_VIOLATION)
                || matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
                ) =>
        {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}
