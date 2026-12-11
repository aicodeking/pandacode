//! Admission for phone previews before they reach the process-wide screenshot gate.
//!
//! `design.preview` is View-level, and every uncached width or theme variant launches
//! Chrome. The shared gate in `design_screenshot/process.rs` allows two active captures
//! and eight waiting, for agent screenshots and phone previews alike, so one phone could
//! otherwise fill it and starve local callers. Remote renders are admitted here first: at
//! most [`MAX_REMOTE_ACTIVE`] renders at a time across every device, which leaves at least
//! one shared slot (and most of its queue) for local callers, and each device has at most
//! one render active and [`MAX_PENDING_PER_DEVICE`] waiting. Waiters are admitted in
//! arrival order (FIFO). Each device also has a token bucket for uncached renders
//! ([`RENDER_BURST`] at once, refilled at [`RENDERS_PER_MINUTE`]), so a device cycling
//! widths and themes to miss the cache is told to retry instead of rendering again.
use super::super::device_budget::{retry_seconds, DeviceBudget};
use crate::Result;
use std::collections::{HashMap, VecDeque};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

/// Remote renders active at once, across all devices. Below the shared gate's two active
/// captures, so a local caller always finds a free slot or the next one to open.
pub(in crate::remote::methods) const MAX_REMOTE_ACTIVE: usize = 1;
/// Remote renders waiting for admission per device.
pub(in crate::remote::methods) const MAX_PENDING_PER_DEVICE: usize = 1;
/// Remote renders waiting across all devices. Each admitted render waits in the shared
/// queue at most once, so the shared queue keeps room for local callers.
pub(in crate::remote::methods) const MAX_REMOTE_PENDING: usize = 4;
/// How long a preview waits for admission, as long as the shared gate waits for a slot.
pub(in crate::remote::methods) const REMOTE_WAIT: Duration = Duration::from_secs(15);
/// Uncached renders one device may start back to back.
pub(in crate::remote::methods) const RENDER_BURST: u32 = 3;
/// Uncached renders one device may start per minute once its burst is spent.
pub(in crate::remote::methods) const RENDERS_PER_MINUTE: u32 = 6;

const BUSY: &str = "The computer is busy rendering previews. Try again shortly.";

/// The refusal for a device whose render budget is spent, naming when to retry.
fn rate_limited(retry: Duration) -> String {
    let seconds = retry_seconds(retry);
    format!("Rendering too many previews from this device. Try again in {seconds} s.")
}

/// Per-device token buckets for uncached renders.
type RenderBudget = DeviceBudget<RENDER_BURST, RENDERS_PER_MINUTE>;

#[derive(Default)]
struct Counts {
    active: usize,
    pending: usize,
    pending_by_device: HashMap<String, usize>,
    /// Waiting tickets in arrival order; the front one is admitted next.
    queue: VecDeque<u64>,
    next_ticket: u64,
    budget: RenderBudget,
}

impl Counts {
    /// Removes a waiter's ticket and its pending counts.
    fn leave(&mut self, device: &str, ticket: u64) {
        self.queue.retain(|queued| *queued != ticket);
        self.pending -= 1;
        if let Some(waiting) = self.pending_by_device.get_mut(device) {
            *waiting -= 1;
            if *waiting == 0 {
                self.pending_by_device.remove(device);
            }
        }
    }
}

#[derive(Default)]
pub(in crate::remote::methods) struct RemoteGate {
    counts: Mutex<Counts>,
    ready: Condvar,
}

/// The process-wide admission for phone previews.
pub(in crate::remote::methods) static REMOTE_GATE: std::sync::LazyLock<RemoteGate> =
    std::sync::LazyLock::new(RemoteGate::default);

