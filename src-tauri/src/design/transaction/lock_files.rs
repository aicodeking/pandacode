//! The per-checkout recovery lock files: opening without following links, waiting for
//! another process with backoff, surviving a prune, and recording the checkout they guard.
use crate::design::Result;
use std::{fs, io};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use super::{recovery_lock_retry_delay, recovery_lock_wait, RECOVERY_BUSY_ERROR, RECOVERY_ERROR};
use super::coordination::recovery_dir;

pub(in crate::design) fn recovery_lock_path(checkout: &Path, key: &str, create: bool) -> Result<PathBuf> {
    Ok(recovery_dir(checkout, create)?.join(format!("{key}.lock")))
}

/// Times a lock is reopened after its file was pruned ([`super::super::recovery_locks`]) between
/// opening and locking it.
pub(super) const RECOVERY_LOCK_REOPENS: usize = 8;

/// The caller keeps this private handle alive for the complete checkout operation. A lock
/// whose file was pruned while this call waited for it no longer guards anything, so it is
/// reopened at the path (or, without `create`, reported as absent).
pub(in crate::design) fn lock_recovery_state(
    path: &Path,
    create: bool,
    exclusive: bool,
) -> Result<Option<File>> {
    for _ in 0..RECOVERY_LOCK_REOPENS {
        let Some(lock) = lock_recovery_file(path, create, exclusive)? else {
            return Ok(None);
        };
        if lock_still_linked(path, &lock)? {
            return Ok(Some(lock));
        }
        let _ = lock.unlock();
    }
    Err(RECOVERY_BUSY_ERROR.into())
}

/// Whether `path` still names the file `lock` holds: a pruned lock file was unlinked (or
/// replaced) after it was opened.
#[cfg(unix)]
pub(in crate::design) fn lock_still_linked(path: &Path, lock: &File) -> Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let held = lock.metadata().map_err(|_| RECOVERY_ERROR)?;
    match fs::symlink_metadata(path) {
        Ok(linked) => Ok(linked.dev() == held.dev() && linked.ino() == held.ino()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(RECOVERY_ERROR.into()),
    }
}

/// Lock files are only pruned on Unix, so a held one is always still linked elsewhere.
#[cfg(not(unix))]
pub(in crate::design) fn lock_still_linked(_path: &Path, _lock: &File) -> Result<bool> {
    Ok(true)
}

/// Records `root`, the checkout an exclusively held lock guards, as the lock file's content,
/// so a sweep can tell whether that checkout still exists ([`super::super::recovery_locks`]).
/// Best effort: the lock works the same with no record.
pub(in crate::design) fn record_lock_checkout(lock: &File, root: &Path) {
    use std::io::{Seek, SeekFrom};
    let wanted = root.as_os_str().as_encoded_bytes();
    let mut current = Vec::new();
    let mut reader = lock;
    let read = reader.seek(SeekFrom::Start(0)).is_ok()
        && (&mut reader)
            .take(MAX_LOCK_RECORD + 1)
            .read_to_end(&mut current)
            .is_ok();
    if read && current == wanted {
        return;
    }
    let mut writer = lock;
    let _ = (|| -> io::Result<()> {
        writer.set_len(0)?;
        writer.seek(SeekFrom::Start(0))?;
        writer.write_all(wanted)
    })();
}

/// Longest checkout path a lock file records.
pub(in crate::design) const MAX_LOCK_RECORD: u64 = 16 * 1024;

pub(super) fn lock_recovery_file(path: &Path, create: bool, exclusive: bool) -> Result<Option<File>> {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(true)
        .create(create)
        .truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::custom_flags(&mut options, 0x0020_0000);
    let lock = match options.open(path) {
        Ok(lock) => lock,
        Err(error) if !create && error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(RECOVERY_ERROR.into()),
    };
    let metadata = lock.metadata().map_err(|_| RECOVERY_ERROR)?;
    if !metadata.is_file() {
        return Err(RECOVERY_ERROR.into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return Err(RECOVERY_ERROR.into());
        }
    }
    let deadline = std::time::Instant::now() + recovery_lock_wait();
    for attempt in 0.. {
        let acquired = if exclusive {
            lock.try_lock()
        } else {
            lock.try_lock_shared()
        };
        match acquired {
            Ok(()) => return Ok(Some(lock)),
            Err(fs::TryLockError::WouldBlock) => {
                let now = std::time::Instant::now();
                if now >= deadline {
                    break;
                }
                std::thread::sleep(recovery_lock_retry_delay(attempt).min(deadline - now));
            }
            Err(fs::TryLockError::Error(_)) => return Err(RECOVERY_ERROR.into()),
        }
    }
    Err(RECOVERY_BUSY_ERROR.into())
}

/// A reader that found no lock initially may proceed without creating one. A first writer
/// creates the lock before changing the checkout and leaves it in place, so a reader that
/// raced that writer can detect the overlap and discard its snapshot.
pub(in crate::design) fn verify_no_new_recovery_lock(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(RECOVERY_ERROR.into()),
        Ok(_) => Err(RECOVERY_BUSY_ERROR.into()),
    }
}
