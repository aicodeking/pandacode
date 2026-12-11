//! The task-mode gate: one global reader/writer gate that serializes changes to which local
//! tasks can touch a checkout with Full access (publishing a task, changing its mode or
//! checkout, forking it, starting a live harness console) against Connect comment commits and
//! other checks that must see a stable set of Full-access checkouts.
//!
//! Lock order, everywhere:
//! - writers: `agents` -> gate (write) -> `store` -> `LIVE_HARNESSES`;
//! - readers: checkout lock -> gate (read) -> `store`.
//!
//! In debug builds [`lock_order`] checks that order at run time for the checkout lock, the
//! gate and a Store taken through [`write_then_lock`]/[`read_then_lock`].
//!
//! The gate guards `()`. A panic while it is held leaves no half-updated value behind, so a
//! poisoned gate is recovered with [`PoisonError::into_inner`] instead of failing every later
//! task creation, mode change, fork and Connect comment until restart.
use lock_order::{Held, Rank};
use std::ops::{Deref, DerefMut};
use std::sync::{
    Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard, TryLockError,
};

static GATE: RwLock<()> = RwLock::new(());

#[cfg(test)]
thread_local! {
    static WRITE_HELD: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static READ_HELD: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The write side: held while publishing a task, changing its mode, moving its checkout or
/// registering a live harness.
pub(crate) struct WriteGuard(
    #[allow(dead_code)] RwLockWriteGuard<'static, ()>,
    #[allow(dead_code)] Held,
);

impl WriteGuard {
    fn new(guard: RwLockWriteGuard<'static, ()>, order: Held) -> Self {
        #[cfg(test)]
        WRITE_HELD.with(|depth| depth.set(depth.get() + 1));
        Self(guard, order)
    }
}

impl Drop for WriteGuard {
    fn drop(&mut self) {
        #[cfg(test)]
        WRITE_HELD.with(|depth| depth.set(depth.get().saturating_sub(1)));
    }
}

/// The read side: held only around a route or Full-access check, never across slow work.
/// A check takes its candidates (the Store's Full-access sessions, live consoles) under it;
/// opening those candidates' checkouts on disk happens after it is released. A writer that
/// lands after the candidates were taken is ordered after the check, as one that lands
/// between the check and the write it guards already is: the gate never covers that write.
pub(crate) struct ReadGuard(
    #[allow(dead_code)] RwLockReadGuard<'static, ()>,
    #[allow(dead_code)] Held,
);

impl ReadGuard {
    fn new(guard: RwLockReadGuard<'static, ()>, order: Held) -> Self {
        #[cfg(test)]
        READ_HELD.with(|depth| depth.set(depth.get() + 1));
        Self(guard, order)
    }
}

impl Drop for ReadGuard {
    fn drop(&mut self) {
        #[cfg(test)]
        READ_HELD.with(|depth| depth.set(depth.get().saturating_sub(1)));
    }
}

/// Takes the write side. Call before locking the Store, after `agents` if the caller holds it.
pub(crate) fn write() -> WriteGuard {
    let order = lock_order::acquire(Rank::Gate);
    WriteGuard::new(GATE.write().unwrap_or_else(PoisonError::into_inner), order)
}

/// Takes the write side only when it is free. A caller holding `agents` uses this and, on
/// `None`, releases `agents` before [`wait_until_free`], so no path ever waits on the gate
/// while it holds the agent registry.
pub(crate) fn try_write() -> Option<WriteGuard> {
    let guard = match GATE.try_write() {
        Ok(guard) => guard,
        Err(TryLockError::Poisoned(error)) => error.into_inner(),
        Err(TryLockError::WouldBlock) => return None,
    };
    Some(WriteGuard::new(guard, lock_order::acquire(Rank::Gate)))
}

/// Takes the read side. Call after the checkout lock and before the Store.
pub(crate) fn read() -> ReadGuard {
    let order = lock_order::acquire(Rank::Gate);
    ReadGuard::new(GATE.read().unwrap_or_else(PoisonError::into_inner), order)
}

/// Takes the read side only when no writer holds it.
#[cfg(test)]
pub(crate) fn try_read() -> Option<ReadGuard> {
    let guard = match GATE.try_read() {
        Ok(guard) => guard,
        Err(TryLockError::Poisoned(error)) => error.into_inner(),
        Err(TryLockError::WouldBlock) => return None,
    };
    Some(ReadGuard::new(guard, lock_order::acquire(Rank::Gate)))
}

/// Blocks until the current holders have released the gate. Call with no other global lock
/// held; the gate is not kept.
pub(crate) fn wait_until_free() {
    drop(write());
}

/// Poisons the gate the way a panic under the write side does. Every accessor recovers, so
/// this is safe to call while other tests use the gate.
#[cfg(test)]
pub(crate) fn poison_for_test() {
    let panicked = std::thread::spawn(|| {
        let _gate = write();
        panic!("simulated panic under the task-mode gate");
    })
    .join();
    assert!(panicked.is_err());
    assert!(GATE.is_poisoned());
}

#[cfg(test)]
pub(crate) fn write_held_on_current_thread() -> bool {
    WRITE_HELD.with(|depth| depth.get() > 0)
}

#[cfg(test)]
pub(crate) fn read_held_on_current_thread() -> bool {
    READ_HELD.with(|depth| depth.get() > 0)
}

/// A Store (or other mutex) guard taken under the gate, in the gate's lock order. Dropping it
/// releases the Store first and then the gate.
pub(crate) struct Gated<'a, G, T> {
    // Field order is drop order: the Store goes before the gate.
    value: MutexGuard<'a, T>,
    _order: Held,
    _gate: G,
}