impl RemoteGate {
    /// Admits one uncached render for `device`, waiting up to `timeout` behind other
    /// remote renders in arrival order. Refused at once when the device's render budget is
    /// spent, or when the device (or every device together) already has its waiting render.
    pub(in crate::remote::methods) fn admit(
        &self,
        device: &str,
        timeout: Duration,
    ) -> Result<RemoteSlot<'_>> {
        self.admit_at(device, timeout, Instant::now())
    }

    fn admit_at(&self, device: &str, timeout: Duration, now: Instant) -> Result<RemoteSlot<'_>> {
        let mut counts = self.counts.lock().map_err(|e| e.to_string())?;
        counts.budget.take(device, now).map_err(rate_limited)?;
        if counts.active >= MAX_REMOTE_ACTIVE || !counts.queue.is_empty() {
            let waiting = counts.pending_by_device.get(device).copied().unwrap_or(0);
            if waiting >= MAX_PENDING_PER_DEVICE || counts.pending >= MAX_REMOTE_PENDING {
                counts.budget.refund(device);
                return Err(BUSY.into());
            }
            let ticket = counts.next_ticket;
            counts.next_ticket += 1;
            counts.queue.push_back(ticket);
            counts.pending += 1;
            *counts
                .pending_by_device
                .entry(device.to_owned())
                .or_default() += 1;
            let (mut next, _) = self
                .ready
                .wait_timeout_while(counts, timeout, |counts| {
                    counts.active >= MAX_REMOTE_ACTIVE || counts.queue.front() != Some(&ticket)
                })
                .unwrap_or_else(|e| e.into_inner());
            let admitted = next.active < MAX_REMOTE_ACTIVE && next.queue.front() == Some(&ticket);
            next.leave(device, ticket);
            if !admitted {
                next.budget.refund(device);
                // The next waiter may now be at the front.
                self.ready.notify_all();
                return Err("Timed out waiting to render the preview. Try again shortly.".into());
            }
            counts = next;
        }
        counts.active += 1;
        // Another slot may be free for the waiter now at the front.
        self.ready.notify_all();
        Ok(RemoteSlot(self))
    }

    #[cfg(test)]
    fn snapshot(&self) -> (usize, usize) {
        let counts = self.counts.lock().unwrap();
        (counts.active, counts.pending)
    }
}

/// One admitted remote render; dropping it lets the next one in.
pub(in crate::remote::methods) struct RemoteSlot<'a>(&'a RemoteGate);

