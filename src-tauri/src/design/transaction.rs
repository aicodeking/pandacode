//! Recovery state belongs to PandaCode, outside the checkout it will modify.
use crate::checkout::FileKey;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use super::Result;
use super::file_io::checked_read_metadata;
use super::fs::DesignDir;
#[cfg(test)]
use std::path::PathBuf;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    time::SystemTime,
};

pub(super) const RECOVERY_ERROR: &str = "Could not access local design recovery state.";
pub(super) const RECOVERY_BUSY_ERROR: &str =
    "Design board state is busy in another process; try again.";
/// Refusal when no private local folder can hold design recovery state at all.
pub(super) const RECOVERY_UNAVAILABLE: &str = "Could not access local design recovery state. No private local folder is available for it; check that your home folder is local and owned by you.";
/// How long a recovery lock held by another process is waited for.
pub(super) const RECOVERY_LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(10);
const RECOVERY_LOCK_RETRY_BASE_MS: u64 = 2;
const RECOVERY_LOCK_RETRY_MAX_MS: u64 = 250;

/// Exponential backoff between attempts to take a busy recovery lock: 2 ms doubling up to
/// 250 ms, so a short hold is noticed quickly and a long one costs few wakeups.
pub(super) fn recovery_lock_retry_delay(attempt: usize) -> std::time::Duration {
    let ms = RECOVERY_LOCK_RETRY_BASE_MS
        .saturating_mul(1 << attempt.min(16))
        .min(RECOVERY_LOCK_RETRY_MAX_MS);
    std::time::Duration::from_millis(ms)
}

#[cfg(test)]
thread_local! {
    /// Tests shorten [`RECOVERY_LOCK_WAIT`] so a held lock fails fast.
    pub(super) static TEST_RECOVERY_LOCK_WAIT: std::cell::Cell<Option<std::time::Duration>> =
        const { std::cell::Cell::new(None) };
}

/// Shortens [`RECOVERY_LOCK_WAIT`] on this thread until the guard drops.
#[cfg(test)]
pub(super) fn short_recovery_lock_wait() -> impl Drop {
    struct Restore;
    impl Drop for Restore {
        fn drop(&mut self) {
            TEST_RECOVERY_LOCK_WAIT.set(None);
        }
    }
    TEST_RECOVERY_LOCK_WAIT.set(Some(std::time::Duration::from_millis(50)));
    Restore
}

fn recovery_lock_wait() -> std::time::Duration {
    #[cfg(test)]
    if let Some(wait) = TEST_RECOVERY_LOCK_WAIT.get() {
        return wait;
    }
    RECOVERY_LOCK_WAIT
}
const BOARD_CHANGED: &str = "Artboard changed. Reload before deleting.";
// A damaged system file can be larger than the normal document limit and still be
// repaired with rollback. Bound the total memory and disk spent on any journal.
const MAX_BACKUP: u64 = 8 * 1024 * 1024;
const MAX_JOURNAL: u64 = 3 * MAX_BACKUP * 2 + 4096;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct DesignTransaction {
    checkout: String,
    #[serde(default)]
    design_dir: String,
    checkout_token: String,
    delete: Option<DeleteBoard>,
    files: Vec<TransactionFile>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    displaced: BTreeMap<String, DisplacedFile>,
}

impl DesignTransaction {
    fn target_index(&self, name: &str, bytes: &[u8]) -> Option<usize> {
        let index = self.files.iter().position(|file| file.name == name)?;
        let planned = self.files[index].planned_digest?;
        (planned == <[u8; 32]>::from(Sha256::digest(bytes))).then_some(index)
    }

