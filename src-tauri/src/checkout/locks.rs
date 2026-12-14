//! The per-checkout lock and directory pinning shared by Design, Search, Git, terminals
//! and Connect, with the recovery state a registered hook ([`super::recovery_hook`]) adds
//! to each one.
use super::*;
use std::sync::PoisonError;

#[cfg(unix)]
pub(crate) type CheckoutKey = (u64, u64);
#[cfg(windows)]
pub(crate) type CheckoutKey = (u32, u32, u32);
#[cfg(not(any(unix, windows)))]
pub(crate) type CheckoutKey = PathBuf;

/// The in-process checkout lock: a reader/writer lock. Exclusive holders (every mutation,
/// including read/modify/write sequences, Git and terminals) serialise; shared holders
/// (plain reads: listings, artboard and system reads, previews, agent reads) run
/// concurrently with each other but never alongside an exclusive holder. A design
/// transaction a shared reader finds pending is settled under the OS recovery lock, which
/// already orders shared readers against that write across threads and processes.
pub(crate) type CheckoutLock = std::sync::RwLock<()>;

/// The checkout locks by physical checkout key.
pub(crate) static CHECKOUT_LOCKS: LazyLock<CheckoutRegistry> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));

thread_local! {
    // The checkout locks this thread holds, with whether each is exclusive, so a nested
    // acquisition of the same checkout re-enters instead of deadlocking on itself (a
    // `RwLock` read can block behind a queued writer even when this thread reads already).
    static HELD_CHECKOUT_LOCKS: std::cell::RefCell<Vec<(CheckoutKey, bool)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Refusal for an exclusive checkout lock requested on a thread that holds only a shared
/// one on the same checkout: upgrading in place could deadlock against another reader.
pub(crate) const CHECKOUT_UPGRADE: &str =
    "A checkout read cannot become a write; take the write lock first.";

enum CheckoutGuard<'a> {
    Shared(#[allow(dead_code)] std::sync::RwLockReadGuard<'a, ()>),
    Exclusive(#[allow(dead_code)] std::sync::RwLockWriteGuard<'a, ()>),
    /// This thread already holds the lock in a sufficient mode.
    Reentered,
}

/// One hold of a checkout lock; releases the lock and its thread record on drop.
pub(super) struct CheckoutHold<'a> {
    guard: CheckoutGuard<'a>,
}

impl CheckoutHold<'_> {
    /// Whether this thread already held the lock, so the outer hold's pin and design
    /// recovery lock still cover the caller (a second recovery lock on the same file would
    /// wait on the first).
    fn reentered(&self) -> bool {
        matches!(self.guard, CheckoutGuard::Reentered)
    }
}

impl Drop for CheckoutHold<'_> {
    fn drop(&mut self) {
        if !matches!(self.guard, CheckoutGuard::Reentered) {
            HELD_CHECKOUT_LOCKS.with_borrow_mut(|held| held.pop());
        }
    }
}

/// Takes `lock` (the lock of checkout `key`) shared or `exclusive`, re-entering when this
/// thread already holds it in a sufficient mode. The caller records [`Rank::Checkout`]
/// with the lock-order tracker before calling, since this may block.
pub(super) fn hold_checkout_lock<'a>(
    lock: &'a CheckoutLock,
    key: &CheckoutKey,
    exclusive: bool,
) -> Result<CheckoutHold<'a>> {
    let held = HELD_CHECKOUT_LOCKS.with_borrow(|held| {
        held.iter()
            .filter(|(held, _)| held == key)
            .map(|(_, exclusive)| *exclusive)
            .reduce(|a, b| a || b)
    });
    match held {
        Some(true) => {
            return Ok(CheckoutHold {
                guard: CheckoutGuard::Reentered,
            })
        }
        Some(false) if !exclusive => {
            return Ok(CheckoutHold {
                guard: CheckoutGuard::Reentered,
            })
        }
        Some(false) => return Err(CHECKOUT_UPGRADE.into()),
        None => {}
    }
    // The lock guards no data (`()`), so a holder that panicked leaves nothing torn behind:
    // recover a poisoned lock (as `task_mode_gate` does) instead of failing every later
    // Design, Git, Search and terminal call on this checkout until restart.
    let guard = if exclusive {
        CheckoutGuard::Exclusive(lock.write().unwrap_or_else(PoisonError::into_inner))
    } else {
        CheckoutGuard::Shared(lock.read().unwrap_or_else(PoisonError::into_inner))
    };
    HELD_CHECKOUT_LOCKS.with_borrow_mut(|held| held.push((key.to_owned(), exclusive)));
    Ok(CheckoutHold { guard })
}

