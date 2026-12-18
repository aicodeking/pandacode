//! Admission is in bounded work units. Reserving the full speculative cost
//! before dispatch bounds waste even when every in-flight job is discarded.
use super::ir::{Deadline, Derive, WorldId};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum AttentionTier {
    VisibleThread,
    PendingApprovalOrFence,
    WriteFenceWorker,
    InterferenceOverlap,
    HiddenWorker,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Invalidation,
    Demand,
    Speculation,
}

#[derive(Clone, Debug)]
pub struct CancellationToken(Arc<AtomicBool>);
impl CancellationToken {
    pub fn cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

#[derive(Clone, Debug)]
pub struct Job {
    pub id: u64,
    pub task: Derive,
    pub direction: Direction,
    pub tier: AttentionTier,
    pub deadline: Deadline,
    pub units: u64,
    pub token: CancellationToken,
}

type Priority = (AttentionTier, Deadline, u64);

impl Job {
    fn priority(&self) -> Priority {
        (self.tier, self.deadline, self.id)
    }
}

#[derive(Default)]
pub struct Scheduler {
    next_id: u64,
    queue: BTreeSet<Priority>,
    active: BTreeMap<u64, Job>,
    // Index both the produced query and each input. A put in a busy hidden
    // stream should touch only jobs subscribed to that world and key.
    affected: HashMap<WorldId, HashMap<String, BTreeSet<u64>>>,
    // Nine useful units buy one potentially wasted unit. Credits are reserved
    // even for queued jobs and refunded if cancelled before dispatch.
    credit: u128,
}

impl Scheduler {
    pub fn schedule(
        &mut self,
        task: Derive,
        direction: Direction,
        tier: AttentionTier,
        deadline: Deadline,
        units: u64,
    ) -> Option<u64> {
        let id = self.next_id.checked_add(1)?;
        if units == 0 {
            return None;
        }
        if direction == Direction::Speculation {
            if !task.effect.speculative() {
                return None;
            }
            self.credit = self.credit.checked_sub(9 * units as u128)?;
        }
        self.next_id = id;
        let job = Job {
            id,
            task,
            direction,
            tier,
            deadline,
            units,
            token: CancellationToken(Arc::new(AtomicBool::new(false))),
        };
        let index = self.affected.entry(job.task.world.clone()).or_default();
        for key in std::iter::once(&job.task.query).chain(&job.task.dependencies) {
            index.entry(key.clone()).or_default().insert(id);
        }
        self.queue.insert(job.priority());
        self.active.insert(id, job);
        Some(id)
    }

    pub fn dispatch(&mut self) -> Option<Job> {
        let (_, _, id) = self.queue.pop_first()?;
        self.active.get(&id).cloned()
    }

    /// The executor checks the token between work units and must get true here
    /// before publishing. A revoked or still-queued job can never commit.
    pub fn finish(&mut self, id: u64, useful: bool) -> bool {
        let Some(job) = self.active.get(&id) else {
            return false;
        };
        if self.queue.contains(&job.priority()) {
            return false;
        }
        if useful {
            let multiplier = if job.direction == Direction::Speculation {
                10
            } else {
                1
            };
            self.credit = self.credit.saturating_add(multiplier * job.units as u128);
        }
        self.remove(id);
        useful
    }

    pub fn cancel(&mut self, id: u64) -> bool {
        let Some(job) = self.remove(id) else {
            return false;
        };
        job.token.0.store(true, Ordering::Release);
        if self.queue.remove(&job.priority()) && job.direction == Direction::Speculation {
            self.credit = self.credit.saturating_add(9 * job.units as u128);
        }
        true
    }

    fn remove(&mut self, id: u64) -> Option<Job> {
        let job = self.active.remove(&id)?;
        let world = &job.task.world;
        let index = self.affected.get_mut(world).unwrap();
        for key in std::iter::once(&job.task.query).chain(&job.task.dependencies) {
            if let Some(ids) = index.get_mut(key) {
                ids.remove(&id);
                if ids.is_empty() {
                    index.remove(key);
                }
            }
        }
        if index.is_empty() {
            self.affected.remove(world);
        }
        Some(job)
    }

    /// Forward through transitive dependencies, including cycles.
    pub fn invalidate(&mut self, world: &WorldId, key: &str) -> usize {
        let Some(index) = self.affected.get(world) else {
            return 0;
        };
        if !index.contains_key(key) {
            return 0;
        }
        let mut pending = vec![key];
        let mut seen = HashSet::new();
        let mut ids = BTreeSet::new();
        while let Some(input) = pending.pop() {
            if !seen.insert(input) {
                continue;
            }
            for &id in index.get(input).into_iter().flatten() {
                if ids.insert(id) {
                    pending.push(&self.active[&id].task.query);
                }
            }
        }
        let count = ids.len();
        for id in ids {
            self.cancel(id);
        }
        count
    }

    /// Walk backwards from live consumers and non-erasable jobs. A shared
    /// prerequisite survives until the last dependent loses interest.
    pub fn erase_demand(&mut self, world: &WorldId, interested: impl Fn(&str) -> bool) -> usize {
        let Some(index) = self.affected.get(world) else {
            return 0;
        };
        let mut pending = Vec::new();
        let mut demand = Vec::new();
        for job in self.active.values().filter(|j| &j.task.world == world) {
            let erasable = job.direction == Direction::Demand && job.task.effect.speculative();
            if !erasable || interested(&job.task.query) {
                pending.push(&job.task.query);
            }
            if erasable {
                demand.push(job.id);
            }
        }
        let mut live = HashSet::new();
        while let Some(query) = pending.pop() {
            if !live.insert(query) {
                continue;
            }
            for id in index.get(query).into_iter().flatten() {
                let task = &self.active[id].task;
                if &task.query == query {
                    pending.extend(&task.dependencies);
                }
            }
        }
        demand.retain(|id| !live.contains(&self.active[id].task.query));
        let count = demand.len();
        for id in demand {
            self.cancel(id);
        }
        count
    }
}
