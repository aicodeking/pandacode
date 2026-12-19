//! Component radix index for one checkout. Build from holders (running,
//! waiting and parked). A revision identifies both membership and scope.
//! Rebuild after a revision change; a stale query must never grant admission.
use std::{cell::Cell, collections::HashMap};

const MAX_NODES: usize = 16_384; // includes the root
const MAX_PATH_COMPONENTS: usize = 64;

#[derive(Debug)]
pub struct Reservation {
    id: String,
    parent: Option<String>,
    read_only: bool,
    paths: Vec<String>,
    over_budget: bool,
}
impl Reservation {
    /// Takes already validated checkout-relative scopes, as in architect::validate_files.
    pub fn new(id: &str, parent: Option<&str>, read_only: bool, files: &[String]) -> Self {
        // Check before allocating normalized copies, even for a query that
        // would miss on its first component. Never truncate a reservation.
        // Count shared prefixes conservatively so even a wide candidate
        // needs no scratch trie to determine whether it fits.
        let mut components = 1; // root
        let over_budget = files.len() >= MAX_NODES
            || files.iter().any(|s| {
                let depth = s
                    .trim_end_matches('/')
                    .split('/')
                    .take(MAX_PATH_COMPONENTS + 1)
                    .count();
                components += depth;
                depth > MAX_PATH_COMPONENTS || components > MAX_NODES
            });
        Self {
            id: id.into(),
            parent: parent.map(str::to_owned),
            read_only,
            paths: if over_budget || read_only {
                Vec::new()
            } else {
                files
                    .iter()
                    .map(|s| s.trim_end_matches('/').to_lowercase())
                    .collect()
            },
            over_budget,
        }
    }

    fn excludes(&self, other: &Self) -> bool {
        self.id == other.id
            || self.parent.as_ref() == Some(&other.id)
            || other.parent.as_ref() == Some(&self.id)
    }
}

