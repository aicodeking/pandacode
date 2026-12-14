//! The design recovery-state lock each checkout lock holds, and the design transaction
//! recovery that runs under it. The checkout locks themselves live in [`crate::checkout`],
//! which knows nothing about Design: [`register_checkout_recovery`] plugs this lock into
//! them through [`crate::checkout::register_recovery_hook`].
use super::transaction::{
    lock_recovery_state, record_lock_checkout, recovery_lock_path, verify_no_new_recovery_lock,
    RECOVERY_BUSY_ERROR, RECOVERY_ERROR,
};
use crate::checkout::{any_mount, in_checkout, open_checkout_dir, CheckoutDir};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use super::Result;
use super::fs::{design_dir_for_write, DesignDir};
use super::read_lock::{design_journal_pending, SHARED_HOLD_PENDING_JOURNAL};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Registers Design's recovery lock with every checkout lock. Called once at startup from
/// `setup_common` (desktop and headless) and by the test helpers that rely on design
/// recovery under checkout locks; repeated calls are no-ops.
pub(crate) fn register_checkout_recovery() {
    crate::checkout::register_recovery_hook(crate::checkout::RecoveryHook {
        open: open_checkout_recovery,
        settle: settle_checkout_recovery,
    });
}

fn open_checkout_recovery(
    checkout: CheckoutDir,
    create: bool,
    exclusive: bool,
) -> Result<Rc<dyn crate::checkout::CheckoutRecovery>> {
    Ok(Rc::new(CheckoutRecoveryLock::open(checkout, create, exclusive)?))
}

fn settle_checkout_recovery(root: &Path, action: &mut dyn FnMut() -> Result<()>) -> Result<()> {
    with_recovered_design(root, action)
}

/// Design's recovery lock held by the innermost checkout pin of `root`.
pub(crate) fn pinned_recovery_lock(root: &Path) -> Option<Rc<CheckoutRecoveryLock>> {
    crate::checkout::pinned_recovery_state(root)?
        .into_any()
        .downcast()
        .ok()
}

pub(crate) struct CheckoutRecoveryLock {
    root: PathBuf,
    key: String,
    /// `None` when no private local folder can hold recovery state: then no design write
    /// can run either, so nothing needs settling and no lock can appear meanwhile.
    path: Option<PathBuf>,
    file: RefCell<Option<Arc<std::fs::File>>>,
    exclusive: Cell<bool>,
    checked: Cell<bool>,
    snapshot: Cell<bool>,
    /// Pinned by a shared checkout hold ([`crate::checkout::with_checkout_read_lock`]):
    /// design writes are refused under it, since other readers run alongside.
    shared: Cell<bool>,
}

/// Refusal for a design write attempted under a shared checkout hold: a caller bug.
pub(crate) const SHARED_WRITE: &str =
    "Design files cannot be changed during a read; try again.";

/// Refusal when the recovery lock of a checkout is held by another process for longer than
/// [`super::transaction::RECOVERY_LOCK_WAIT`], worded for every checkout operation (Git,
/// terminals, Connect) rather than for Design alone.
pub(crate) const CHECKOUT_BUSY: &str =
    "This checkout is busy in another PandaCode window; try again in a moment.";

impl CheckoutRecoveryLock {
    /// Reserve the checkout before admitting an exclusive operation, including Git on
    /// a checkout that has never had Design files. The first Design writer uses the same
    /// lock and waits for the Git operation to finish. Readers never create a lock file.
    /// When no private local folder is usable, design writes cannot run and Git proceeds.
    pub(crate) fn open(checkout: CheckoutDir, create: bool, exclusive: bool) -> Result<Self> {
        let root = checkout.canonical.clone();
        let key = checkout.physical_key();
        // Waiting must not hold a Windows directory pin that Git needs to remove.
        drop(checkout);
        let path = recovery_lock_path(&root, &key, false).ok();
        let file = match path.as_deref() {
            Some(path) => {
                let create = create && exclusive;
                let path = if create {
                    recovery_lock_path(&root, &key, true).map_err(|_| RECOVERY_ERROR)?
                } else {
                    path.to_owned()
                };
                match lock_recovery_state(&path, create, exclusive) {
                    Err(error) if exclusive => return Err(checkout_lock_error(error)),
                    locked => locked?,
                }
            }
            None => None,
        };
        if let Some(file) = file.as_ref().filter(|_| exclusive) {
            record_lock_checkout(file, &root);
        }
        Ok(Self {
            root,
            key,
            path,
            exclusive: Cell::new(exclusive && file.is_some()),
            file: RefCell::new(file.map(Arc::new)),
            checked: Cell::new(false),
            snapshot: Cell::new(false),
            shared: Cell::new(false),
        })
    }

    #[cfg(test)]
    pub(crate) fn is_exclusive(&self) -> bool {
        self.exclusive.get()
    }

    fn ensure_exclusive(&self) -> Result<Arc<std::fs::File>> {
        if !self.exclusive.get() {
            if let Some(file) = self.file.take() {
                let _ = file.unlock();
            }
            let path = recovery_lock_path(&self.root, &self.key, true)?;
            let file = lock_recovery_state(&path, true, true)?;
            if let Some(file) = &file {
                record_lock_checkout(file, &self.root);
            }
            self.file.replace(file.map(Arc::new));
            self.exclusive.set(true);
        }
        self.file
            .borrow()
            .clone()
            .ok_or_else(|| RECOVERY_ERROR.into())
    }

}

