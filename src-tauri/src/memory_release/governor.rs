//! Process-wide admission for explicitly budgeted allocations. Counters measure
//! reservations, not RSS. Charge before allocating and drop the buffer first.
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

const MIB: usize = 1024 * 1024;
pub(crate) const TOOL_IMAGES_LIMIT: usize = 256 * MIB;
const CLASSES: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum MemoryClass {
    McpIngress,
    StreamTails,
    ToolImages,
    TurnSnapshots,
    RenderCache,
    StrataBuffers,
}

const ALL: [MemoryClass; CLASSES] = [
    MemoryClass::McpIngress,
    MemoryClass::StreamTails,
    MemoryClass::ToolImages,
    MemoryClass::TurnSnapshots,
    MemoryClass::RenderCache,
    MemoryClass::StrataBuffers,
];

pub(crate) static GOVERNOR: MemoryGovernor = MemoryGovernor::standard();

pub(crate) struct MemoryGovernor {
    cap: usize,
    limits: [usize; CLASSES],
    used: AtomicUsize,
    peak: AtomicUsize,
    denied: AtomicUsize,
    classes: [AtomicUsize; CLASSES],
}

#[derive(Debug, PartialEq)]
pub(crate) struct Pressure {
    pub used: usize,
    pub cap: usize,
    pub peak: usize,
    pub denied: usize,
    pub classes: [(MemoryClass, usize, usize); CLASSES],
}

impl MemoryGovernor {
    pub(crate) const fn standard() -> Self {
        Self::new(
            384 * MIB,
            [64 * MIB, 64 * MIB, TOOL_IMAGES_LIMIT, 128 * MIB, 64 * MIB, 64 * MIB],
        )
    }

    const fn new(cap: usize, limits: [usize; CLASSES]) -> Self {
        Self {
            cap,
            limits,
            used: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            denied: AtomicUsize::new(0),
            classes: [const { AtomicUsize::new(0) }; CLASSES],
        }
    }

    pub(crate) fn try_acquire(&self, class: MemoryClass, bytes: usize) -> Option<MemoryLease<'_>> {
        let mut lease = MemoryLease {
            governor: self,
            class,
            bytes: 0,
        };
        lease.resize(bytes).then_some(lease)
    }

    // Each counter is independently linearizable. Reservations in flight can
    // cause conservative rejection, but never grant more than either bound.
    fn reserve(&self, class: MemoryClass, bytes: usize) -> bool {
        let charge = |used: &AtomicUsize, cap| {
            let mut current = used.load(Relaxed);
            loop {
                let next = current.checked_add(bytes).filter(|&v| v <= cap)?;
                match used.compare_exchange_weak(current, next, Relaxed, Relaxed) {
                    Ok(_) => return Some(next),
                    Err(observed) => current = observed,
                }
            }
        };
        let i = class as usize;
        if charge(&self.classes[i], self.limits[i]).is_some() {
            if let Some(total) = charge(&self.used, self.cap) {
                self.peak.fetch_max(total, Relaxed);
                return true;
            }
            self.classes[i].fetch_sub(bytes, Relaxed);
        }
        if self
            .denied
            .fetch_add(1, Relaxed)
            .wrapping_add(1)
            .is_power_of_two()
            && super::log_on()
        {
            eprintln!(
                "[memory-release] denied={class:?} bytes={bytes} pressure={:?}",
                self.snapshot()
            );
        }
        false
    }

    /// Each value is a point sample. Totals may differ during a resize.
    pub(crate) fn snapshot(&self) -> Pressure {
        Pressure {
            used: self.used.load(Relaxed),
            cap: self.cap,
            peak: self.peak.load(Relaxed),
            denied: self.denied.load(Relaxed),
            classes: ALL.map(|class| {
                let i = class as usize;
                (class, self.classes[i].load(Relaxed), self.limits[i])
            }),
        }
    }
}

#[must_use = "keep the lease alive for the lifetime of the allocation"]
pub(crate) struct MemoryLease<'a> {
    governor: &'a MemoryGovernor,
    class: MemoryClass,
    bytes: usize,
}

impl MemoryLease<'_> {
    /// Grow before allocating. Failed growth leaves the old reservation intact.
    pub(crate) fn resize(&mut self, bytes: usize) -> bool {
        if bytes <= self.bytes {
            self.shrink(bytes);
        } else if self.governor.reserve(self.class, bytes - self.bytes) {
            self.bytes = bytes;
        } else {
            return false;
        }
        true
    }

    /// Reduce to the given size after releasing the corresponding storage.
    pub(crate) fn shrink(&mut self, bytes: usize) {
        if bytes < self.bytes {
            let delta = self.bytes - bytes;
            self.governor.used.fetch_sub(delta, Relaxed);
            self.governor.classes[self.class as usize].fetch_sub(delta, Relaxed);
            self.bytes = bytes;
        }
    }
}

impl Drop for MemoryLease<'_> {
    fn drop(&mut self) {
        self.shrink(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use MemoryClass::*;

    #[test]
    fn resize_rolls_back_on_either_limit_and_drop_returns_exact_charge() {
        let g = MemoryGovernor::new(10, [8; CLASSES]);
        let mut a = g.try_acquire(McpIngress, 6).unwrap();
        let b = g.try_acquire(StreamTails, 4).unwrap();
        assert!(!a.resize(7));
        assert!(!a.resize(usize::MAX));
        assert_eq!(g.snapshot().classes[0].1, 6);
        drop(b);
        assert!(a.resize(8));
        assert!(g.try_acquire(McpIngress, 1).is_none());
        assert!(g.try_acquire(McpIngress, usize::MAX).is_none());
        a.shrink(2);
        let c = g.try_acquire(ToolImages, 8).unwrap();
        assert_eq!(g.snapshot().used, 10);
        drop((a, c));
        assert_eq!(g.snapshot().used, 0);
        assert_eq!(g.snapshot().denied, 4);
    }

    #[test]
    fn simultaneous_reservations_cannot_cross_class_or_global_cap() {
        for (cap, limit) in [(24, 9), (9, 24)] {
            let g = MemoryGovernor::new(cap, [limit; CLASSES]);
            let barrier = std::sync::Barrier::new(12);
            std::thread::scope(|s| {
                for _ in 0..12 {
                    s.spawn(|| {
                        barrier.wait();
                        let lease = g.try_acquire(RenderCache, 3);
                        barrier.wait();
                        drop(lease);
                    });
                }
            });
            let stats = g.snapshot();
            assert_eq!((stats.used, stats.peak, stats.denied), (0, 9, 9));
            assert!(stats.classes.iter().all(|&(_, n, _)| n == 0));
        }
    }
}
