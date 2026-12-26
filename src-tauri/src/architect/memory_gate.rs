//! Decides when memory is too short to start another worker. Running work is never touched.
use std::time::{Duration, Instant};

/// The queue reason of a worker held only by memory.
pub(super) const WAITING: &str = "Waiting for memory";

const GIB: u64 = 1024 * 1024 * 1024;
const READ_EVERY: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug)]
pub(super) struct Reading {
    pub total: u64,
    pub available: u64,
    /// The operating system itself calls memory pressure critical (macOS only).
    pub critical: bool,
}

pub(super) fn read() -> Option<Reading> {
    crate::local_models::LocalModelsState::memory_reading()
        .map(|(total, available, critical)| Reading { total, available, critical })
}

#[derive(Default)]
pub(super) struct MemoryGate {
    short: bool,
    read_at: Option<Instant>,
}

impl MemoryGate {
    /// Whether memory is short, reading it at most once a second. An unreadable value never holds
    /// workers.
    pub(super) fn short(&mut self, now: Instant, read: impl FnOnce() -> Option<Reading>) -> bool {
        if self.read_at.is_none_or(|at| now.saturating_duration_since(at) >= READ_EVERY) {
            self.read_at = Some(now);
            self.short = read().is_some_and(|reading| is_short(self.short, reading));
        }
        self.short
    }
}

/// "Available" is memory the system can hand out without closing anything: MemAvailable on Linux,
/// ullAvailPhys on Windows, and free, inactive and purgeable pages on macOS. A healthy machine
/// under load keeps well over a tenth of its memory there, so:
/// - short starts below 10%, at most 8 GiB, about one large compiler process, so that a machine
///   with a lot of memory is not held while it still has room for one;
/// - it ends at one and a half times that (15%, at most 12 GiB), so a value moving around either
///   level does not switch the gate back and forth.
///
/// Critical pressure reported by macOS also counts. Its warning level and swap use do not: both
/// stay raised on a Mac that has plenty of memory available again.
fn is_short(was_short: bool, reading: Reading) -> bool {
    let start = (reading.total / 10).min(8 * GIB);
    let level = if was_short { start / 2 * 3 } else { start };
    reading.critical || reading.available < level
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gib(total: u64, available: u64) -> Option<Reading> {
        Some(Reading { total: total * GIB, available: available * GIB, critical: false })
    }

    /// Feeds one reading every two seconds and returns each answer.
    fn answers(readings: &[Option<Reading>]) -> Vec<bool> {
        let (mut gate, start) = (MemoryGate::default(), Instant::now());
        readings.iter().zip(0..).map(|(reading, i)| gate.short(start + Duration::from_secs(2 * i), || *reading)).collect()
    }

    #[test]
    fn flapping_values_do_not_toggle() {
        // 48 GiB: short below 4.8, free again from 7.2.
        assert_eq!(answers(&[gib(48, 5), gib(48, 7), gib(48, 5)]), [false; 3]);
        assert_eq!(answers(&[gib(48, 4), gib(48, 5), gib(48, 7), gib(48, 4), gib(48, 6)]), [true; 5]);
        assert_eq!(answers(&[gib(48, 4), gib(48, 8), gib(48, 5)]), [true, false, false]);
    }

    #[test]
    fn large_machines_critical_pressure_and_unreadable_memory() {
        assert_eq!(answers(&[gib(256, 9), gib(256, 7), gib(256, 11), gib(256, 12)]), [false, true, true, false]);
        let critical = gib(48, 20).map(|reading| Reading { critical: true, ..reading });
        assert_eq!(answers(&[critical, gib(48, 20)]), [true, false]);
        assert_eq!(answers(&[None, gib(48, 1), None]), [false, true, false]);
        assert_eq!(answers(&[gib(48, 0)]), [true], "nothing available is the shortest reading");
    }

    #[test]
    fn memory_is_read_at_most_once_a_second() {
        let (mut gate, start) = (MemoryGate::default(), Instant::now());
        assert!(gate.short(start, || gib(48, 1)));
        assert!(gate.short(start + Duration::from_millis(999), || panic!("read again within a second")));
        assert!(!gate.short(start + READ_EVERY, || gib(48, 40)));
    }
}