thread_local! {
    // Older synchronous callers pass paths into the unlocked helpers while holding
    // this lock. Keep their checkout descriptor scoped to the callback.
    static PINNED_CHECKOUTS: std::cell::RefCell<Vec<Rc<PinnedCheckout>>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// The innermost pin that names the directory at `root` by a spelling it was pinned
/// under: the caller's `root`, or the canonical path Design opens it as
/// ([`CheckoutDir::canonical_path`], `DesignDir::checkout_root`).
fn pinned_by_spelling(root: &Path) -> Option<Rc<PinnedCheckout>> {
    PINNED_CHECKOUTS.with_borrow(|stack| {
        stack
            .iter()
            .rev()
            .find(|entry| entry.root == root || entry.dir.canonical_path() == root)
            .cloned()
    })
}

/// The innermost pin of the physical checkout `key`. The same directory under another
/// spelling (macOS `/tmp` for `/private/tmp`, a Windows drive path for its verbatim form)
/// is the same checkout, so it shares the pin: its open directory and recovery state.
fn pinned_by_key(key: &CheckoutKey) -> Option<Rc<PinnedCheckout>> {
    PINNED_CHECKOUTS.with_borrow(|stack| {
        stack
            .iter()
            .rev()
            .find(|entry| entry.key == *key)
            .cloned()
    })
}

pub(crate) fn in_checkout<T>(
    root: &Path,
    action: impl FnOnce(&CheckoutDir) -> Result<T>,
) -> Result<T> {
    let checkout = match pinned_by_spelling(root) {
        Some(entry) => entry.dir.clone(),
        None => {
            let opened = Rc::new(open_checkout_dir(root)?);
            match pinned_by_key(&checkout_key(&opened)) {
                Some(entry) => entry.dir.clone(),
                None => opened,
            }
        }
    };
    check_verified_worktree(root, &checkout)?;
    action(&checkout)
}

/// The recovery state the innermost pin of `root` holds: `None` when `root` is not pinned
/// or no recovery hook is registered. A pin matches by spelling or by the physical key of
/// the directory opened at `root` ([`pinned_by_key`]); with nothing pinned, nothing is opened.
pub(crate) fn pinned_recovery_state(root: &Path) -> Option<Rc<dyn CheckoutRecovery>> {
    if let Some(entry) = pinned_by_spelling(root) {
        return entry.recovery.clone();
    }
    if PINNED_CHECKOUTS.with_borrow(Vec::is_empty) {
        return None;
    }
    let key = checkout_key(&open_checkout_dir(root).ok()?);
    pinned_by_key(&key).and_then(|entry| entry.recovery.clone())
}

/// Use the pinned checkout when called under its lock, or open it without following links.
#[cfg(test)]
pub(crate) fn checkout_identity(root: &Path) -> Result<CheckoutIdentity> {
    in_checkout(root, |checkout| Ok(checkout.identity()))
}

/// Open the stored path without following links. A missing component has no checkout identity.
pub(crate) fn checkout_identity_if_present(root: &Path) -> Result<Option<CheckoutIdentity>> {
    Ok(open_checkout_dir_if_present(root)?.map(|checkout| checkout.identity()))
}

pub(crate) fn checkout_token(root: &Path) -> Result<String> {
    in_checkout(root, |checkout| Ok(checkout.token()))
}

/// Check the current path on disk even if the checkout lock already pins an open directory.
pub(crate) fn recheck_live_checkout(root: &Path, expected: &str) -> Result<()> {
    let live = open_checkout_dir(root).map_err(|_| CHECKOUT_CHANGED)?;
    check_verified_worktree(root, &live)?;
    (live.token() == expected)
        .then_some(())
        .ok_or_else(|| CHECKOUT_CHANGED.into())
}

/// The identity and token of one opened checkout, so a check of the identity and the token
/// that later pins it can never name two different directories.
pub(crate) fn checkout_identity_and_token(root: &Path) -> Result<(CheckoutIdentity, String)> {
    in_checkout(root, |checkout| Ok((checkout.identity(), checkout.token())))
}

/// A checkout [`with_verified_worktree`] admitted: the worktree whose Git registration
/// points back at `project`, as of `token`.
struct VerifiedWorktree {
    /// The spelling the caller gave.
    root: PathBuf,
    /// The physical key of the directory ([`checkout_key`]), so another spelling of the
    /// same checkout (the canonical path Design pins by, see [`in_checkout`]) is verified
    /// as well. `None` only when the directory could not be opened once more.
    key: Option<CheckoutKey>,
    project: PathBuf,
    token: String,
}

thread_local! {
    static VERIFIED_WORKTREES: std::cell::RefCell<Vec<VerifiedWorktree>> = const {
        std::cell::RefCell::new(Vec::new())
    };
}

pub(crate) fn with_verified_worktree<T>(
    root: &Path,
    project: &Path,
    token: String,
    action: impl FnOnce(&Path) -> Result<T>,
) -> Result<T> {
    struct PopWorktree;
    impl Drop for PopWorktree {
        fn drop(&mut self) {
            VERIFIED_WORKTREES.with_borrow_mut(|entries| entries.pop());
        }
    }
    // The caller has just opened this directory to read the token; the handle from this
    // second open is dropped at once (nothing waits while it is held).
    let key = open_checkout_dir(root)
        .ok()
        .map(|checkout| checkout_key(&checkout));
    VERIFIED_WORKTREES.with_borrow_mut(|entries| {
        entries.push(VerifiedWorktree {
            root: root.to_owned(),
            key,
            project: project.to_owned(),
            token,
        })
    });
    let _scope = PopWorktree;
    action(root)
}

/// Whether `checkout`, opened at `root`, is still the worktree [`with_verified_worktree`]
/// admitted for that directory. The entry matches by the spelling it was given or by its
/// physical key, so `root` spelled another way is checked too.
pub(super) fn check_verified_worktree(root: &Path, checkout: &CheckoutDir) -> Result<()> {
    let key = checkout_key(checkout);
    VERIFIED_WORKTREES.with_borrow(|entries| {
        if let Some(entry) = entries
            .iter()
            .rev()
            .find(|entry| entry.root == root || entry.key.as_ref() == Some(&key))
        {
            if checkout
                .verified_worktree_token(&entry.project)
                .as_ref()
                != Some(&entry.token)
            {
                return Err(CHECKOUT_CHANGED.to_owned());
            }
        }
        Ok(())
    })
}

/// Runs `action` holding the checkout lock exclusively, with the recovery state lazy (a
/// design write inside takes Design's recovery lock).
pub(crate) fn with_checkout_lock<T>(root: &Path, action: impl FnOnce() -> Result<T>) -> Result<T> {
    with_checkout_lock_mode(root, None, false, false, || {}, action)
}

/// Runs `action` holding the checkout lock shared: for plain reads only (a design write
/// under it is refused by the recovery hook), so concurrent reads of one checkout never queue
/// behind each other, while any exclusive holder still waits for them and they for it.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn with_checkout_read_lock<T>(
    root: &Path,
    action: impl FnOnce() -> Result<T>,
) -> Result<T> {
    with_checkout_read_lock_on_acquired(root, || {}, action)
}