#[derive(Default)]
struct Node {
    children: HashMap<String, usize>,
    exact: Vec<usize>,
    subtree: Vec<usize>,
}
impl Node {
    fn record(&mut self, worker: usize) {
        // Reservations are inserted in order, one worker at a time.
        if self.subtree.last() != Some(&worker) {
            self.subtree.push(worker);
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct StaleRevision;

pub struct RadixScheduler {
    revision: u64,
    // A failed insertion can leave partial postings. All future operations
    // (including shared lookups during the wave) must use the scan instead.
    overflowed: Cell<bool>,
    paths: usize,
    workers: Vec<Reservation>,
    // Arena indices avoid recursive destruction for deeply nested paths.
    nodes: Vec<Node>,
}
impl RadixScheduler {
    pub fn new(revision: u64, holders: impl IntoIterator<Item = Reservation>) -> Self {
        let mut index = Self {
            revision,
            overflowed: Cell::new(false),
            paths: 0,
            workers: Vec::new(),
            nodes: vec![Node::default()],
        };
        for holder in holders {
            if index.reserve(holder).is_err() {
                break;
            }
        }
        index
    }

    fn check_budget(&self, exceeded: bool) -> Result<(), StaleRevision> {
        if exceeded || self.overflowed.get() {
            self.overflowed.set(true);
            return Err(StaleRevision);
        }
        Ok(())
    }

    /// Record a newly admitted holder during a batch on this revision.
    pub fn reserve(&mut self, mut holder: Reservation) -> Result<(), StaleRevision> {
        self.check_budget(holder.over_budget)?;
        if holder.read_only {
            return Ok(());
        }
        // Duplicate scopes and whole-checkout holders consume postings even
        // without new nodes. Bound these independently of the arena.
        self.paths += holder.paths.len().max(1);
        self.check_budget(self.paths > MAX_NODES)?;
        let worker = self.workers.len();
        self.nodes[0].record(worker);
        if holder.paths.is_empty() {
            self.nodes[0].exact.push(worker);
        }
        for path in &holder.paths {
            let mut node = 0;
            for component in path.split('/') {
                node = match self.nodes[node].children.get(component) {
                    Some(&existing) => existing,
                    None => {
                        let next = self.nodes.len();
                        self.check_budget(next >= MAX_NODES)?;
                        self.nodes.push(Node::default());
                        self.nodes[node].children.insert(component.into(), next);
                        next
                    }
                };
                self.nodes[node].record(worker);
            }
            self.nodes[node].exact.push(worker);
        }
        // Lookups only need holder identity and parent after indexing.
        holder.paths = Vec::new();
        self.workers.push(holder);
        Ok(())
    }

    /// Preserve the first blocker in team order, independent of candidate path order.
    pub fn conflict(
        &self,
        revision: u64,
        candidate: &Reservation,
    ) -> Result<Option<&str>, StaleRevision> {
        self.check_budget(candidate.over_budget)?;
        if self.revision != revision {
            return Err(StaleRevision);
        }
        if candidate.read_only {
            return Ok(None);
        }
        let first = |list: &[usize]| {
            list.iter()
                .copied()
                .find(|&i| !candidate.excludes(&self.workers[i]))
        };
        let mut result = if candidate.paths.is_empty() {
            first(&self.nodes[0].subtree)
        } else {
            None
        };
        'path: for path in &candidate.paths {
            let mut node = &self.nodes[0];
            for component in path.split('/') {
                if let Some(i) = first(&node.exact) {
                    result = Some(result.map_or(i, |prev| prev.min(i)));
                }
                let Some(&next) = node.children.get(component) else {
                    continue 'path;
                };
                node = &self.nodes[next];
            }
            if let Some(i) = first(&node.subtree) {
                result = Some(result.map_or(i, |prev| prev.min(i)));
            }
        }
        Ok(result.map(|i| self.workers[i].id.as_str()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reservation(id: &str, parent: Option<&str>, read: bool, files: &[&str]) -> Reservation {
        Reservation::new(
            id,
            parent,
            read,
            &files.iter().map(|&s| s.into()).collect::<Vec<_>>(),
        )
    }

    #[test]
    fn scoped_holders_and_revision_invalidation() {
        let mut index = RadixScheduler::new(
            7,
            [
                reservation("parent", None, false, &["SRC/"]),
                reservation("reader", None, true, &[]),
            ],
        );
        let child = reservation("child", Some("parent"), false, &["src/a"]);
        assert_eq!(index.conflict(8, &child), Err(StaleRevision));
        assert_eq!(index.conflict(7, &child), Ok(None));
        index.reserve(child).unwrap();
        assert_eq!(
            index.conflict(
                7,
                &reservation("sibling", Some("parent"), false, &["src/a/b"])
            ),
            Ok(Some("child"))
        );
        assert_eq!(
            index.conflict(7, &reservation("parent", None, false, &[])),
            Ok(None)
        );
        assert_eq!(
            index.conflict(7, &reservation("next", None, false, &["srcx"])),
            Ok(None)
        );
        assert_eq!(
            index.conflict(7, &reservation("next", None, true, &[])),
            Ok(None)
        );
        assert_eq!(
            index.conflict(7, &reservation("next", None, false, &[])),
            Ok(Some("parent"))
        );
    }

    #[test]
    fn depth_and_width_budgets_invalidate_even_partial_indexes() {
        let allowed = vec!["d"; MAX_PATH_COMPONENTS].join("/");
        let deep = format!("{allowed}/extra");
        let candidate = reservation("next", None, false, &["other"]);
        let index = RadixScheduler::new(1, [reservation("ok", None, false, &[&allowed])]);
        assert_eq!(index.conflict(1, &candidate), Ok(None));
        assert_eq!(
            index.conflict(1, &reservation("deep", None, false, &[&deep])),
            Err(StaleRevision)
        );
        assert_eq!(index.conflict(1, &candidate), Err(StaleRevision));

        let index = RadixScheduler::new(1, [reservation("deep", None, false, &[&deep])]);
        assert_eq!(index.nodes.len(), 1);
        assert_eq!(index.conflict(1, &candidate), Err(StaleRevision));

        let wide: Vec<_> = (1..MAX_NODES).map(|i| format!("path{i}")).collect();
        let mut too_wide = wide.clone();
        too_wide.push("extra".into());
        let index = RadixScheduler::new(1, []);
        let query = Reservation::new("query", None, false, &too_wide);
        assert!(query.paths.is_empty());
        assert_eq!(index.conflict(1, &query), Err(StaleRevision));
        assert_eq!(index.conflict(1, &candidate), Err(StaleRevision));

        let mut index = RadixScheduler::new(1, [Reservation::new("wide", None, false, &wide)]);
        assert_eq!(index.nodes.len(), MAX_NODES);
        assert_eq!(index.conflict(1, &candidate), Ok(None));
        assert_eq!(index.reserve(candidate), Err(StaleRevision));
        assert_eq!(index.nodes.len(), MAX_NODES);
        assert_eq!(index.nodes.capacity(), MAX_NODES);
        assert_eq!(
            index.conflict(1, &reservation("any", None, false, &[])),
            Err(StaleRevision)
        );
        assert_eq!(
            index.reserve(reservation("more", None, false, &["more"])),
            Err(StaleRevision)
        );
        assert_eq!(index.nodes.len(), MAX_NODES);
    }

    #[test]
    fn radix_matches_nested_scope_checks() {
        let paths = [
            "src",
            "src/a",
            "src/ab",
            "Src/A/B",
            "src/",
            "Ä",
            "ä/[slug]",
            "d",
            "d/e",
            "d/e/f",
            "tests",
            "X/β",
        ];
        let mut rng = super::super::sim_runtime::SplitMix64(29);
        let mut make = |i: usize| {
            let len = (rng.next_u64() % 5) as usize;
            let files = (0..len)
                .map(|_| paths[rng.next_u64() as usize % paths.len()].to_owned())
                .collect::<Vec<_>>();
            (
                format!("w{i}"),
                (i % 3 == 1).then(|| format!("w{}", i - 1)),
                rng.next_u64().is_multiple_of(4),
                files,
            )
        };
        for size in 0..40 {
            let workers = (0..size).map(&mut make).collect::<Vec<_>>();
            let index = RadixScheduler::new(
                3,
                workers.iter().map(|(id, parent, ro, files)| {
                    Reservation::new(id, parent.as_deref(), *ro, files)
                }),
            );
            for i in 0..80 {
                let (id, parent, ro, files) = make(i);
                let expected = workers
                    .iter()
                    .find(|(other, p, read, held)| {
                        !ro && !read
                            && *other != id
                            && p.as_ref() != Some(&id)
                            && parent.as_ref() != Some(other)
                            && (files.is_empty()
                                || held.is_empty()
                                || files.iter().any(|a| {
                                    held.iter().any(|b| {
                                        let a =
                                            format!("{}/", a.trim_end_matches('/').to_lowercase());
                                        let b =
                                            format!("{}/", b.trim_end_matches('/').to_lowercase());
                                        a.starts_with(&b) || b.starts_with(&a)
                                    })
                                }))
                    })
                    .map(|w| w.0.as_str());
                let candidate = Reservation::new(&id, parent.as_deref(), ro, &files);
                assert_eq!(
                    index.conflict(3, &candidate).unwrap(),
                    expected,
                    "{candidate:?}"
                );
            }
        }
    }
}
