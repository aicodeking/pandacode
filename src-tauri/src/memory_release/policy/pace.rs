//! Pacing, wake coordination, input idle clocks and main-thread handoff for the idle memory release.

use super::Decision;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

/// Bounded poll interval while hidden threads stream under an occluded main window.
/// Nothing signals `WAKE` when a stream crosses `ACTIVE_WITHIN` into quiet, and `lib.rs` has no
/// `NSWindow` occlusion wake, so `Decision::Occluded` cannot block indefinitely on `WAKE`. It
/// sleeps up to `OCCLUDED_TICK` while still waking immediately if the page reports unhiding or the
/// app shuts down.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(in crate::memory_release) const OCCLUDED_TICK: Duration = Duration::from_secs(30);

/// The typing clock both holds read: the more recent of the HID key clock and the page's input.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(in crate::memory_release) fn typing_idle_with(hid: Duration, page: Duration) -> Duration {
    hid.min(page)
}

/// How the watcher waits before its next look.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::memory_release) enum Pace {
    /// A release is pending (armed, settling, held or streaming): look again in `TICK`.
    Tick,
    /// Hidden streams run while the main window is occluded: wait up to `OCCLUDED_TICK` (or an urgent wake).
    Occluded,
    /// Nothing is armed: sleep until output or a page report wakes it (`WAKE`); no polling.
    UntilWoken,
    /// Retries are exhausted while a stream runs: sleep until it settles (no output for
    /// `ACTIVE_WITHIN`), a page report or shutdown. Tokens extend the wait instead of ticking.
    UntilSettled,
}

/// Unarmed releases sleep until output or a page report can change that; an exhausted release
/// during a stream waits out that stream (`UntilSettled`); occluded background streaming backs
/// off to `OCCLUDED_TICK` instead of polling every `TICK`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(in crate::memory_release) fn pace(decision: Decision, streaming: bool) -> Pace {
    match decision {
        Decision::NotArmed => Pace::UntilWoken,
        Decision::RetryExhausted if streaming => Pace::UntilSettled,
        Decision::RetryExhausted => Pace::UntilWoken,
        Decision::Occluded => Pace::Occluded,
        _ => Pace::Tick,
    }
}

