//! Pruning of per-checkout recovery lock files (`<checkout identity>.lock` in the shared
//! recovery folder). Every checkout PandaCode has written designs in leaves one behind, so a
//! lock whose checkout no longer resolves is removed, while holding it: right after a
//! worktree is removed, and by an age-bounded sweep.
//!
//! Removing a lock file is safe only when nobody holds it and nobody can still lock the
//! unlinked file: each prune takes the lock exclusively without waiting, and every locker
//! re-checks after locking that its file is still linked ([`lock_still_linked`]). A lock
//! whose checkout still has a recovery journal is always kept. Pruning runs on Unix only.
use super::transaction::{sweep_recovery_dir, verify_private_dir, RECOVERY_ERROR};
#[cfg(unix)]
use super::transaction::{lock_still_linked, MAX_LOCK_RECORD};
use crate::checkout::open_checkout_dir;
use std::path::{Path, PathBuf};
use super::Result;
#[cfg(unix)]
use std::io::Read;
use std::time::Duration;

/// How old a lock file must be before a sweep may prune it.
pub(crate) const LOCK_SWEEP_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// The recovery lock identity of the checkout at `root`, while it still exists.
pub(crate) fn checkout_lock_key(root: &Path) -> Option<String> {
    open_checkout_dir(root)
        .ok()
        .map(|checkout| checkout.physical_key())
}

/// Prunes the lock file of a checkout that was just removed (its `key` taken by
/// [`checkout_lock_key`] before the removal). Returns whether a file was removed.
pub(crate) fn prune_removed_checkout_lock(key: &str) -> Result<bool> {
    let dir = match recovery_folder()? {
        Some(dir) => dir,
        None => return Ok(false),
    };
    prune_lock(&dir, key, Duration::ZERO)
}

/// Prunes every lock file at least `min_age` old whose checkout no longer resolves. Returns
/// how many were removed.
pub(crate) fn sweep_recovery_locks(min_age: Duration) -> Result<usize> {
    let Some(dir) = recovery_folder()? else {
        return Ok(0);
    };
    let entries = std::fs::read_dir(&dir).map_err(|_| RECOVERY_ERROR)?;
    let mut pruned = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(key) = name.to_str().and_then(|name| name.strip_suffix(".lock")) else {
            continue;
        };
        if valid_key(key) && prune_lock(&dir, key, min_age)? {
            pruned += 1;
        }
    }
    Ok(pruned)
}

/// Runs [`sweep_recovery_locks`] once per process, in the background.
pub(crate) fn sweep_recovery_locks_in_background() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        std::thread::spawn(|| {
            if let Err(error) = sweep_recovery_locks(LOCK_SWEEP_AGE) {
                eprintln!("Design recovery lock sweep failed: {error}");
            }
        });
    });
}

fn recovery_folder() -> Result<Option<PathBuf>> {
    let Some(dir) = sweep_recovery_dir() else {
        return Ok(None);
    };
    match verify_private_dir(&dir) {
        Ok(()) => Ok(Some(dir)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(RECOVERY_ERROR.into()),
    }
}

/// A physical checkout identity as [`CheckoutDir::physical_key`] spells it.
fn valid_key(key: &str) -> bool {
    (1..=96).contains(&key.len())
        && !key.starts_with(['.', '-'])
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

/// Whether any recovery journal of `key` is waiting in `dir` (see
/// `DesignDir::has_recovery_journals`).
#[cfg(unix)]
fn has_journals(dir: &Path, key: &str) -> Result<bool> {
    let prefix = format!("{key}-");
    let legacy = format!("{key}.json");
    let entries = std::fs::read_dir(dir).map_err(|_| RECOVERY_ERROR)?;
    for entry in entries {
        let name = entry.map_err(|_| RECOVERY_ERROR)?.file_name();
        if name.to_str().is_some_and(|name| {
            name == legacy || (name.starts_with(&prefix) && name.ends_with(".json"))
        }) {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(not(unix))]
fn prune_lock(_dir: &Path, _key: &str, _min_age: Duration) -> Result<bool> {
    Ok(false)
}

/// Removes `<key>.lock` from `dir` when it is at least `min_age` old, nobody holds it, the
/// checkout it records no longer resolves to `key`, and no journal of `key` is waiting.
#[cfg(unix)]
fn prune_lock(dir: &Path, key: &str, min_age: Duration) -> Result<bool> {
    let path = dir.join(format!("{key}.lock"));
    let Some(lock) = try_lock_now(&path)? else {
        return Ok(false);
    };
    let metadata = lock.metadata().map_err(|_| RECOVERY_ERROR)?;
    let age = metadata
        .modified()
        .ok()
        .and_then(|modified| std::time::SystemTime::now().duration_since(modified).ok())
        .unwrap_or_default();
    if !metadata.is_file()
        || age < min_age
        || records_live_checkout(&lock, key)
        || has_journals(dir, key)?
        || !lock_still_linked(&path, &lock)?
    {
        let _ = lock.unlock();
        return Ok(false);
    }
    // Unlinked while held: a locker that opened it meanwhile sees the file gone and reopens.
    let removed = std::fs::remove_file(&path).is_ok();
    let _ = lock.unlock();
    Ok(removed)
}

/// Opens and exclusively locks an existing lock file without waiting: `None` when it is
/// missing or held.
#[cfg(unix)]
fn try_lock_now(path: &Path) -> Result<Option<std::fs::File>> {
    use std::os::unix::fs::OpenOptionsExt;
    let lock = match std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(lock) => lock,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(RECOVERY_ERROR.into()),
    };
    match lock.try_lock() {
        Ok(()) => Ok(Some(lock)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(_)) => Err(RECOVERY_ERROR.into()),
    }
}

/// Whether the checkout path the lock records ([`super::transaction::record_lock_checkout`])
/// still resolves to the checkout identity `key`. A lock without a record (written before
/// records existed) resolves to nothing.
#[cfg(unix)]
fn records_live_checkout(mut lock: &std::fs::File, key: &str) -> bool {
    use std::io::{Seek, SeekFrom};
    use std::os::unix::ffi::OsStrExt;
    let mut record = Vec::new();
    if lock.seek(SeekFrom::Start(0)).is_err()
        || (&mut lock)
            .take(MAX_LOCK_RECORD + 1)
            .read_to_end(&mut record)
            .is_err()
        || record.is_empty()
        || record.len() as u64 > MAX_LOCK_RECORD
    {
        return false;
    }
    let root = Path::new(std::ffi::OsStr::from_bytes(&record));
    root.is_absolute() && checkout_lock_key(root).as_deref() == Some(key)
}