impl crate::checkout::CheckoutRecovery for CheckoutRecoveryLock {
    /// Marks the pinned lock as held by a shared checkout hold (see [`SHARED_WRITE`]).
    fn mark_shared(&self) {
        self.shared.set(true);
    }

    /// Marks the pinned lock as covering a read snapshot, so the result is checked for a
    /// recovery lock created meanwhile.
    fn mark_snapshot(&self) {
        self.snapshot.set(true);
    }

    fn verify_snapshot(&self) -> Result<()> {
        if self.snapshot.get() && self.file.borrow().is_none() {
            // A lock folder that became usable meanwhile is checked at its path now.
            let path = match &self.path {
                Some(path) => Some(path.clone()),
                None => recovery_lock_path(&self.root, &self.key, false).ok(),
            };
            if let Some(path) = path {
                verify_no_new_recovery_lock(&path)?;
            }
        }
        Ok(())
    }

    fn into_any(self: Rc<Self>) -> Rc<dyn std::any::Any> {
        self
    }
}

/// A recovery-lock failure while taking an exclusive checkout lock (Git, worktrees,
/// Connect discards), worded for any checkout operation.
fn checkout_lock_error(error: String) -> String {
    if error == RECOVERY_BUSY_ERROR {
        CHECKOUT_BUSY.into()
    } else {
        error
    }
}

impl Drop for CheckoutRecoveryLock {
    fn drop(&mut self) {
        if let Some(file) = self.file.take() {
            let _ = file.unlock();
        }
    }
}

/// Settles a pending design transaction before a read, under an exclusive checkout hold
/// only. Under a shared hold a pending journal is refused with
/// [`SHARED_HOLD_PENDING_JOURNAL`] and never upgraded or replayed: see
/// [`super::read_lock`], whose [`with_design_read_lock`](super::read_lock::with_design_read_lock)
/// reroutes such a read to the exclusive lock before it gets here.
pub(super) fn recover_design_snapshot(root: &Path, dir: Option<&DesignDir>) -> Result<()> {
    if let Some(lock) = pinned_recovery_lock(root) {
        lock.snapshot.set(true);
        if let Some(dir) = dir.filter(|_| !lock.checked.get()) {
            if dir.pending_transaction()?.is_some() {
                if lock.shared.get() {
                    return Err(SHARED_HOLD_PENDING_JOURNAL.into());
                }
                lock.ensure_exclusive()?;
                dir.recover_transaction()?;
            }
            lock.checked.set(true);
        }
    }
    Ok(())
}

/// Whether a read under the current checkout hold of `root` must move to the exclusive lock
/// first: the hold is shared and a transaction journal is pending. A shared hold that finds
/// none records the check, so reads nested in it skip it (no transaction can begin while
/// any shared hold is held).
pub(super) fn shared_hold_must_settle(root: &Path) -> Result<bool> {
    let Some(lock) = pinned_recovery_lock(root) else {
        return Ok(false);
    };
    if !lock.shared.get() || lock.checked.get() {
        return Ok(false);
    }
    let pending = design_journal_pending(root)?;
    if !pending {
        lock.checked.set(true);
    }
    Ok(pending)
}

pub(super) fn lock_design_write(root: &Path) -> Result<Arc<std::fs::File>> {
    if let Some(lock) = pinned_recovery_lock(root) {
        if lock.shared.get() {
            debug_assert!(false, "a design write ran under a shared checkout hold");
            return Err(SHARED_WRITE.into());
        }
        let file = lock.ensure_exclusive()?;
        lock.checked.set(true);
        return Ok(file);
    }
    in_checkout(root, |checkout| {
        let path = recovery_lock_path(&checkout.canonical, &checkout.physical_key(), true)?;
        let file = lock_recovery_state(&path, true, true)?.ok_or(RECOVERY_ERROR)?;
        record_lock_checkout(&file, &checkout.canonical);
        Ok(Arc::new(file))
    })
}

/// Called under the checkout lock so pending mutations settle before Git changes HEAD.
/// Recovery always needs a local mount. Under [`with_any_mount`] a checkout on a network
/// or FUSE mount has no design transaction to settle (Design never writes there), so Git
/// proceeds without one.
pub(crate) fn with_recovered_design<T>(
    root: &Path,
    action: impl FnOnce() -> Result<T>,
) -> Result<T> {
    if any_mount() && !checkout_on_local_mount(root)? {
        return action();
    }
    // No usable recovery folder means there is no state to settle.
    if pinned_recovery_lock(root).is_some_and(|lock| lock.file.borrow().is_none()) {
        return action();
    }
    let _design =
        crate::tool_images::with_mount_policy(crate::tool_images::MountPolicy::Local, || {
            design_dir_for_write(root, false)
        })?;
    action()
}

/// Whether `root` opens under the local-mount rule; an error when it opens under neither.
fn checkout_on_local_mount(root: &Path) -> Result<bool> {
    use crate::tool_images::{with_mount_policy, MountPolicy};
    if with_mount_policy(MountPolicy::Local, || open_checkout_dir(root)).is_ok() {
        return Ok(true);
    }
    with_mount_policy(MountPolicy::Any, || open_checkout_dir(root)).map(|_| false)
}