/// Calls `acquired` under the in-process read lock, before any cross-process recovery wait.
pub(crate) fn with_checkout_read_lock_on_acquired<T>(
    root: &Path,
    acquired: impl FnOnce(),
    action: impl FnOnce() -> Result<T>,
) -> Result<T> {
    with_checkout_lock_mode(root, None, false, true, acquired, action)
}

pub(crate) fn with_checkout_write_lock<T>(
    root: &Path,
    action: impl FnOnce() -> Result<T>,
) -> Result<T> {
    with_checkout_lock_mode(root, None, true, false, || {}, action)
}

/// Validates an expected checkout while opening a read snapshot without creating a lock.
/// The hold is shared, like [`with_checkout_read_lock`].
pub(crate) fn with_expected_checkout_read_lock<T>(
    root: &Path,
    expected_checkout: Option<&str>,
    action: impl FnOnce() -> Result<T>,
) -> Result<T> {
    with_checkout_lock_mode(root, expected_checkout, false, true, || {}, action)
}

/// Runs `action` under the checkout's design lock, refusing first when `expected_checkout`
/// (a [`checkout_token`]) no longer names the checkout at `root`.
pub(crate) fn with_expected_checkout_lock<T>(
    root: &Path,
    expected_checkout: Option<&str>,
    action: impl FnOnce() -> Result<T>,
) -> Result<T> {
    with_checkout_lock_mode(root, expected_checkout, true, false, || {}, action)
}