impl<G, T> Deref for Gated<'_, G, T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.value
    }
}

impl<G, T> DerefMut for Gated<'_, G, T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.value
    }
}

/// The gate's write side, then `store`: the order every task-mode writer uses.
pub(crate) fn write_then_lock<T>(store: &Mutex<T>) -> Result<Gated<'_, WriteGuard, T>, String> {
    let gate = write();
    let order = lock_order::acquire(Rank::Store);
    let value = store.lock().map_err(|error| error.to_string())?;
    Ok(Gated {
        value,
        _order: order,
        _gate: gate,
    })
}

/// The gate's read side, then `store`: the order checkout-lock holders use for route checks.
pub(crate) fn read_then_lock<T>(store: &Mutex<T>) -> Result<Gated<'_, ReadGuard, T>, String> {
    let gate = read();
    let order = lock_order::acquire(Rank::Store);
    let value = store.lock().map_err(|error| error.to_string())?;
    Ok(Gated {
        value,
        _order: order,
        _gate: gate,
    })
}

/// Debug-only, per-thread lock-order tracking for the order documented above: the checkout
/// lock, then the gate (either side), then a Store taken through [`write_then_lock`] or
/// [`read_then_lock`]. Each acquisition records its [`Rank`] and `debug_assert!`s that the
/// thread holds nothing of a higher rank, before it blocks, so an inversion panics instead
/// of deadlocking. Equal ranks may nest (two checkout locks, say). In release builds
/// [`Held`] is a zero-sized guard and [`acquire`] does nothing.
pub(crate) mod lock_order {
    /// Lower ranks must be taken first.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
    pub(crate) enum Rank {
        Checkout = 1,
        Gate = 2,
        Store = 3,
    }

