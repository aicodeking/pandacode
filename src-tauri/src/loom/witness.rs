//! Cache pure results by their complete input and evaluator identity. Hits
//! update recency in O(1). Only eviction scans the bounded set of entries.
use std::collections::HashMap;
use std::hash::Hash;

const MAX_ENTRIES: usize = 256;
const MAX_BYTES: usize = 16 * 1024 * 1024;

struct Entry<V> {
    value: V,
    bytes: usize,
    used: u64,
}

pub struct WitnessStore<K, V> {
    entries: HashMap<K, Entry<V>>,
    bytes: usize,
    clock: u64,
}

impl<K, V> Default for WitnessStore<K, V> {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            bytes: 0,
            clock: 0,
        }
    }
}

impl<K: Eq + Hash + Clone, V> WitnessStore<K, V> {
    pub fn get(&mut self, key: &K) -> Option<&V> {
        let entry = self.entries.get_mut(key)?;
        self.clock += 1;
        entry.used = self.clock;
        Some(&entry.value)
    }

    pub fn insert(&mut self, key: K, value: V, bytes: usize) -> Option<&V> {
        if bytes > MAX_BYTES {
            return None;
        }
        if let Some(previous) = self.entries.remove(&key) {
            self.bytes -= previous.bytes;
        }
        while self.entries.len() >= MAX_ENTRIES || self.bytes + bytes > MAX_BYTES {
            let oldest = self.entries.iter().min_by_key(|(_, e)| e.used)?.0.clone();
            self.bytes -= self.entries.remove(&oldest)?.bytes;
        }
        self.bytes += bytes;
        self.clock += 1;
        let entry = Entry {
            value,
            bytes,
            used: self.clock,
        };
        Some(&self.entries.entry(key).insert_entry(entry).into_mut().value)
    }
}

#[cfg(test)]
#[test]
fn lru_bounds_entries_and_bytes_and_refreshes_on_hits() {
    let mut cache = WitnessStore::default();
    for key in 0..MAX_ENTRIES {
        cache.insert(key, key, 1);
    }
    assert_eq!(cache.get(&0), Some(&0));
    cache.insert(MAX_ENTRIES, MAX_ENTRIES, 1);
    assert_eq!(cache.get(&1), None);
    assert_eq!(cache.get(&0), Some(&0));
    cache.insert(0, 42, MAX_BYTES);
    assert_eq!(cache.entries.len(), 1);
    assert_eq!(cache.get(&0), Some(&42));
    assert!(cache.insert(1, 1, MAX_BYTES + 1).is_none());
    assert_eq!(cache.bytes, MAX_BYTES);
}

#[cfg(test)]
pub use closed_vfs::{DependencyWitness, Snapshot};

#[cfg(test)]
pub(super) mod closed_vfs {
    //! An immutable, explicitly declared snapshot. A missing map key means unknown,
    //! never "absent". Evaluators must access all variable inputs through Recorder.
    use super::WitnessStore;
    use crate::loom::ir::Derive;
    use sha2::{Digest, Sha256};
    use std::collections::BTreeMap;

    type Hash = [u8; 32];

    fn digest(bytes: &[u8]) -> Hash {
        Sha256::digest(bytes).into()
    }

