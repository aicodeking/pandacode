//! A bounded in-process cache of artboard revisions, so listing settled boards costs one
//! `fstatat` each instead of a full read and hash under the checkout lock.
//!
//! Revisions hash the content with the file's identity, mtime and length. Entries are
//! keyed by [`FileKey`] (device, inode, length, mtime, ctime) and follow Git's racy-clean
//! rule: a revision is stored and served only while both the file's mtime and its ctime
//! are more than [`RACY_WINDOW`] in the past (a backdated mtime alone is not enough). A board written within the window (or rewritten in the
//! same timestamp tick) is always read and hashed again, so a cached revision never hides
//! a change; any later write gives the file a new inode, mtime or ctime, hence a new key.
//!
//! The cache runs on Unix only. Windows listings read and hash each board.
use crate::checkout::FileKey;
use std::sync::{LazyLock, Mutex};
use super::fs::DesignStat;
use std::{
    collections::VecDeque,
    time::{Duration, SystemTime},
};

/// Most revisions kept: several checkouts' worth of boards ([`MAX_ARTBOARDS`] each).
const CAPACITY: usize = 512;
/// How settled a file's mtime and ctime must be before its revision is cached (FAT rounds mtimes to
/// two seconds).
const RACY_WINDOW: Duration = Duration::from_secs(2);

/// Whether keys capture every change (unix: inode, mtime and ctime); see the module notes.
const CACHE_ENABLED: bool = cfg!(unix);

static REVISIONS: LazyLock<Mutex<VecDeque<(FileKey, u64)>>> = LazyLock::new(Default::default);

#[cfg(test)]
thread_local! {
    /// Cache hits on this thread, for tests.
    pub(super) static HITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whether both the mtime and the ctime of `key` are older than the racy window, so no
/// write can share either timestamp. The ctime counts too: an in-place edit that backdates
/// the mtime (or lands on a filesystem with a coarse ctime) still moves the ctime to now.
pub(super) fn settled(key: &FileKey) -> bool {
    settled_at(key, SystemTime::now())
}

/// [`settled`] as of `now`.
pub(super) fn settled_at(key: &FileKey, now: SystemTime) -> bool {
    let Some(cutoff) = now.checked_sub(RACY_WINDOW) else {
        return false;
    };
    let Ok(cutoff) = cutoff.duration_since(SystemTime::UNIX_EPOCH) else {
        return false;
    };
    let cutoff = (cutoff.as_secs() as i128, i64::from(cutoff.subsec_nanos()));
    let before = |(secs, nanos): (i64, i64)| (i128::from(secs), nanos) < cutoff;
    before(key.mtime) && before(key.ctime)
}

/// The cached revision of the file `stat` describes, when it is settled and was hashed
/// under the same key. A poisoned lock only costs a cache miss: the caller reads the file.
pub(super) fn cached_revision(stat: &DesignStat) -> Option<u64> {
    if !CACHE_ENABLED {
        return None;
    }
    let key = stat.key?;
    if !settled(&key) {
        return None;
    }
    let cache = REVISIONS.lock().ok()?;
    let found = cache
        .iter()
        .rev()
        .find(|(cached, _)| *cached == key)
        .map(|(_, revision)| *revision);
    #[cfg(test)]
    if found.is_some() {
        HITS.with(|hits| hits.set(hits.get() + 1));
    }
    found
}

/// Records `revision` for the checked key of the file just read. Unsettled files are skipped.
pub(super) fn remember_revision(key: Option<FileKey>, revision: u64) {
    if !CACHE_ENABLED {
        return;
    }
    let Some(key) = key else {
        return;
    };
    if !settled(&key) {
        return;
    }
    // A poisoned lock skips caching; the revision returned to the caller is unaffected.
    let Ok(mut cache) = REVISIONS.lock() else {
        return;
    };
    cache.retain(|(cached, _)| *cached != key);
    cache.push_back((key, revision));
    while cache.len() > CAPACITY {
        cache.pop_front();
    }
}