    #[cfg(debug_assertions)]
    thread_local! {
        static HELD: std::cell::RefCell<Vec<Rank>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    /// Releases its rank on drop. Keep it alive exactly as long as the lock it records.
    #[must_use = "the rank is released when this guard drops"]
    pub(crate) struct Held {
        #[cfg(debug_assertions)]
        rank: Rank,
    }

    /// Records `rank` for the current thread; call it just before blocking on the lock.
    #[inline(always)]
    pub(crate) fn acquire(rank: Rank) -> Held {
        #[cfg(debug_assertions)]
        {
            let highest = HELD.with_borrow(|held| held.iter().copied().max());
            debug_assert!(
                highest.is_none_or(|highest| highest <= rank),
                "lock order violated: taking {rank:?} while holding {highest:?} \
                 (order: checkout lock -> task-mode gate -> store)"
            );
            HELD.with_borrow_mut(|held| held.push(rank));
            Held { rank }
        }
        #[cfg(not(debug_assertions))]
        {
            let _ = rank;
            Held {}
        }
    }

    #[cfg(debug_assertions)]
    impl Drop for Held {
        fn drop(&mut self) {
            HELD.with_borrow_mut(|held| {
                if let Some(index) = held.iter().rposition(|rank| *rank == self.rank) {
                    held.remove(index);
                }
            });
        }
    }

    #[cfg(not(debug_assertions))]
    const _: () = assert!(std::mem::size_of::<Held>() == 0);

    #[cfg(test)]
    pub(crate) fn held_on_current_thread() -> Vec<Rank> {
        #[cfg(debug_assertions)]
        {
            HELD.with_borrow(Clone::clone)
        }
        #[cfg(not(debug_assertions))]
        {
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_poisoned_gate_still_admits_later_callers() {
        poison_for_test();
        drop(write());
        drop(read());
        wait_until_free();
        let store = Mutex::new(7);
        assert_eq!(*write_then_lock(&store).unwrap(), 7);
        assert_eq!(*read_then_lock(&store).unwrap(), 7);
        assert!(!write_held_on_current_thread());
    }

    #[test]
    fn gated_store_releases_the_store_before_the_gate() {
        let store = Mutex::new(0);
        {
            let mut gated = write_then_lock(&store).unwrap();
            *gated += 1;
            assert!(write_held_on_current_thread());
            assert!(store.try_lock().is_err());
        }
        assert!(!write_held_on_current_thread());
        assert_eq!(*store.lock().unwrap(), 1);
        let reader = read_then_lock(&store).unwrap();
        assert!(try_write().is_none(), "a reader keeps writers out");
        drop(reader);
    }

    #[test]
    fn try_write_reports_a_busy_gate_even_when_poisoned() {
        poison_for_test();
        let reader = read();
        assert!(try_write().is_none());
        drop(reader);
    }

    #[test]
    fn the_documented_lock_order_passes() {
        let store = Mutex::new(0);
        {
            let _checkout = lock_order::acquire(Rank::Checkout);
            let _nested = lock_order::acquire(Rank::Checkout);
            let _reader = read_then_lock(&store).unwrap();
        }
        drop(write_then_lock(&store).unwrap());
        assert!(lock_order::held_on_current_thread().is_empty());
    }

    #[cfg(debug_assertions)]
    fn inversion_panics(inversion: impl FnOnce() + std::panic::UnwindSafe) -> String {
        let panic = std::panic::catch_unwind(inversion).expect_err("the inversion must panic");
        assert!(lock_order::held_on_current_thread().is_empty());
        panic.downcast_ref::<String>().cloned().unwrap_or_default()
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_checkout_lock_under_the_gate_panics() {
        let message = inversion_panics(|| {
            let _gate = read();
            let _checkout = lock_order::acquire(Rank::Checkout);
        });
        assert!(message.contains("taking Checkout while holding Some(Gate)"));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn the_gate_under_a_gated_store_panics() {
        let store = Mutex::new(0);
        let message = inversion_panics(|| {
            let _store = read_then_lock(&store).unwrap();
            let _gate = read();
        });
        assert!(message.contains("taking Gate while holding Some(Store)"));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_real_checkout_lock_under_the_gate_panics() {
        let root = std::env::temp_dir()
            .join(format!("pandacode-lock-order-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let root = std::fs::canonicalize(&root).unwrap();
        crate::checkout::with_checkout_lock(&root, || Ok(())).unwrap();
        let locked = root.clone();
        let message = inversion_panics(move || {
            let _gate = read();
            let _ = crate::checkout::with_checkout_lock(&locked, || Ok(()));
        });
        assert!(message.contains("taking Checkout while holding Some(Gate)"));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
