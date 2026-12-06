//! The one place a higher layer (Design) plugs recovery state into every checkout lock.
//!
//! The checkout layer knows nothing about Design. Design registers a [`RecoveryHook`] once
//! at startup ([`crate::design::register_checkout_recovery`], called from `setup_common`,
//! which the desktop app and the headless host share, and from the test helpers that need
//! it). Each checkout lock then asks the hook for a recovery state to hold for its scope,
//! so a pending design transaction settles before Git or anything else changes the
//! checkout. With no hook registered, checkout locks work exactly the same minus that
//! settling: nothing is opened, pinned or verified.
use super::{CheckoutDir, Result};
use std::{any::Any, path::Path, rc::Rc, sync::OnceLock};

/// Recovery state a checkout lock holds for its whole scope.
pub(crate) trait CheckoutRecovery: Any {
    /// The hold is shared (plain reads run alongside): writes under it must be refused.
    fn mark_shared(&self);
    /// The hold covers a read snapshot: [`Self::verify_snapshot`] then checks that no
    /// recovery state appeared meanwhile.
    fn mark_snapshot(&self);
    /// Run after the locked action; an error replaces the action's result.
    fn verify_snapshot(&self) -> Result<()>;
    /// For the registering layer to recover its concrete type from a pin.
    fn into_any(self: Rc<Self>) -> Rc<dyn Any>;
}

/// The functions a recovery layer registers.
#[derive(Clone, Copy)]
pub(crate) struct RecoveryHook {
    /// Opens the recovery state for a checkout lock on `checkout`: `(checkout, create,
    /// exclusive)`. It must drop `checkout` before waiting on anything, so a Windows
    /// directory pin never blocks Git while it waits.
    pub(crate) open: fn(CheckoutDir, bool, bool) -> Result<Rc<dyn CheckoutRecovery>>,
    /// Settles anything pending at `root`, then runs the action.
    pub(crate) settle: fn(&Path, &mut dyn FnMut() -> Result<()>) -> Result<()>,
}

static HOOK: OnceLock<RecoveryHook> = OnceLock::new();

/// Registers the recovery hook. The first registration wins; later calls (tests, a second
/// startup path) are no-ops, so registering is idempotent.
pub(crate) fn register_recovery_hook(hook: RecoveryHook) {
    let _ = HOOK.set(hook);
}

/// The recovery state for a checkout lock, or `None` (and `checkout` dropped) without a hook.
pub(super) fn open_recovery(
    checkout: CheckoutDir,
    create: bool,
    exclusive: bool,
) -> Result<Option<Rc<dyn CheckoutRecovery>>> {
    match HOOK.get() {
        Some(hook) => (hook.open)(checkout, create, exclusive).map(Some),
        None => Ok(None),
    }
}

/// Settles pending recovery state at `root` through the hook, then runs `action`.
pub(super) fn settle_recovery(root: &Path, mut action: impl FnMut() -> Result<()>) -> Result<()> {
    match HOOK.get() {
        Some(hook) => (hook.settle)(root, &mut action),
        None => action(),
    }
}
