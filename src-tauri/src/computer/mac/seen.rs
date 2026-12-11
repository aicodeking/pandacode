//! What each (session, app) remembers between reads: refs, the last tree and its web areas.
//! One lock per session and app, so indexing a big read never holds up another session; the
//! shared map is locked only to find or add an entry.
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
};

use super::ax::Element;
use super::{baseline, WebAreas};
use crate::computer::tree::{self, Line, Node, Refs};

pub(super) struct Seen {
    pub refs: Refs<Element>,
    pub last: Arc<Vec<Line>>,
    /// `last` was a partial read (its deadline cut it): diffs compare only what both saw.
    pub last_partial: bool,
    /// Each element read → its nearest AXWebArea when read (None: not inside a web page), so
    /// an action re-checks one URL instead of walking up the tree.
    pub areas: HashMap<Element, Option<Element>>,
    /// The node tree of the last remembered read, when it was whole (`Read::tree`).
    pub tree: Option<baseline::Kept>,
    /// The web areas of the last remembered read, when it saw the whole window (`Read::areas`).
    pub web: Option<WebAreas>,
}

struct Slot {
    /// `TICK` at the last use, for the eviction; read without the slot's lock.
    used: AtomicU64,
    seen: Mutex<Seen>,
}

/// More remembered elements than this before a read and `Seen::areas` is emptied (an element
/// missing from it is checked by walking up instead).
const MAX_AREAS: usize = 5_000;
/// (session, app) pairs remembered; the least recently used goes first. ~3-4 MB each at most.
pub(super) const MAX_SEEN: usize = 16;

type Map = HashMap<(String, String), Arc<Slot>>;
static SEEN: Mutex<Option<Map>> = Mutex::new(None);
static TICK: AtomicU64 = AtomicU64::new(0);

fn map() -> std::sync::MutexGuard<'static, Option<Map>> {
    SEEN.lock().unwrap_or_else(|p| p.into_inner())
}

fn key(session: &str, bundle: &str) -> (String, String) {
    (session.to_string(), bundle.to_string())
}

/// `f` on the remembered state of (session, bundle), if any; `touch` counts it as a use.
pub(super) fn with<R>(session: &str, bundle: &str, touch: bool, f: impl FnOnce(&mut Seen) -> R) -> Option<R> {
    let slot = map().as_ref()?.get(&key(session, bundle)).cloned()?;
    if touch {
        slot.used.store(TICK.fetch_add(1, Ordering::Relaxed), Ordering::Relaxed);
    }
    let mut seen = slot.seen.lock().unwrap_or_else(|p| p.into_inner());
    Some(f(&mut seen))
}

/// `with`, making the entry (evicting the least recently used past `MAX_SEEN`) when there is
/// none. The shared map is released before the entry is locked.
pub(super) fn with_new<R>(session: &str, bundle: &str, f: impl FnOnce(&mut Seen) -> R) -> R {
    let slot = slot_in(map().get_or_insert_with(HashMap::new), key(session, bundle), MAX_SEEN);
    let mut seen = slot.seen.lock().unwrap_or_else(|p| p.into_inner());
    f(&mut seen)
}

/// The entry for `key` in `map`, made when missing (the least recently used let go past
/// `cap`), counted as a use.
fn slot_in(map: &mut Map, key: (String, String), cap: usize) -> Arc<Slot> {
    if !map.contains_key(&key) {
        tree::evict_oldest(map, cap, |slot| slot.used.load(Ordering::Relaxed));
    }
    let fresh = || Arc::new(Slot { used: AtomicU64::new(0), seen: Mutex::new(Seen { refs: Refs::default(), last: Arc::default(), last_partial: false, areas: HashMap::new(), tree: None, web: None }) });
    let slot = map.entry(key).or_insert_with(fresh).clone();
    slot.used.store(TICK.fetch_add(1, Ordering::Relaxed), Ordering::Relaxed);
    slot
}

/// Records the nearest web area of `node` and everything under it, emptying the map first
/// once it holds `MAX_AREAS`.
pub(super) fn note_areas(node: &Node<Element>, areas: &mut HashMap<Element, Option<Element>>) {
    if areas.len() >= MAX_AREAS {
        areas.clear();
    }
    note_areas_under(node, None, areas);
}
fn note_areas_under(node: &Node<Element>, area: Option<&Element>, areas: &mut HashMap<Element, Option<Element>>) {
    let area = if node.role == "AXWebArea" { Some(&node.key) } else { area };
    areas.insert(node.key.clone(), area.cloned());
    for child in &node.children {
        note_areas_under(child, area, areas);
    }
}

/// Forgets every session's state.
pub(super) fn forget_all() {
    map().take();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn at_most_sixteen_sessions_are_kept_least_recently_used_first() {
        assert_eq!(MAX_SEEN, 16);
        let mut map = Map::new();
        let key = |i: usize| (format!("s{i}"), "app".to_string());
        for i in 0..MAX_SEEN + 4 {
            slot_in(&mut map, key(i), MAX_SEEN);
            slot_in(&mut map, key(0), MAX_SEEN);
        }
        assert_eq!(map.len(), MAX_SEEN);
        assert!(map.contains_key(&key(0)), "in use: kept");
        assert!(!map.contains_key(&key(1)), "the least recently used went");
        assert!(map.contains_key(&key(MAX_SEEN + 3)));
    }

    #[test]
    fn a_held_session_does_not_block_another() {
        let first = slot_in(&mut Map::new(), ("a".into(), "app".into()), MAX_SEEN);
        let _held = first.seen.lock().unwrap();
        // Another session's entry and the shared map are free while `a` indexes.
        with_new("seen-test-b", "app", |seen| seen.last_partial = true);
        assert_eq!(with("seen-test-b", "app", false, |seen| seen.last_partial), Some(true));
    }
}