impl Drop for RemoteSlot<'_> {
    fn drop(&mut self) {
        let mut counts = self.0.counts.lock().unwrap_or_else(|e| e.into_inner());
        counts.active -= 1;
        self.0.ready.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{mpsc, Arc};

    const SHORT: Duration = Duration::from_millis(50);

    #[test]
    fn remote_previews_leave_a_capture_slot_for_local_callers() {
        // The shared gate allows two active captures; remote renders may hold only one.
        const SHARED_ACTIVE: usize = 2;
        const _: () = assert!(MAX_REMOTE_ACTIVE < SHARED_ACTIVE);
        const _: () = assert!(MAX_REMOTE_PENDING < 8);
        let gate = RemoteGate::default();
        let first = gate.admit("phone-a", SHORT).unwrap();
        // Another device cannot start a second Chrome while one remote render runs.
        let error = gate.admit("phone-b", SHORT).err().unwrap();
        assert!(error.contains("Timed out"), "{error}");
        assert_eq!(gate.snapshot(), (1, 0));
        drop(first);
        let _second = gate.admit("phone-b", SHORT).unwrap();
    }

    #[test]
    fn each_device_has_one_render_active_and_one_waiting() {
        let gate = Arc::new(RemoteGate::default());
        let active = gate.admit("phone-a", SHORT).unwrap();
        let (started, waiting) = mpsc::channel();
        let queued = {
            let gate = gate.clone();
            std::thread::spawn(move || {
                started.send(()).unwrap();
                gate.admit("phone-a", Duration::from_secs(10)).map(drop)
            })
        };
        waiting.recv().unwrap();
        while gate.snapshot().1 == 0 {
            std::thread::yield_now();
        }
        // The same device's third variant is refused at once instead of queueing.
        let error = gate
            .admit("phone-a", Duration::from_secs(10))
            .err()
            .unwrap();
        assert_eq!(error, BUSY);
        // Another device may still wait its turn.
        let other = {
            let gate = gate.clone();
            std::thread::spawn(move || gate.admit("phone-b", Duration::from_secs(10)).map(drop))
        };
        while gate.snapshot().1 < 2 {
            std::thread::yield_now();
        }
        drop(active);
        queued.join().unwrap().unwrap();
        other.join().unwrap().unwrap();
        assert_eq!(gate.snapshot(), (0, 0));
    }

    #[test]
    fn each_device_has_a_render_budget_with_a_burst_and_a_refill() {
        let gate = RemoteGate::default();
        let start = Instant::now();
        for _ in 0..RENDER_BURST {
            drop(gate.admit_at("phone-a", SHORT, start).unwrap());
        }
        // The fourth uncached render in a burst is refused with a retry hint, at once.
        let error = gate.admit_at("phone-a", SHORT, start).err().unwrap();
        assert_eq!(error, rate_limited(Duration::from_secs(10)));
        assert_eq!(
            error,
            "Rendering too many previews from this device. Try again in 10 s."
        );
        assert_eq!(gate.snapshot(), (0, 0));
        // Another device has its own budget.
        drop(gate.admit_at("phone-b", SHORT, start).unwrap());
        // One token refills every 60 / RENDERS_PER_MINUTE seconds.
        let later = start + Duration::from_secs(4);
        assert_eq!(
            gate.admit_at("phone-a", SHORT, later).err().unwrap(),
            rate_limited(Duration::from_secs(6))
        );
        let refilled = start + Duration::from_secs(60 / u64::from(RENDERS_PER_MINUTE));
        drop(gate.admit_at("phone-a", SHORT, refilled).unwrap());
        assert!(gate.admit_at("phone-a", SHORT, refilled).is_err());
        // A minute's worth of renders at the steady rate, never more than the burst back.
        let mut now = refilled;
        let mut admitted = 0;
        for _ in 0..RENDERS_PER_MINUTE * 2 {
            now += Duration::from_secs(5);
            if let Ok(slot) = gate.admit_at("phone-a", SHORT, now) {
                admitted += 1;
                drop(slot);
            }
        }
        assert_eq!(admitted, RENDERS_PER_MINUTE);
    }

    #[test]
    fn refused_and_timed_out_renders_keep_their_budget() {
        let gate = RemoteGate::default();
        let now = Instant::now();
        let holder = gate.admit_at("holder", SHORT, now).unwrap();
        // Timed out behind the holder: nothing rendered, so no token is spent.
        for _ in 0..RENDER_BURST * 2 {
            let error = gate.admit_at("phone-a", SHORT, now).err().unwrap();
            assert!(error.contains("Timed out"), "{error}");
        }
        drop(holder);
        for _ in 0..RENDER_BURST {
            drop(gate.admit_at("phone-a", SHORT, now).unwrap());
        }
        assert!(gate.admit_at("phone-a", SHORT, now).is_err());
    }

    #[test]
    fn remote_waiters_are_admitted_in_arrival_order() {
        let gate = Arc::new(RemoteGate::default());
        let active = gate.admit("holder", SHORT).unwrap();
        let (order, admitted) = mpsc::channel();
        let waiters: Vec<_> = (0..MAX_REMOTE_PENDING)
            .map(|index| {
                let waiter = {
                    let (gate, order) = (gate.clone(), order.clone());
                    std::thread::spawn(move || {
                        let slot = gate.admit(&format!("phone-{index}"), Duration::from_secs(10));
                        order.send(index).unwrap();
                        slot.map(|slot| {
                            // Hold the slot briefly so a later waiter cannot overtake.
                            std::thread::sleep(Duration::from_millis(5));
                            drop(slot);
                        })
                    })
                };
                // Each waiter is queued before the next one arrives.
                while gate.snapshot().1 < index + 1 {
                    std::thread::yield_now();
                }
                waiter
            })
            .collect();
        drop(active);
        for waiter in waiters {
            waiter.join().unwrap().unwrap();
        }
        let order: Vec<_> = admitted.try_iter().collect();
        assert_eq!(order, (0..MAX_REMOTE_PENDING).collect::<Vec<_>>());
        assert_eq!(gate.snapshot(), (0, 0));
    }

    #[test]
    fn remote_waiters_are_capped_across_devices() {
        let gate = Arc::new(RemoteGate::default());
        let active = gate.admit("holder", SHORT).unwrap();
        let waiters: Vec<_> = (0..MAX_REMOTE_PENDING)
            .map(|index| {
                let gate = gate.clone();
                std::thread::spawn(move || {
                    gate.admit(&format!("phone-{index}"), Duration::from_secs(10))
                        .map(drop)
                })
            })
            .collect();
        while gate.snapshot().1 < MAX_REMOTE_PENDING {
            std::thread::yield_now();
        }
        assert_eq!(gate.admit("one-more", SHORT).err().unwrap(), BUSY);
        drop(active);
        for waiter in waiters {
            waiter.join().unwrap().unwrap();
        }
        assert_eq!(gate.snapshot(), (0, 0));
    }
}
