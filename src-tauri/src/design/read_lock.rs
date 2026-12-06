//! The one rule for design reads and pending transaction journals.
//!
//! **A shared checkout hold never settles a design transaction.** Settling replays or rolls
//! back the journal, writing files that other readers holding the same shared lock could be
//! reading, and two readers upgrading the recovery lock at once would queue on each other.
//! So every design read runs through [`with_design_read_lock`]: it takes the shared hold,
//! checks for a pending journal under that same hold (no writer can start a transaction
//! while it is held, and a journal left by a crashed process is already on disk), and when
//! one is pending drops the shared hold and runs the read once under the exclusive checkout
//! lock instead, which settles the journal first ([`super::fs::open_design_dir_read`]).
//! A read under a raw shared hold that still finds a journal is refused with
//! [`SHARED_HOLD_PENDING_JOURNAL`] rather than upgrading (see
//! [`super::checkout_recovery::recover_design_snapshot`]).
use crate::checkout::{in_checkout, with_checkout_lock, StoredCheckout};
use std::path::Path;
use super::Result;
use super::checkout_recovery::shared_hold_must_settle;
use super::fs::DesignDir;

/// Refusal for a design read under a raw shared checkout hold that finds a pending
/// transaction journal: a shared hold never settles one. Design's own reads never see it,
/// since [`with_design_read_lock`] reroutes them to the exclusive lock first.
pub(crate) const SHARED_HOLD_PENDING_JOURNAL: &str =
    "A design change is still being settled; try again.";

/// Runs the design read `action` under the shared checkout lock, or, when a transaction
/// journal is pending, under the exclusive lock, which settles it first. `action` runs
/// exactly once. Inside an exclusive hold (a read nested in a write) it simply runs there.
pub(crate) fn with_design_read_lock<T>(
    root: &Path,
    action: impl FnOnce() -> Result<T>,
) -> Result<T> {
    with_design_read_lock_on_acquired(root, || {}, action)
}

impl StoredCheckout {
    /// Resolves a stored route for a design read, then calls `acquired` as soon as the
    /// in-process checkout lock is held, before waiting for the cross-process lock.
    pub(crate) fn with_design_read<T>(
        &self,
        check_root: impl FnOnce(&Path) -> Result<()>,
        acquired: impl FnOnce(),
        action: impl FnOnce(&Path) -> Result<T>,
    ) -> Result<T> {
        self.with_resolved(|root| {
            check_root(root)?;
            with_design_read_lock_on_acquired(root, acquired, || action(root))
        })
    }
}

fn with_design_read_lock_on_acquired<T>(
    root: &Path,
    acquired: impl FnOnce(),
    action: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let mut action = Some(action);
    let shared = crate::checkout::with_checkout_read_lock_on_acquired(root, acquired, || {
        if shared_hold_must_settle(root)? {
            return Ok(None);
        }
        let action = action.take().ok_or("Design read ran twice.")?;
        action().map(Some)
    })?;
    match (shared, action) {
        (Some(result), _) => Ok(result),
        (None, Some(action)) => with_checkout_lock(root, action),
        (None, None) => Err("Design read ran twice.".into()),
    }
}

#[cfg(test)]
#[test]
fn remote_read_admission_is_committed_before_a_damaged_journal_is_read() {
    use std::{cell::Cell, fs};

    super::register_checkout_recovery();
    let root = std::env::temp_dir().join(format!("pandacode-read-lock-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).unwrap();
    let root = root.canonicalize().unwrap();
    super::write(&root, "home", "<h1>Home</h1>").unwrap();
    let journal = in_checkout(&root, |checkout| {
        DesignDir::open_in(checkout, false)?.unwrap().recovery_path()
    }).unwrap();
    fs::write(&journal, b"{").unwrap();
    let acquired = Cell::new(false);
    let result = with_design_read_lock_on_acquired(
        &root,
        || acquired.set(true),
        || -> Result<()> { panic!("read payload ran with a damaged journal") },
    );
    fs::remove_file(journal).unwrap();
    fs::remove_dir_all(root).unwrap();
    assert_eq!(result.unwrap_err(), super::transaction::RECOVERY_ERROR);
    assert!(acquired.get());
}

#[cfg(test)]
#[test]
fn remote_read_admission_is_committed_when_the_recovery_lock_times_out() {
    use std::{cell::Cell, fs};

    super::register_checkout_recovery();
    let root = std::env::temp_dir().join(format!("pandacode-read-lock-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).unwrap();
    let root = root.canonicalize().unwrap();
    super::write(&root, "home", "<h1>Home</h1>").unwrap();
    let lock_path = in_checkout(&root, |checkout| {
        DesignDir::open_in(checkout, false)?.unwrap().recovery_lock_path()
    }).unwrap();
    let external_hold = fs::OpenOptions::new().read(true).write(true).open(lock_path).unwrap();
    external_hold.try_lock().unwrap();
    let _short_wait = super::transaction::short_recovery_lock_wait();
    let acquired = Cell::new(false);
    let result = with_design_read_lock_on_acquired(
        &root,
        || acquired.set(true),
        || -> Result<()> { panic!("read payload ran while the recovery lock was held") },
    );
    drop(external_hold);
    fs::remove_dir_all(root).unwrap();
    assert_eq!(result.unwrap_err(), super::transaction::RECOVERY_BUSY_ERROR);
    assert!(acquired.get());
}

/// Whether the design folder holds a pending transaction journal, read without settling it.
pub(crate) fn design_journal_pending(root: &Path) -> Result<bool> {
    let dir = in_checkout(root, |checkout| DesignDir::open_in(checkout, false))?;
    match dir {
        Some(dir) => Ok(dir.pending_transaction()?.is_some()),
        None => Ok(false),
    }
}