    fn listing(entries: &[String]) -> Hash {
        let mut sha = Sha256::new();
        for entry in entries {
            sha.update((entry.len() as u64).to_le_bytes());
            sha.update(entry.as_bytes());
        }
        sha.finalize().into()
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct ReadWitness(pub String, pub Hash);
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct AbsenceWitness(pub String);
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct DirListingWitness(pub String, pub Hash);
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct EnvWitness(pub String, pub Option<Hash>);

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum DependencyWitness {
        Read(ReadWitness),
        Absent(AbsenceWitness),
        Listing(DirListingWitness),
        Env(EnvWitness),
    }

    enum Node {
        File(Vec<u8>),
        Directory(Vec<String>),
        Absent,
    }

    #[derive(Default)]
    pub struct Snapshot {
        paths: BTreeMap<String, Node>,
        env: BTreeMap<String, Option<String>>,
    }

    impl Snapshot {
        pub fn file(&mut self, path: &str, bytes: Vec<u8>) {
            self.paths.insert(path.into(), Node::File(bytes));
        }
        pub fn absent(&mut self, path: &str) {
            self.paths.insert(path.into(), Node::Absent);
        }
        pub fn directory(&mut self, path: &str, mut names: Vec<String>) {
            names.sort();
            self.paths.insert(path.into(), Node::Directory(names));
        }
        pub fn env(&mut self, key: &str, value: Option<String>) {
            self.env.insert(key.into(), value);
        }
    }

    impl DependencyWitness {
        pub fn holds(&self, target: &Snapshot) -> bool {
            match self {
                Self::Read(ReadWitness(p, h)) => {
                    matches!(target.paths.get(p), Some(Node::File(b)) if digest(b)==*h)
                }
                Self::Absent(AbsenceWitness(p)) => {
                    matches!(target.paths.get(p), Some(Node::Absent))
                }
                Self::Listing(DirListingWitness(p, h)) => {
                    matches!(target.paths.get(p), Some(Node::Directory(d)) if listing(d)==*h)
                }
                Self::Env(EnvWitness(k, h)) => target
                    .env
                    .get(k)
                    .is_some_and(|v| v.as_ref().map(|s| digest(s.as_bytes())) == *h),
            }
        }
    }

    pub struct Recorder<'a> {
        source: &'a Snapshot,
        witnesses: Vec<DependencyWitness>,
        closed: bool,
    }

    impl<'a> Recorder<'a> {
        pub fn read(&mut self, path: &str) -> Option<&'a [u8]> {
            match self.source.paths.get(path) {
                Some(Node::File(b)) => {
                    self.witnesses
                        .push(DependencyWitness::Read(ReadWitness(path.into(), digest(b))));
                    Some(b)
                }
                Some(Node::Absent) => {
                    self.witnesses
                        .push(DependencyWitness::Absent(AbsenceWitness(path.into())));
                    None
                }
                _ => {
                    self.closed = false;
                    None
                }
            }
        }

        pub fn list(&mut self, path: &str) -> Option<&'a [String]> {
            match self.source.paths.get(path) {
                Some(Node::Directory(d)) => {
                    self.witnesses
                        .push(DependencyWitness::Listing(DirListingWitness(
                            path.into(),
                            listing(d),
                        )));
                    Some(d)
                }
                Some(Node::Absent) => {
                    self.witnesses
                        .push(DependencyWitness::Absent(AbsenceWitness(path.into())));
                    None
                }
                _ => {
                    self.closed = false;
                    None
                }
            }
        }

        pub fn env(&mut self, key: &str) -> Option<&'a str> {
            let Some(v) = self.source.env.get(key) else {
                self.closed = false;
                return None;
            };
            self.witnesses.push(DependencyWitness::Env(EnvWitness(
                key.into(),
                v.as_ref().map(|s| digest(s.as_bytes())),
            )));
            v.as_deref()
        }
    }

    pub struct CertifiedResult<T> {
        pub value: T,
        pub witnesses: Vec<DependencyWitness>,
        derivation: Derive,
    }

    impl<T> WitnessStore<(String, String), CertifiedResult<T>> {
        pub fn certify(
            &mut self,
            task: &Derive,
            source: &Snapshot,
            evaluate: impl FnOnce(&mut Recorder<'_>) -> T,
        ) -> Option<&CertifiedResult<T>> {
            if !task.effect.speculative() {
                return None;
            }
            let mut recorder = Recorder {
                source,
                witnesses: Vec::new(),
                closed: true,
            };
            let value = evaluate(&mut recorder);
            if !recorder.closed {
                return None;
            }
            let key = (task.query.clone(), task.evaluator.clone());
            let entry = CertifiedResult {
                value,
                witnesses: recorder.witnesses,
                derivation: task.clone(),
            };
            self.insert(key, entry, 0)
        }

        pub fn reuse(&mut self, task: &Derive, target: &Snapshot) -> Option<&T> {
            let entry = self.get(&(task.query.clone(), task.evaluator.clone()))?;
            (entry.derivation.effect == task.effect
                && entry.derivation.dependencies == task.dependencies
                && entry.witnesses.iter().all(|w| w.holds(target)))
            .then_some(&entry.value)
        }
    }
}