/// `exclusive` takes the recovery state exclusively up front (Git, worktrees);
/// `shared` holds the in-process checkout lock shared instead of exclusively.
pub(super) fn with_checkout_lock_mode<T>(
    root: &Path,
    expected_checkout: Option<&str>,
    exclusive: bool,
    shared: bool,
    acquired: impl FnOnce(),
    action: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let checkout = open_checkout_dir(root).map_err(|error| {
        if expected_checkout.is_some() {
            CHECKOUT_CHANGED.into()
        } else {
            error
        }
    })?;
    let key = checkout_key(&checkout);
    drop(checkout);
    let lock = checkout_lock(&key)?;
    let _order = lock_order::acquire(Rank::Checkout);
    let guard = hold_checkout_lock(&lock, &key, !shared || exclusive)?;
    acquired();
    if guard.reentered() {
        // An exclusive request on a thread holding only a shared lock never gets here:
        // `hold_checkout_lock` refuses it with `CHECKOUT_UPGRADE`, so nothing that asked
        // for the write lock ever runs under the read lock.
        if let Some(expected) = expected_checkout {
            recheck_live_checkout(root, expected)?;
        }
        // The hold was taken under another spelling of this checkout (say the canonical
        // path Design opens it as): pin this spelling on the held directory and recovery
        // state too, so lookups under it hit a pin instead of opening the directory again.
        let _spelling = pin_spelling(root, &key);
        return action();
    }
    let recovery = open_recovery(reopen_locked_checkout(root, &key)?, exclusive, exclusive)?;
    let checkout = reopen_locked_checkout(root, &key)?;
    if let Some(expected) = expected_checkout {
        if checkout.token() != expected {
            return Err(CHECKOUT_CHANGED.into());
        }
        recheck_live_checkout(root, expected)?;
    }
    check_verified_worktree(root, &checkout)?;
    if let Some(recovery) = recovery.as_ref() {
        if shared && !exclusive {
            recovery.mark_shared();
        }
        if expected_checkout.is_some() && !exclusive {
            recovery.mark_snapshot();
        }
    }
    let _checkout = pin_checkout(root, checkout, recovery.clone());
    let result = action();
    if let Some(recovery) = recovery {
        recovery.verify_snapshot()?;
    }
    result
}

pub(crate) fn with_two_checkout_locks<T>(
    first: &Path,
    second: &Path,
    action: impl FnOnce() -> Result<T>,
) -> Result<T> {
    with_two_pinned_checkouts(first, second, false, |_second| action())
}

pub(super) fn with_two_pinned_checkouts<T>(
    first: &Path,
    second: &Path,
    require_distinct: bool,
    action: impl FnOnce(ScopedCheckout) -> Result<T>,
) -> Result<T> {
    let first_key = checkout_key(&open_checkout_dir(first)?);
    let second_key = checkout_key(&open_checkout_dir(second)?);
    if require_distinct && first_key == second_key {
        return Err("The main checkout cannot be removed.".into());
    }
    let (low, high) = if first_key <= second_key {
        (&first_key, &second_key)
    } else {
        (&second_key, &first_key)
    };
    let low_lock = checkout_lock(low)?;
    let high_lock = (low != high).then(|| checkout_lock(high)).transpose()?;
    let _order = lock_order::acquire(Rank::Checkout);
    let _low = hold_checkout_lock(&low_lock, low, true)?;
    let _high = high_lock
        .as_ref()
        .map(|lock| hold_checkout_lock(lock, high, true))
        .transpose()?;
    let (low_root, high_root) = if first_key <= second_key {
        (first, second)
    } else {
        (second, first)
    };
    let low_recovery = open_recovery(reopen_locked_checkout(low_root, low)?, true, true)?;
    let high_recovery = if low == high {
        low_recovery.clone()
    } else {
        open_recovery(reopen_locked_checkout(high_root, high)?, true, true)?
    };
    let (first_recovery, second_recovery) = if first_key <= second_key {
        (low_recovery, high_recovery)
    } else {
        (high_recovery, low_recovery)
    };
    let _first = pin_checkout(
        first,
        reopen_locked_checkout(first, &first_key)?,
        first_recovery,
    );
    let second_pin = pin_checkout(
        second,
        reopen_locked_checkout(second, &second_key)?,
        second_recovery.clone(),
    );
    // Keep both OS locks until the callback returns, even if it releases the second pin.
    let result = action(second_pin);
    drop(second_recovery);
    result
}

