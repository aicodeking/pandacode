use super::ir::WorldId;
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IntentKind {
    PendingWrite,
    LandedEdit,
}

#[derive(Default)]
pub struct InterferenceLattice {
    by_path: HashMap<String, BTreeMap<WorldId, IntentKind>>,
    by_world: HashMap<WorldId, BTreeSet<String>>,
}

impl InterferenceLattice {
    /// A landed edit remains a conflict until the world is retired.
    pub fn record(&mut self, world: &WorldId, path: &str, intent: IntentKind) {
        self.by_world
            .entry(world.clone())
            .or_default()
            .insert(path.into());
        let current = self
            .by_path
            .entry(path.into())
            .or_default()
            .entry(world.clone())
            .or_insert(intent);
        if intent == IntentKind::LandedEdit {
            *current = intent;
        }
    }

    /// Paths are canonical workspace-relative keys. Visit only matching buckets.
    pub fn overlaps<'a>(
        &'a self,
        world: &'a WorldId,
        paths: impl IntoIterator<Item = &'a str> + 'a,
    ) -> impl Iterator<Item = (&'a str, &'a WorldId, IntentKind)> + 'a {
        paths.into_iter().flat_map(move |path| {
            self.by_path
                .get(path)
                .into_iter()
                .flatten()
                .filter(move |(id, _)| *id != world)
                .map(move |(id, kind)| (path, id, *kind))
        })
    }

    /// The last pending tool withdrew this path. Keep any prior landed edit.
    pub fn clear_pending(&mut self, world: &WorldId, path: &str) -> bool {
        let Some(bucket) = self.by_path.get_mut(path) else { return false };
        if bucket.get(world) != Some(&IntentKind::PendingWrite) {
            return false;
        }
        bucket.remove(world);
        if bucket.is_empty() {
            self.by_path.remove(path);
        }
        if let Some(keys) = self.by_world.get_mut(world) {
            keys.remove(path);
            if keys.is_empty() {
                self.by_world.remove(world);
            }
        }
        true
    }

    pub fn retire(&mut self, world: &WorldId) {
        for path in self.by_world.remove(world).into_iter().flatten() {
            if let Some(bucket) = self.by_path.get_mut(&path) {
                bucket.remove(world);
                if bucket.is_empty() {
                    self.by_path.remove(&path);
                }
            }
        }
    }
}
