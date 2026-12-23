//! Deterministic virtual-time simulation and causal trace reduction. No threads,
//! wall clock, random hash iteration, filesystem or platform RNG in replay.
use super::state_machine::*;
use super::stream_pages::StreamPageDeque;
use std::collections::BTreeSet;

pub struct SplitMix64(pub u64);
impl SplitMix64 {
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut x = self.0;
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
        x ^ (x >> 31)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Worker(WorkerEvent),
    Delta { offset: usize, text: &'static str },
    Seal(usize),
    PartialWrite(usize),
    Crash,
    RendererDeath,
    Rehydrate,
    Checkpoint,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    id: usize,
    dependencies: Vec<usize>,
    at: u64,
    generation: u64,
    action: Action,
}

pub struct SimRuntime {
    clock: u64,
    generation: u64,
    worker: WorkerState,
    live: LiveTextState,
    // Durable bytes, including an optional torn suffix above the commit watermark.
    journal: Vec<u8>,
    committed: usize,
    renderer: Option<StreamPageDeque>,
    terminals: usize,
}
const TAIL: usize = 37;

impl Default for SimRuntime {
    fn default() -> Self {
        Self {
            clock: 0,
            generation: 0,
            worker: WorkerState::Queued,
            live: LiveTextState::Open,
            journal: Vec::new(),
            committed: 0,
            renderer: Some(StreamPageDeque::new(TAIL)),
            terminals: 0,
        }
    }
}

impl SimRuntime {
    pub fn schedule(seed: u64) -> Vec<Step> {
        use Action::*;
        let mut rng = SplitMix64(seed);
        let mut queue = Vec::new();
        let mut enqueue = |at, generation, action, dependencies: &[usize], tie: u64| {
            let id = queue.len();
            queue.push((
                tie,
                Step {
                    id,
                    dependencies: dependencies.to_vec(),
                    at,
                    generation,
                    action,
                },
            ));
            id
        };
        let start = enqueue(0, 0, Worker(WorkerEvent::Start), &[], 0);
        let mut parent = start;
        let mut cursor = 0;
        let mut generation = 0;
        let mut tick = 1;
        for _ in 0..24 {
            let pieces = ["é", "delta", "🌎", "\n", "⚙️", "漢字", "\r\n", "🦀!"];
            let text = pieces[rng.next_u64() as usize % pieces.len()];
            let delta = Delta {
                offset: cursor,
                text,
            };
            // Delivery races with a gap, duplicates, loss of the consumer and
            // a lifecycle event. Ties are seeded, with stable IDs as fallback.
            enqueue(
                tick,
                generation,
                Delta {
                    offset: cursor + 100,
                    text,
                },
                &[parent],
                rng.next_u64(),
            );
            let write = enqueue(tick, generation, delta, &[parent], rng.next_u64());
            enqueue(tick + 1, generation, delta, &[write], rng.next_u64());
            let event = [WorkerEvent::Wait, WorkerEvent::Resume, WorkerEvent::Park]
                [rng.next_u64() as usize % 3];
            enqueue(tick, generation, Worker(event), &[start], rng.next_u64());
            if rng.next_u64().is_multiple_of(3) {
                let death = enqueue(tick, generation, RendererDeath, &[start], rng.next_u64());
                enqueue(tick + 1, generation, Rehydrate, &[death], rng.next_u64());
            }
            cursor += text.encode_utf16().count();
            parent = write;
            if rng.next_u64().is_multiple_of(4) {
                let torn = enqueue(
                    tick + 1,
                    generation,
                    PartialWrite(1 + (rng.next_u64() % 3) as usize),
                    &[write],
                    rng.next_u64(),
                );
                parent = enqueue(tick + 2, generation, Crash, &[torn], 0);
                enqueue(
                    tick + 3,
                    generation,
                    Worker(WorkerEvent::Fail),
                    &[parent],
                    rng.next_u64(),
                );
                enqueue(
                    tick + 3,
                    generation,
                    Delta {
                        offset: cursor,
                        text: "stale",
                    },
                    &[parent],
                    rng.next_u64(),
                );
                generation += 1;
            }
            tick += 4;
        }
        let seal = enqueue(tick, generation, Seal(cursor), &[parent], 0);
        let mut terminals = Vec::new();
        for event in [
            WorkerEvent::Complete,
            WorkerEvent::Cancel,
            WorkerEvent::Fail,
        ] {
            terminals.push(enqueue(
                tick + 1,
                generation,
                Worker(event),
                &[seal],
                rng.next_u64(),
            ));
        }
        enqueue(
            tick + 1,
            generation,
            Delta {
                offset: cursor,
                text: "late",
            },
            &[seal],
            rng.next_u64(),
        );
        // Losing the acknowledgement after commit must not let a fresh
        // generation finish this same assignment twice.
        let restart = enqueue(tick + 2, generation, Crash, &terminals, 0);
        let retry = enqueue(
            tick + 3,
            generation + 1,
            Worker(WorkerEvent::Complete),
            &[restart],
            0,
        );
        enqueue(tick + 4, generation + 1, Checkpoint, &[retry], 0);
        queue.sort_unstable_by_key(|(tie, step)| (step.at, *tie, step.id));
        queue.into_iter().map(|(_, step)| step).collect()
    }

    fn text(&self) -> &str {
        std::str::from_utf8(&self.journal[..self.committed]).unwrap()
    }

    fn restore(&mut self) {
        let mut pages = StreamPageDeque::new(TAIL);
        pages.append(self.text());
        self.renderer = Some(pages);
    }