/// Keep both checkout locks and directory pins through handle-bound removal.
pub(crate) fn with_checkout_removal_lock<T, V>(
    main: &Path,
    root: &Path,
    validate: impl FnOnce(bool) -> Result<V>,
    action: impl FnOnce(bool, V) -> Result<T>,
) -> Result<T> {
    #[cfg(windows)]
    struct RemovalScope;
    #[cfg(windows)]
    impl Drop for RemovalScope {
        fn drop(&mut self) {
            REMOVAL_ROOTS.with_borrow_mut(|roots| roots.pop());
        }
    }
    #[cfg(windows)]
    REMOVAL_ROOTS.with_borrow_mut(|roots| roots.push(root.to_owned()));
    #[cfg(windows)]
    let _scope = RemovalScope;
    if open_checkout_dir_if_present(root)?.is_none() {
        return with_expected_checkout_lock(main, None, || {
            let validated = validate(false)?;
            if open_checkout_dir_if_present(root)?.is_some() {
                return Err(CHECKOUT_CHANGED.into());
            }
            action(false, validated)
        });
    }
    with_two_pinned_checkouts(main, root, true, |checkout| {
        let token = checkout_token(root)?;
        let validated = validate(true)?;
        settle_recovery(root, || recheck_live_checkout(root, &token))?;
        // Unix permits removal through another handle while our pin is live.
        let _checkout = checkout;
        action(true, validated)
    })
}

pub(crate) fn checkout_key(checkout: &CheckoutDir) -> CheckoutKey {
    #[cfg(unix)]
    {
        checkout.identity
    }
    #[cfg(windows)]
    {
        checkout.pin.identity
    }
    #[cfg(not(any(unix, windows)))]
    {
        checkout.canonical.clone()
    }
}

// Derive the physical key before waiting, then reopen under the lock. A waiting
// caller must not hold a Windows directory handle that denies Git delete sharing.
pub(super) fn reopen_locked_checkout(root: &Path, key: &CheckoutKey) -> Result<CheckoutDir> {
    let checkout = open_checkout_dir(root).map_err(|_| CHECKOUT_CHANGED)?;
    if checkout_key(&checkout) != *key {
        return Err(CHECKOUT_CHANGED.into());
    }
    Ok(checkout)
}

pub(super) fn checkout_lock(key: &CheckoutKey) -> Result<Arc<CheckoutLock>> {
    Ok(checkout_lock_in(&CHECKOUT_LOCKS, key))
}

type CheckoutRegistry = Mutex<BTreeMap<CheckoutKey, Weak<CheckoutLock>>>;

/// The lock for `key` in `registry`, created on first use.
fn checkout_lock_in(registry: &CheckoutRegistry, key: &CheckoutKey) -> Arc<CheckoutLock> {
    // Every update below leaves the registry consistent (a stale `Weak` is pruned on the
    // next call), so a panic while it was held is recovered rather than fatal.
    let mut locks = registry.lock().unwrap_or_else(PoisonError::into_inner);
    locks.retain(|_, lock| lock.strong_count() > 0);
    match locks.get(key).and_then(Weak::upgrade) {
        Some(lock) => lock,
        None => {
            let lock = Arc::new(CheckoutLock::new(()));
            locks.insert(key.to_owned(), Arc::downgrade(&lock));
            lock
        }
    }
}

pub(super) struct PinnedCheckout {
    /// The spelling the lock was taken under.
    root: PathBuf,
    /// The physical key of the pinned directory ([`checkout_key`]): another spelling of
    /// it (`root`, or the canonical path) names this same pin.
    key: CheckoutKey,
    dir: Rc<CheckoutDir>,
    recovery: Option<Rc<dyn CheckoutRecovery>>,
}

pub(super) struct ScopedCheckout;

impl Drop for ScopedCheckout {
    fn drop(&mut self) {
        PINNED_CHECKOUTS.with(|stack| stack.borrow_mut().pop());
    }
}

pub(super) fn pin_checkout(
    root: &Path,
    checkout: CheckoutDir,
    recovery: Option<Rc<dyn CheckoutRecovery>>,
) -> ScopedCheckout {
    let key = checkout_key(&checkout);
    PINNED_CHECKOUTS.with_borrow_mut(|stack| {
        stack.push(Rc::new(PinnedCheckout {
            root: root.to_owned(),
            key,
            dir: Rc::new(checkout),
            recovery,
        }))
    });
    ScopedCheckout
}