    fn target(&self, name: &str, bytes: &[u8]) -> Option<&TransactionFile> {
        self.target_index(name, bytes)
            .map(|index| &self.files[index])
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct DeleteBoard {
    name: String,
    // The planned state of this filename is absence.
    revision: FileKey,
    quarantine: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct TransactionFile {
    name: String,
    original: Option<Backup>,
    #[serde(default)]
    original_revision: Option<RecoveryRevision>,
    #[serde(default)]
    planned_digest: Option<[u8; 32]>,
    original_key: Option<FileKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    // Persisted from the synced stage before its name can be published.
    published_key: Option<FileKey>,
    replacement: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    quarantine: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    keep_quarantine: bool,
}

impl TransactionFile {
    fn matches_publication(&self, live: &LiveRevision) -> bool {
        live.key
            .zip(self.published_key)
            .is_some_and(|(current, staged)| DesignDir::metadata_key_matches(current, staged))
            && matches!(live.revision, RecoveryRevision::Content(hash, _) if Some(hash) == self.planned_digest)
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct DisplacedFile {
    path: String,
    key: FileKey,
}

#[derive(Clone, Copy)]
pub(super) enum QuarantineMode<'a> {
    /// Move the existing file to a private `.quarantine-<uuid>` removed after commit.
    Temporary,
    /// Move the existing file to a durable backup name (e.g. `*.corrupt`) kept after commit.
    KeepBackup(&'a str),
}

pub(super) struct TransactionTarget<'a> {
    pub(super) name: &'a str,
    pub(super) planned: &'a [u8],
    pub(super) quarantine: Option<QuarantineMode<'a>>,
}

impl<'a> TransactionTarget<'a> {
    pub(super) fn replace(name: &'a str, planned: &'a [u8]) -> Self {
        Self {
            name,
            planned,
            quarantine: None,
        }
    }

    pub(super) fn quarantine_replace(name: &'a str, planned: &'a [u8]) -> Self {
        Self {
            name,
            planned,
            quarantine: Some(QuarantineMode::Temporary),
        }
    }

    pub(super) fn move_to_backup(name: &'a str, planned: &'a [u8], backup: &'a str) -> Self {
        Self {
            name,
            planned,
            quarantine: Some(QuarantineMode::KeepBackup(backup)),
        }
    }
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
enum RecoveryRevision {
    Absent,
    Content([u8; 32], SystemTime),
    Metadata(FileKey),
}

#[derive(PartialEq, Eq)]
pub(super) struct LiveRevision {
    revision: RecoveryRevision,
    pub(super) key: Option<FileKey>,
}

impl LiveRevision {
    pub(super) fn absent() -> Self {
        Self {
            revision: RecoveryRevision::Absent,
            key: None,
        }
    }

    pub(super) fn from_read(file: &File, metadata: &fs::Metadata, bytes: &[u8]) -> Result<Self> {
        let modified = metadata.modified().map_err(|error| error.to_string())?;
        Ok(Self {
            revision: RecoveryRevision::Content(Sha256::digest(bytes).into(), modified),
            key: FileKey::of(file, metadata)?,
        })
    }

    pub(super) fn published(file: &File, bytes: &[u8]) -> Result<Self> {
        let metadata = checked_read_metadata(file)?;
        Self::from_read(file, &metadata, bytes)
    }

    fn matches_displaced(&self, displaced: &Self) -> bool {
        let same_file = match (displaced.key, self.key) {
            (Some(current), Some(expected)) => DesignDir::metadata_key_matches(current, expected),
            _ => false,
        };
        same_file
            && match (&self.revision, &displaced.revision) {
                (RecoveryRevision::Metadata(_), RecoveryRevision::Metadata(_)) => true,
                _ => self.revision == displaced.revision,
            }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TargetState {
    Original,
    Quarantined,
    Planned,
}

struct ObservedTarget {
    state: TargetState,
    live: LiveRevision,
}

#[derive(Clone, Serialize, Deserialize)]
struct Backup {
    bytes: String,
    modified: SystemTime,
}

#[cfg(test)]
thread_local! {
    pub(super) static TEST_RECOVERY_DIR: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
    #[cfg(unix)]
    pub(super) static TEST_RECOVERY_TEMP_BASE: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
    #[cfg(unix)]
    pub(super) static TEST_RECOVERY_PRIVATE_BASE: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

mod coordination;
mod journal;
mod lock_files;
mod recovery;
pub(super) use coordination::*;
pub(super) use lock_files::*;