    pub fn replay(trace: &[Step]) -> Result<Self, &'static str> {
        let mut sim = Self::default();
        for step in trace {
            sim.advance(step)?;
        }
        Ok(sim)
    }

    fn advance(&mut self, step: &Step) -> Result<(), &'static str> {
        use Action::*;
        if step.at < self.clock {
            return Err("time reversed");
        }
        self.clock = step.at;
        let cursor = self.text().encode_utf16().count();
        let ctx = Context {
            generation: self.generation,
            event_generation: step.generation,
            ready: true,
            cursor,
            offset: cursor,
        };
        let stale = ctx.generation != ctx.event_generation;
        match step.action {
            Worker(event) => {
                if let Decision::Commit {
                    next,
                    effect,
                    after_commit,
                    ..
                } = self.worker.reduce(event, ctx)
                {
                    if stale {
                        return Err("stale worker commit");
                    }
                    self.worker = next;
                    if effect == Effect::Finish {
                        if after_commit != AfterCommit::Notify {
                            return Err("missing terminal notification");
                        }
                        self.terminals += 1;
                        if self.terminals > 1 {
                            return Err("duplicate terminal outcome");
                        }
                    }
                }
            }
            Delta { offset, .. } | Seal(offset) => {
                let (event, text) = match step.action {
                    Delta { text, .. } => (LiveTextEvent::Delta, text),
                    _ => (LiveTextEvent::Seal, ""),
                };
                let decision = self.live.reduce(event, Context { offset, ..ctx });
                let expected = !stale && offset == cursor && self.live == LiveTextState::Open;
                if let Decision::Commit { next, effect, .. } = decision {
                    if stale {
                        return Err("stale text commit");
                    }
                    if !expected {
                        return Err("gap, duplicate or post-seal append");
                    }
                    if event == LiveTextEvent::Delta {
                        if effect != Effect::Append {
                            return Err("missing append effect");
                        }
                        self.journal.truncate(self.committed);
                        self.journal.extend_from_slice(text.as_bytes());
                        self.committed = self.journal.len();
                        if let Some(pages) = &mut self.renderer {
                            if pages.append(text) != offset {
                                return Err("noncontiguous delivery");
                            }
                        }
                    }
                    self.live = next;
                } else if expected {
                    return Err("dropped contiguous text");
                }
            }
            PartialWrite(len) => self.journal.extend_from_slice(&"🌏".as_bytes()[..len]),
            Crash => {
                self.generation += 1;
                self.journal.truncate(self.committed);
                self.renderer = None;
                self.restore();
            }
            RendererDeath => self.renderer = None,
            Rehydrate => self.restore(),
            Checkpoint => {
                if self.terminals != 1
                    || self.live != LiveTextState::Sealed
                    || self.renderer.is_none()
                {
                    return Err("unfinished schedule");
                }
            }
        }
        if let Some(pages) = &self.renderer {
            let reference = self.text();
            let head = reference.ceil_char_boundary(reference.len().saturating_sub(TAIL));
            if pages.utf16_end() != reference.encode_utf16().count()
                || pages.utf16_offset() != reference[..head].encode_utf16().count()
                || pages.flatten(TAIL) != reference[head..]
            {
                return Err("renderer did not converge");
            }
        }
        Ok(())
    }
}

/// Remove ranges plus their transitive dependants. IDs survive shrinking.
/// Repeat down to one-step deletions, retaining only the original failure.
pub fn minimize(trace: &[Step], mut fails: impl FnMut(&[Step]) -> bool) -> Vec<Step> {
    let mut best = trace.to_vec();
    let mut width = best.len();
    while width > 0 {
        let mut start = 0;
        while start < best.len() {
            let mut kept = BTreeSet::new();
            let reduced = best
                .iter()
                .enumerate()
                .filter_map(|(i, step)| {
                    if (start..start + width).contains(&i)
                        || step.dependencies.iter().any(|id| !kept.contains(id))
                    {
                        return None;
                    }
                    kept.insert(step.id);
                    Some(step.clone())
                })
                .collect::<Vec<_>>();
            if fails(&reduced) {
                best = reduced;
                start = 0;
            } else {
                start += width;
            }
        }
        width /= 2;
    }
    best
}

#[test]
fn deterministic_fault_schedules_converge() {
    for seed in 0..1024 {
        let trace = SimRuntime::schedule(seed);
        let verify = |trace: &[Step]| SimRuntime::replay(trace).map(|_| ());
        if let Err(reason) = verify(&trace) {
            let minimal = minimize(&trace, |short| verify(short) == Err(reason));
            panic!("seed {seed}: {reason}: {minimal:?}");
        }
    }
}

#[test]
fn shrinking_preserves_causal_ancestors_and_replays_the_failure() {
    let trace = SimRuntime::schedule(17);
    assert_eq!(trace, SimRuntime::schedule(17));
    let fails = |s: &[Step]| s.iter().any(|x| x.action == Action::Crash);
    let reduced = minimize(&trace, fails);
    assert!(fails(&reduced));
    assert!(reduced.len() < trace.len());
    let mut prior = BTreeSet::new();
    for step in &reduced {
        assert!(step.dependencies.iter().all(|id| prior.contains(id)));
        prior.insert(step.id);
    }
    assert_eq!(
        reduced.iter().filter(|s| s.action == Action::Crash).count(),
        1
    );
    assert!(matches!(reduced.last().unwrap().action, Action::Crash));
    assert!(SimRuntime::replay(&reduced).is_ok());
}