/// Pins `root` on the innermost pin of the held checkout `key` when that pin was taken
/// under another spelling of the same directory, sharing its open directory and recovery
/// state. `None` when the pin already names `root`, or no pin covers the hold.
fn pin_spelling(root: &Path, key: &CheckoutKey) -> Option<ScopedCheckout> {
    let held = pinned_by_key(key)?;
    if held.root == root || held.dir.canonical_path() == root {
        return None;
    }
    PINNED_CHECKOUTS.with_borrow_mut(|stack| {
        stack.push(Rc::new(PinnedCheckout {
            root: root.to_owned(),
            key: key.to_owned(),
            dir: held.dir.clone(),
            recovery: held.recovery.clone(),
        }))
    });
    Some(ScopedCheckout)
}

#[cfg(windows)]
thread_local! {
    static REMOVAL_ROOTS: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
}

#[cfg(windows)]
pub(crate) fn is_removal_root(path: &Path) -> bool {
    REMOVAL_ROOTS.with_borrow(|roots| {
        roots
            .iter()
            .any(|root| dunce::simplified(root) == dunce::simplified(path))
    })
}

#[cfg(test)]
mod shared_lock_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Barrier, Condvar};
    use std::time::Duration;

    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn temp_checkout() -> Dir {
        let dir = std::env::temp_dir()
            .join(format!("pandacode-checkout-lock-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        Dir(dir.canonicalize().unwrap())
    }

    #[test]
    fn shared_holders_proceed_together_and_an_exclusive_waits_for_both() {
        let root = temp_checkout();
        let root = root.0.as_path();
        // Both readers must be inside at once to pass the barrier: a serialising lock
        // would leave the first waiting forever, so the barrier proves concurrency.
        let both_inside = Barrier::new(3);
        let release = (Mutex::new(false), Condvar::new());
        let readers_done = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| {
                    with_checkout_read_lock(root, || {
                        both_inside.wait();
                        let (lock, ready) = &release;
                        let mut go = lock.lock().unwrap();
                        while !*go {
                            go = ready.wait(go).unwrap();
                        }
                        readers_done.fetch_add(1, Ordering::SeqCst);
                        Ok(())
                    })
                    .unwrap();
                });
            }
            both_inside.wait();
            let writer = scope.spawn(|| {
                with_checkout_lock(root, || {
                    Ok(readers_done.load(Ordering::SeqCst))
                })
                .unwrap()
            });
            std::thread::sleep(Duration::from_millis(100));
            assert!(!writer.is_finished(), "the exclusive hold ran beside readers");
            let (lock, ready) = &release;
            *lock.lock().unwrap() = true;
            ready.notify_all();
            assert_eq!(writer.join().unwrap(), 2, "the exclusive hold ran before both readers left");
        });
    }

    #[test]
    fn nested_holds_on_one_thread_re_enter_instead_of_deadlocking() {
        let root = temp_checkout();
        let root = root.0.as_path();
        let nested = with_checkout_lock(root, || {
            with_checkout_read_lock(root, || with_checkout_lock(root, || Ok(7)))
        });
        assert_eq!(nested.unwrap(), 7);
        assert_eq!(
            with_checkout_read_lock(root, || with_checkout_read_lock(root, || Ok(1))).unwrap(),
            1
        );
        // A read cannot become a write in place: refused rather than deadlocked.
        let upgrade = with_checkout_read_lock(root, || with_checkout_lock(root, || Ok(())));
        assert_eq!(upgrade.unwrap_err(), CHECKOUT_UPGRADE);
        HELD_CHECKOUT_LOCKS.with_borrow(|held| assert!(held.is_empty()));
        assert!(lock_order::held_on_current_thread().is_empty());
    }

    #[test]
    fn every_exclusive_lock_under_a_shared_hold_is_refused_and_never_runs_shared() {
        let root = temp_checkout();
        let root = root.0.as_path();
        let refused = with_checkout_read_lock(root, || {
            Ok([
                with_checkout_lock(root, || -> Result<()> {
                    panic!("an exclusive hold ran under a shared one")
                }),
                with_checkout_write_lock(root, || -> Result<()> {
                    panic!("a write hold ran under a shared one")
                }),
                with_expected_checkout_lock(root, None, || -> Result<()> {
                    panic!("an expected-checkout hold ran under a shared one")
                }),
                with_expected_checkout_lock(root, Some("any token"), || -> Result<()> {
                    panic!("the token was checked before the hold was refused")
                }),
                with_two_checkout_locks(root, root, || -> Result<()> {
                    panic!("a two-checkout hold ran under a shared one")
                }),
            ]
            .map(|result| result.unwrap_err()))
        })
        .unwrap();
        assert!(
            refused.iter().all(|error| error == CHECKOUT_UPGRADE),
            "{refused:?}"
        );
        // The refusals held nothing back, and both modes still work afterwards.
        HELD_CHECKOUT_LOCKS.with_borrow(|held| assert!(held.is_empty()));
        assert!(lock_order::held_on_current_thread().is_empty());
        assert_eq!(with_checkout_lock(root, || Ok(1)).unwrap(), 1);
        assert_eq!(with_checkout_read_lock(root, || Ok(2)).unwrap(), 2);
        // An exclusive hold still admits a nested shared one.
        assert_eq!(
            with_checkout_lock(root, || with_checkout_read_lock(root, || Ok(3))).unwrap(),
            3
        );
    }

    /// A checkout under two spellings: `spelled`, the temp dir as the OS names it
    /// (`/var/...` on macOS, reached through a link to `/private/var/...`), and its
    /// canonical path, as the design tests and `DesignDir::checkout_root` spell it.
    fn aliased_checkout() -> (Dir, PathBuf) {
        let spelled = std::env::temp_dir().join(format!(
            "pandacode-checkout-alias-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&spelled).unwrap();
        let canonical = spelled.canonicalize().unwrap();
        (Dir(canonical), spelled)
    }

    /// Whether `in_checkout(root)` served the pinned directory itself, not a second open.
    fn serves_pin(root: &Path, pin: &Rc<CheckoutDir>) -> bool {
        in_checkout(root, |checkout| Ok(std::ptr::eq(pin.as_ref(), checkout))).unwrap()
    }

    fn same_recovery(
        a: Option<Rc<dyn CheckoutRecovery>>,
        b: Option<Rc<dyn CheckoutRecovery>>,
    ) -> bool {
        match (a, b) {
            (Some(a), Some(b)) => Rc::ptr_eq(&a, &b),
            (None, None) => true,
            _ => false,
        }
    }

    #[test]
    fn an_alias_spelling_of_a_pinned_checkout_hits_the_pin() {
        let (canonical, spelled) = aliased_checkout();
        let canonical = canonical.0.as_path();
        #[cfg(target_os = "macos")]
        assert_ne!(spelled, canonical, "the temp dir is reached through /var");

        // Held under the caller's spelling: the canonical spelling is served by the pin.
        with_checkout_lock(&spelled, || {
            let pin = PINNED_CHECKOUTS.with_borrow(|stack| stack.last().unwrap().clone());
            assert!(serves_pin(&spelled, &pin.dir));
            assert!(serves_pin(canonical, &pin.dir));
            assert!(same_recovery(pinned_recovery_state(canonical), pin.recovery.clone()));
            assert!(same_recovery(
                pinned_recovery_state(&spelled),
                pin.recovery.clone()
            ));
            Ok(())
        })
        .unwrap();
        HELD_CHECKOUT_LOCKS.with_borrow(|held| assert!(held.is_empty()));
        PINNED_CHECKOUTS.with_borrow(|stack| assert!(stack.is_empty()));

        // Held under the canonical spelling: the caller's spelling is the same physical
        // checkout, so it is served by the pin too, and a lock re-entered under that
        // spelling pins it on the held directory.
        with_checkout_lock(canonical, || {
            let pin = PINNED_CHECKOUTS.with_borrow(|stack| stack.last().unwrap().clone());
            assert!(serves_pin(canonical, &pin.dir));
            assert!(serves_pin(&spelled, &pin.dir));
            assert!(same_recovery(pinned_recovery_state(&spelled), pin.recovery.clone()));
            with_checkout_lock(&spelled, || {
                let pinned = PINNED_CHECKOUTS.with_borrow(|stack| {
                    stack
                        .iter()
                        .any(|entry| entry.root == spelled && std::ptr::eq(entry.dir.as_ref(), pin.dir.as_ref()))
                });
                assert!(pinned, "the re-entered spelling is not pinned");
                assert!(serves_pin(&spelled, &pin.dir));
                Ok(())
            })
            .unwrap();
            Ok(())
        })
        .unwrap();
        HELD_CHECKOUT_LOCKS.with_borrow(|held| assert!(held.is_empty()));
        PINNED_CHECKOUTS.with_borrow(|stack| assert!(stack.is_empty()));

        // With nothing held, both spellings still open.
        assert!(
            checkout_identity(&spelled).unwrap() == checkout_identity(canonical).unwrap(),
            "the two spellings name different directories"
        );
    }

    #[test]
    fn a_verified_worktree_is_checked_under_every_spelling_of_its_checkout() {
        let (canonical, spelled) = aliased_checkout();
        let canonical = canonical.0.as_path();
        let main = temp_checkout();
        register_test_worktree(&main.0, canonical);
        let token = open_checkout_dir(canonical)
            .unwrap()
            .verified_worktree_token(&main.0)
            .unwrap();
        let project = main.0.clone();
        // Admitted under its canonical spelling: a lock taken under the caller's spelling
        // verifies the worktree, and so does a direct check under either spelling.
        with_verified_worktree(canonical, &project, token.clone(), |_| {
            with_checkout_lock(&spelled, || {
                let checkout = open_checkout_dir(&spelled)?;
                check_verified_worktree(&spelled, &checkout)?;
                check_verified_worktree(canonical, &checkout)
            })
        })
        .unwrap();
        // Another checkout is not the admitted worktree and is not held to its token.
        with_verified_worktree(canonical, &project, token.clone(), |_| {
            let other = open_checkout_dir(&project)?;
            check_verified_worktree(&project, &other)
        })
        .unwrap();

        // The registration gone: every spelling of the admitted checkout refuses.
        std::fs::remove_file(canonical.join(".git")).unwrap();
        for held in [spelled.as_path(), canonical] {
            let error = with_verified_worktree(canonical, &project, token.clone(), |_| {
                with_checkout_lock(held, || Ok(()))
            })
            .unwrap_err();
            assert_eq!(error, CHECKOUT_CHANGED);
            let error = with_verified_worktree(&spelled, &project, token.clone(), |_| {
                let checkout = open_checkout_dir(held)?;
                check_verified_worktree(canonical, &checkout)
            })
            .unwrap_err();
            assert_eq!(error, CHECKOUT_CHANGED);
        }
        HELD_CHECKOUT_LOCKS.with_borrow(|held| assert!(held.is_empty()));
        VERIFIED_WORKTREES.with_borrow(|entries| assert!(entries.is_empty()));
    }

    #[test]
    fn a_panic_under_the_checkout_lock_does_not_poison_later_holds() {
        let root = temp_checkout();
        let root = root.0.as_path();
        // Keep the lock alive across the panic: the registry holds only a `Weak`, so
        // without this the next hold would get a fresh, never-poisoned lock.
        let key = checkout_key(&open_checkout_dir(root).unwrap());
        let lock = checkout_lock(&key).unwrap();
        for exclusive in [true, false] {
            let panicked = std::panic::catch_unwind(|| {
                let hold = |action: fn() -> Result<()>| {
                    if exclusive {
                        with_checkout_lock(root, action)
                    } else {
                        with_checkout_read_lock(root, action)
                    }
                };
                hold(|| panic!("deliberate panic under the checkout lock"))
            });
            assert!(panicked.is_err());
            assert!(lock.is_poisoned() || !exclusive, "the panic did not poison the lock");
            HELD_CHECKOUT_LOCKS.with_borrow(|held| assert!(held.is_empty()));
            assert_eq!(with_checkout_lock(root, || Ok(1)).unwrap(), 1);
            assert_eq!(with_checkout_read_lock(root, || Ok(2)).unwrap(), 2);
        }
        assert!(lock.is_poisoned());
    }

    #[test]
    fn a_panic_under_the_lock_registry_does_not_poison_later_lookups() {
        let registry = CheckoutRegistry::default();
        let root = temp_checkout();
        let key = checkout_key(&open_checkout_dir(&root.0).unwrap());
        let kept = checkout_lock_in(&registry, &key);
        let panicked = std::panic::catch_unwind(|| {
            let _locks = registry.lock().unwrap();
            panic!("deliberate panic under the registry");
        });
        assert!(panicked.is_err());
        assert!(registry.is_poisoned());
        let again = checkout_lock_in(&registry, &key);
        assert!(Arc::ptr_eq(&kept, &again), "the registry lost the live lock");
    }
}
