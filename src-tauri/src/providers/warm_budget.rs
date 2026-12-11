//! The warm pool's spawn budget: the rolling native cap on wasted `claude` spawns, and the
//! reservation a spawn holds until its process starts (see the notes in `warm.rs`).

use super::*;

/// Reservation times within the last `SPAWN_WINDOW`: the native, authoritative cap on wasted
/// spawns. A slot is taken before a spawn (so in-flight and waiting spares count) in both
/// lists. `spawns` (capped at `SPAWN_CAP`) loses it when the spare settles (`settle`); `all`
/// (capped at `SPAWN_CEILING`) keeps it. Both give it back when a turn adopts the spare
/// (`refund`) or the reservation never spawned (`unreserve`).
#[derive(Default)]
pub(super) struct SpawnBudget {
    pub(super) spawns: std::collections::VecDeque<std::time::Instant>,
    pub(super) all: std::collections::VecDeque<std::time::Instant>,
}

/// The slot of a spare born at `born`: the latest reservation at or before its birth. A later
/// reservation needs a newer ticket, which would have kept this spare from registering.
fn slot_of(slots: &std::collections::VecDeque<std::time::Instant>, born: std::time::Instant) -> Option<usize> {
    slots.iter().rposition(|at| *at <= born)
}

impl SpawnBudget {
    #[cfg(all(test, unix))]
    pub(super) fn holding(slots: impl IntoIterator<Item = std::time::Instant>) -> Self {
        let spawns: std::collections::VecDeque<_> = slots.into_iter().collect();
        Self { all: spawns.clone(), spawns }
    }

    pub(super) fn prune(&mut self, now: std::time::Instant) {
        for slots in [&mut self.spawns, &mut self.all] {
            while slots.front().is_some_and(|at| now.saturating_duration_since(*at) >= SPAWN_WINDOW) {
                slots.pop_front();
            }
        }
    }

    /// Whether a spawn at `now` would fit, without taking it.
    pub(super) fn allows(&mut self, now: std::time::Instant) -> bool {
        self.prune(now);
        self.spawns.len() < SPAWN_CAP && self.all.len() < SPAWN_CEILING
    }

    /// Takes one spawn at `now`, or refuses when either window is full.
    pub(super) fn take(&mut self, now: std::time::Instant) -> bool {
        let allowed = self.allows(now);
        if allowed {
            self.spawns.push_back(now);
            self.all.push_back(now);
        }
        allowed
    }

    /// Gives back the slot of a spare born at `born` that a turn adopted. A slot already out of
    /// the window is not touched.
    pub(super) fn refund(&mut self, born: std::time::Instant) {
        for slots in [&mut self.spawns, &mut self.all] {
            if let Some(slot) = slot_of(slots, born) {
                slots.remove(slot);
            }
        }
    }

    /// Gives back the reservation taken at `at` that never became a process (superseded,
    /// refused or failed before the spawn).
    pub(super) fn unreserve(&mut self, at: std::time::Instant) {
        for slots in [&mut self.spawns, &mut self.all] {
            if let Some(slot) = slots.iter().rposition(|taken| *taken == at) {
                slots.remove(slot);
            }
        }
    }

    /// The spare born at `born` was dropped unused at a reader's pace, or superseded before it
    /// was ready: it leaves the churn cap and stays under the ceiling.
    pub(super) fn settle(&mut self, born: std::time::Instant) {
        if let Some(slot) = slot_of(&self.spawns, born) {
            self.spawns.remove(slot);
        }
    }
}

/// A taken spawn slot not yet a process: dropped on any path that spawns nothing, it gives the
/// slot back (`SpawnBudget::unreserve`). Never dropped with the pool locked.
pub(super) struct Reservation(pub(super) Option<std::time::Instant>);

impl Reservation {
    /// The process started: the slot now belongs to its spare.
    pub(super) fn spawned(mut self) {
        self.0 = None;
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if let Some(at) = self.0.take() {
            pool().budget.unreserve(at);
        }
    }
}

impl std::fmt::Debug for Reservation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Reservation").field(&self.0).finish()
    }
}

impl PartialEq for Reservation {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl Eq for Reservation {}
