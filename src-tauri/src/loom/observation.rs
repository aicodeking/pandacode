//! Only active consumers get deltas. Every fence travels the unconditional
//! control path, even when its world has no consumers.
use super::ir::*;
#[cfg(test)]
use std::collections::BTreeSet;
use std::collections::{BTreeMap, HashMap};

#[derive(Default)]
struct Projection {
    observers: BTreeMap<ConsumerId, Observe>,
    values: HashMap<String, (Revision, Delta)>,
    #[cfg(test)]
    order: BTreeSet<(Revision, String)>,
}

#[derive(Default)]
pub struct ObservationEngine(HashMap<WorldId, Projection>);

#[cfg(test)]
#[derive(Debug)]
pub struct Window {
    pub rows: Vec<Put>,
    pub truncated: bool,
}

pub struct Control {
    pub fence: Fence,
    #[cfg(test)]
    pub catch_up: Option<Window>,
}

impl ObservationEngine {
    pub fn observe(&mut self, request: Observe) {
        self.0
            .entry(request.world.clone())
            .or_default()
            .observers
            .insert(request.consumer.clone(), request);
    }

    #[cfg(test)]
    pub fn remove(&mut self, world: &WorldId, consumer: &ConsumerId) -> Option<Observe> {
        self.0.get_mut(world)?.observers.remove(consumer)
    }

    pub fn interested(&self, world: &WorldId, query: &str) -> bool {
        self.0
            .get(world)
            .is_some_and(|p| p.observers.values().any(|o| o.interest.matches(query)))
    }

    /// Returns None on stale replays. Registration changes and puts are
    /// serialized by the host. No payload copies for hidden worker streams.
    pub fn put(&mut self, put: Put) -> Option<Vec<ConsumerId>> {
        let p = self.0.entry(put.world).or_default();
        if let Some((revision, _)) = p.values.get(&put.key) {
            if *revision >= put.revision {
                return None;
            }
            #[cfg(test)]
            p.order.remove(&(*revision, put.key.clone()));
        }
        let consumers = p
            .observers
            .values()
            .filter(|o| o.interest.matches(&put.key))
            .map(|o| o.consumer.clone())
            .collect();
        #[cfg(test)]
        p.order.insert((put.revision, put.key.clone()));
        let (revision, value) = p
            .values
            .entry(put.key)
            .or_insert((put.revision, Delta::Reduce(0)));
        if revision.0 != put.revision.0 {
            *value = Delta::Reduce(0);
        }
        match (value, put.delta) {
            #[cfg(test)]
            (Delta::Append(text) | Delta::Replace(text), Delta::Append(chunk)) => {
                text.push_str(&chunk)
            }
            (Delta::Reduce(total), Delta::Reduce(n)) => *total = total.saturating_add(n),
            #[cfg(test)]
            (value, delta) => *value = delta,
        }
        *revision = put.revision;
        Some(consumers)
    }

    /// Latest rows first for budgeting, chronological for delivery. The byte
    /// budget includes the key and payload. Never cut inside a UTF-8 scalar.
    #[cfg(test)]
    pub fn window(&self, world: &WorldId, rows: usize, mut bytes: usize) -> Window {
        let mut out = Window {
            rows: Vec::new(),
            truncated: false,
        };
        let Some(p) = self.0.get(world) else {
            return out;
        };
        for (revision, key) in p.order.iter().rev() {
            if out.rows.len() == rows || key.len() > bytes {
                out.truncated = true;
                break;
            }
            bytes -= key.len();
            let delta = match &p.values[key].1 {
                Delta::Reduce(n) if bytes >= 8 => {
                    bytes -= 8;
                    Delta::Reduce(*n)
                }
                Delta::Reduce(_) => {
                    out.truncated = true;
                    break;
                }
                Delta::Append(s) | Delta::Replace(s) => {
                    let mut start = s.len().saturating_sub(bytes);
                    while !s.is_char_boundary(start) {
                        start += 1;
                    }
                    out.truncated |= start != 0;
                    bytes -= s.len() - start;
                    Delta::Replace(s[start..].into())
                }
            };
            out.rows.push(Put {
                world: world.clone(),
                revision: *revision,
                key: key.clone(),
                delta,
            });
            if out.truncated {
                break;
            }
        }
        out.rows.reverse();
        out
    }

    /// Called in causal order at the frontier before accepting further puts.
    pub fn fence(&self, fence: Fence, _rows: usize, _bytes: usize) -> Control {
        Control {
            #[cfg(test)]
            catch_up: (fence.kind == FenceKind::VisibilityFlip)
                .then(|| self.window(&fence.world, _rows, _bytes)),
            fence,
        }
    }

    pub fn retire(&mut self, world: &WorldId) {
        self.0.remove(world);
    }
}