/// Wakes the idle watcher when something may arm or unblock it. `wake_output` is called only when
/// a stream starts a burst (`OutputClock::observe`), so it is lock-free once an output wake is pending.
#[derive(Debug)]
pub(in crate::memory_release) struct Wake {
    pending: Mutex<u8>,
    ready: Condvar,
    /// Pending wake bits (`OUTPUT`, `URGENT`), so repeated output events need no lock.
    hint: AtomicU8,
    /// Set once no release SPI exists: output can no longer arm a release, so `wake_output` is a no-op.
    output_muted: AtomicBool,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl Wake {
    const OUTPUT: u8 = 1;
    const URGENT: u8 = 2;

    pub(in crate::memory_release) const fn new() -> Self {
        Self { pending: Mutex::new(0), ready: Condvar::new(), hint: AtomicU8::new(0), output_muted: AtomicBool::new(false) }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, u8> {
        self.pending.lock().unwrap_or_else(|poison| poison.into_inner())
    }

    fn signal(&self, bits: u8) {
        if self.hint.fetch_or(bits, Ordering::SeqCst) & bits == bits {
            return;
        }
        *self.lock() |= bits;
        self.ready.notify_one();
    }

    /// Signals agent output: wakes `UntilWoken`, without breaking an `Occluded` or `UntilSettled`
    /// wait on token churn. A no-op once `mute_output` was called.
    pub(in crate::memory_release) fn wake_output(&self) {
        if self.output_muted() {
            return;
        }
        self.signal(Self::OUTPUT);
    }

    /// Output wakes no longer reach the watcher: with no release SPI nothing output could arm is
    /// left, so tokens must not cost a registry lock and HID queries each. Page reports and
    /// shutdown still wake it.
    pub(in crate::memory_release) fn mute_output(&self) {
        self.output_muted.store(true, Ordering::SeqCst);
    }

    pub(in crate::memory_release) fn output_muted(&self) -> bool {
        self.output_muted.load(Ordering::SeqCst)
    }

    /// Signals a page visibility/thread report or shutdown: wakes both `UntilWoken` and `Occluded`.
    pub(in crate::memory_release) fn wake(&self) {
        self.signal(Self::OUTPUT | Self::URGENT);
    }

    /// Forgets wakes so far: called right before the watcher reads its signals, so whatever
    /// happens after it wakes the next wait.
    pub(in crate::memory_release) fn clear(&self) {
        let mut pending = self.lock();
        self.hint.store(0, Ordering::SeqCst);
        *pending = 0;
    }

    /// Blocks until any wake (one since the last `clear` returns at once), then clears it.
    pub(in crate::memory_release) fn wait(&self) {
        let mut pending = self.lock();
        while *pending == 0 {
            pending = self.ready.wait(pending).unwrap_or_else(|poison| poison.into_inner());
        }
        self.hint.store(0, Ordering::SeqCst);
        *pending = 0;
    }

    /// Blocks up to `timeout`, waking early on an urgent wake (`wake`) while ignoring `wake_output`.
    pub(in crate::memory_release) fn wait_occluded(&self, timeout: Duration) {
        self.wait_ignoring_output(timeout, false);
    }

    /// Blocks until an urgent wake, or until `quiet` passes with no output wake. Each output wake
    /// starts the quiet period over, so a stream that keeps sending never returns early: the caller
    /// wakes once the stream has settled, which is the state change an exhausted retry waits for.
    pub(in crate::memory_release) fn wait_settle(&self, quiet: Duration) {
        self.wait_ignoring_output(quiet, true);
    }

    /// The shared wait for the paces that ignore output: `settle` makes an output wake extend the
    /// deadline instead of merely being dropped.
    fn wait_ignoring_output(&self, timeout: Duration, settle: bool) {
        let mut deadline = Instant::now() + timeout;
        let mut pending = self.lock();
        while *pending & Self::URGENT == 0 {
            if settle && *pending & Self::OUTPUT != 0 {
                // Output is still arriving (a wake left pending, or the one that ended the last
                // wait): forget it, so the next token can extend the wait again, and start over.
                self.hint.fetch_and(!Self::OUTPUT, Ordering::SeqCst);
                *pending &= !Self::OUTPUT;
                deadline = Instant::now() + timeout;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let (guard, _) = self.ready.wait_timeout(pending, remaining).unwrap_or_else(|poison| poison.into_inner());
            pending = guard;
        }
        self.hint.store(0, Ordering::SeqCst);
        *pending = 0;
    }
}

pub(in crate::memory_release) static WAKE: Wake = Wake::new();

/// HID event types that count as pointer activity: `kCGEventLeftMouseDown`,
/// `kCGEventRightMouseDown` and `kCGEventScrollWheel`. Pointer moves are left out on purpose.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(in crate::memory_release) const POINTER_EVENTS: [u32; 3] = [1, 3, 22];

/// Time since the most recent pointer event, given each event type's time since it last fired.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(in crate::memory_release) fn pointer_idle_with(since_last: impl Fn(u32) -> Duration) -> Duration {
    POINTER_EVENTS.into_iter().map(since_last).min().unwrap_or(Duration::ZERO)
}

/// Hands one web view's release between the watcher and the main thread: exactly one of them
/// wins. The main thread claims it right before it releases (or reports a skip); the watcher
/// expires it when `MAIN_WAIT` runs out, and a late main thread then does nothing.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug, Default)]
pub(in crate::memory_release) struct Handoff(AtomicU8);

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl Handoff {
    const PENDING: u8 = 0;
    const CLAIMED: u8 = 1;
    const EXPIRED: u8 = 2;

    fn settle(&self, to: u8) -> bool {
        self.0.compare_exchange(Self::PENDING, to, Ordering::SeqCst, Ordering::SeqCst).is_ok()
    }
    /// The main thread takes it: true when the watcher has not withdrawn it.
    pub(in crate::memory_release) fn claim(&self) -> bool {
        self.settle(Self::CLAIMED)
    }
    /// The watcher withdraws it: true when the main thread has not started it.
    pub(in crate::memory_release) fn expire(&self) -> bool {
        self.settle(Self::EXPIRED)
    }
    pub(in crate::memory_release) fn expired(&self) -> bool {
        self.0.load(Ordering::SeqCst) == Self::EXPIRED
    }
}
