//! What each (session, app) remembers between reads: refs, the last tree and its web areas.
//! One lock per session and app, so indexing a big read never holds up another session; the
//! shared map is locked only to find or add an entry.
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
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
    /// `last`, `tree` and `web` came from an earlier run of the session (`new_run`): that run's
    /// agent may no longer hold them, so the next read is whole, never a diff. Refs stay.
    pub stale: bool,
}

struct Slot {
    /// `TICK` at the last use, for the eviction; read without the slot's lock.
    used: AtomicU64,
    /// When last used, for the idle sweep (`IDLE`).
    at: Mutex<Instant>,
    seen: Mutex<Seen>,
}

/// More remembered elements than this before a read and `Seen::areas` is emptied (an element
/// missing from it is checked by walking up instead).
const MAX_AREAS: usize = 5_000;
/// (session, app) pairs remembered; the least recently used goes first. ~3-4 MB each at most.
pub(super) const MAX_SEEN: usize = 16;
/// An entry unused this long is let go: well past the think time between an agent's actions
/// and turns (refs and diffs carry across a session's turns until then). Its refs then answer `Unknown ref`. The observer thread sweeps at least every
/// `IDLE / 2` while any entry is kept (`settle::observer_loop`).
pub(super) const IDLE: Duration = Duration::from_secs(10 * 60);

type Map = HashMap<(String, String), Arc<Slot>>;
static SEEN: Mutex<Option<Map>> = Mutex::new(None);
static TICK: AtomicU64 = AtomicU64::new(0);
/// Bumped by `forget_all` under the map's lock: a read that began before (`generation`)
/// keeps nothing, so a stop's clear is not undone by a read still in flight.
static FORGOTTEN: AtomicU64 = AtomicU64::new(0);

fn map() -> std::sync::MutexGuard<'static, Option<Map>> {
    SEEN.lock().unwrap_or_else(|p| p.into_inner())
}

/// What a read takes as it begins and hands to its stores (`with_new`, `remember`).
pub(super) fn generation() -> u64 {
    FORGOTTEN.load(Ordering::SeqCst)
}

fn key(session: &str, bundle: &str) -> (String, String) {
    (session.to_string(), bundle.to_string())
}

/// `f` on the remembered state of (session, bundle), if any; `touch` counts it as a use.
pub(super) fn with<R>(session: &str, bundle: &str, touch: bool, f: impl FnOnce(&mut Seen) -> R) -> Option<R> {
    with_in(&SEEN, &FORGOTTEN, session, bundle, touch, None, f)
}

/// `with` for a store from a read that began at generation `since`: None, untouched, once
/// everything was forgotten since.
pub(super) fn store<R>(session: &str, bundle: &str, since: u64, f: impl FnOnce(&mut Seen) -> R) -> Option<R> {
    with_in(&SEEN, &FORGOTTEN, session, bundle, false, Some(since), f)
}

fn with_in<R>(seen: &Mutex<Option<Map>>, forgotten: &AtomicU64, session: &str, bundle: &str, touch: bool, since: Option<u64>, f: impl FnOnce(&mut Seen) -> R) -> Option<R> {
    let now = Instant::now();
    let slot = {
        let mut map = seen.lock().unwrap_or_else(|p| p.into_inner());
        if since.is_some_and(|since| since != forgotten.load(Ordering::SeqCst)) {
            return None;
        }
        let map = map.as_mut()?;
        sweep(map, now);
        map.get(&key(session, bundle)).cloned()?
    };
    if touch {
        use_slot(&slot, now);
    }
    let mut seen = slot.seen.lock().unwrap_or_else(|p| p.into_inner());
    Some(f(&mut seen))
}

/// `with`, making the entry (evicting the least recently used past `MAX_SEEN`) when there is
/// none. The shared map is released before the entry is locked. A read that began before
/// everything was forgotten (`since` is not the `generation`) runs `f` on a fresh state that
/// is not kept: its refs are not remembered.
pub(super) fn with_new<R>(session: &str, bundle: &str, since: u64, f: impl FnOnce(&mut Seen) -> R) -> R {
    with_new_in(&SEEN, &FORGOTTEN, session, bundle, since, f)
}

fn with_new_in<R>(seen: &Mutex<Option<Map>>, forgotten: &AtomicU64, session: &str, bundle: &str, since: u64, f: impl FnOnce(&mut Seen) -> R) -> R {
    let now = Instant::now();
    let slot = {
        let mut map = seen.lock().unwrap_or_else(|p| p.into_inner());
        if since != forgotten.load(Ordering::SeqCst) {
            drop(map);
            return f(&mut empty());
        }
        let map = map.get_or_insert_with(HashMap::new);
        sweep(map, now);
        let first = map.is_empty();
        let slot = slot_in(map, key(session, bundle), MAX_SEEN, now);
        if first {
            // The observer thread may be parked for good: it now has entries to sweep.
            super::settle::wake();
        }
        slot
    };
    let mut seen = slot.seen.lock().unwrap_or_else(|p| p.into_inner());
    f(&mut seen)
}

/// The entry for `key` in `map`, made when missing (the least recently used let go past
/// `cap`), counted as a use.
fn slot_in(map: &mut Map, key: (String, String), cap: usize, now: Instant) -> Arc<Slot> {
    if !map.contains_key(&key) {
        tree::evict_oldest(map, cap, |slot| slot.used.load(Ordering::Relaxed));
    }
    let fresh = || Arc::new(Slot { used: AtomicU64::new(0), at: Mutex::new(now), seen: Mutex::new(empty()) });
    let slot = map.entry(key).or_insert_with(fresh).clone();
    use_slot(&slot, now);
    slot
}

fn empty() -> Seen {
    Seen { refs: Refs::default(), last: Arc::default(), last_partial: false, areas: HashMap::new(), tree: None, web: None, stale: false }
}

/// Counts `slot` as used at `now`, for the eviction and the idle sweep.
fn use_slot(slot: &Slot, now: Instant) {
    slot.used.store(TICK.fetch_add(1, Ordering::Relaxed), Ordering::Relaxed);
    *slot.at.lock().unwrap_or_else(|p| p.into_inner()) = now;
}

/// Lets go of every entry unused for `IDLE` at `now` (run on each access, under the map's lock).
fn sweep(map: &mut Map, now: Instant) {
    map.retain(|_, slot| now.saturating_duration_since(*slot.at.lock().unwrap_or_else(|p| p.into_inner())) < IDLE);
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

/// The observer thread's sweep: lets go of idle entries at `now`; whether any are still kept.
pub(super) fn sweep_idle(now: Instant) -> bool {
    sweep_kept(&mut map(), now)
}
fn sweep_kept(map: &mut Option<Map>, now: Instant) -> bool {
    map.as_mut().is_some_and(|map| {
        sweep(map, now);
        !map.is_empty()
    })
}

/// A new run of `session` began: each app's last read is from before it (`Seen::stale`).
pub(super) fn new_run(session: &str) {
    let slots: Vec<Arc<Slot>> = map().as_ref().map_or_else(Vec::new, |map| map.iter().filter(|(key, _)| key.0 == session).map(|(_, slot)| slot.clone()).collect());
    for slot in slots {
        slot.seen.lock().unwrap_or_else(|p| p.into_inner()).stale = true;
    }
}

/// Forgets one session's state (its thread was deleted).
pub(super) fn forget_session(session: &str) {
    if let Some(map) = map().as_mut() {
        map.retain(|key, _| key.0 != session);
    }
}

/// Forgets every session's state, and what any read still in flight would store.
pub(super) fn forget_all() {
    forget_all_in(&SEEN, &FORGOTTEN);
}
fn forget_all_in(seen: &Mutex<Option<Map>>, forgotten: &AtomicU64) {
    let mut map = seen.lock().unwrap_or_else(|p| p.into_inner());
    forgotten.fetch_add(1, Ordering::SeqCst);
    map.take();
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
            slot_in(&mut map, key(i), MAX_SEEN, Instant::now());
            slot_in(&mut map, key(0), MAX_SEEN, Instant::now());
        }
        assert_eq!(map.len(), MAX_SEEN);
        assert!(map.contains_key(&key(0)), "in use: kept");
        assert!(!map.contains_key(&key(1)), "the least recently used went");
        assert!(map.contains_key(&key(MAX_SEEN + 3)));
    }

    #[test]
    fn a_held_session_does_not_block_another() {
        let first = slot_in(&mut Map::new(), ("a".into(), "app".into()), MAX_SEEN, Instant::now());
        let _held = first.seen.lock().unwrap();
        // Another session's entry and the shared map are free while `a` indexes.
        with_new("seen-test-b", "app", generation(), |seen| seen.last_partial = true);
        assert_eq!(with("seen-test-b", "app", false, |seen| seen.last_partial), Some(true));
    }

    #[test]
    fn a_sessions_state_outlives_its_run_until_idle() {
        let (mut map, t0) = (Some(Map::new()), Instant::now());
        let key = ("seen-test-turns".to_string(), "app".to_string());
        let slot = slot_in(map.as_mut().unwrap(), key.clone(), MAX_SEEN, t0);
        slot.seen.lock().unwrap().last_partial = true;
        drop(slot); // the run's host and its handler are gone
        assert!(sweep_kept(&mut map, t0 + IDLE / 2), "next turn: still kept");
        let next = map.as_ref().unwrap().get(&key).cloned().expect("same entry, refs intact");
        assert!(next.seen.lock().unwrap().last_partial);
        assert!(!sweep_kept(&mut map, t0 + IDLE), "idle past the window: let go");
        assert!(!map.unwrap().contains_key(&key));
    }

    #[test]
    fn the_observer_threads_sweep_drops_idle_entries() {
        let t0 = Instant::now();
        assert!(!sweep_kept(&mut None, t0), "nothing kept: the thread may park");
        let mut map = Some(Map::new());
        slot_in(map.as_mut().unwrap(), ("swept".into(), "app".into()), MAX_SEEN, t0);
        assert!(sweep_kept(&mut map, t0 + IDLE / 2), "fresh: kept, keep waking");
        assert!(!sweep_kept(&mut map, t0 + IDLE), "idle: let go, the thread may park");
        assert!(map.is_some_and(|map| map.is_empty()));
    }

    #[test]
    fn a_read_in_flight_across_a_stop_keeps_nothing() {
        let (seen, forgotten) = (Mutex::new(None), AtomicU64::new(0));
        let since = forgotten.load(Ordering::SeqCst); // the read begins
        forget_all_in(&seen, &forgotten); // Stop
        assert!(with_new_in(&seen, &forgotten, "s", "app", since, |seen| !seen.last_partial), "the read still renders, on a fresh state");
        assert_eq!(with_in(&seen, &forgotten, "s", "app", false, Some(since), |seen| seen.stale = false), None, "its remember stores nothing");
        assert!(seen.lock().unwrap().as_ref().is_none_or(|map| map.is_empty()), "no slot came back");
        // A read that begins after the stop is kept as usual.
        let since = forgotten.load(Ordering::SeqCst);
        with_new_in(&seen, &forgotten, "s", "app", since, |seen| seen.last_partial = true);
        assert_eq!(with_in(&seen, &forgotten, "s", "app", false, Some(since), |seen| seen.last_partial), Some(true));
    }

    #[test]
    fn an_idle_entry_is_let_go_and_its_refs_are_unknown() {
        assert_eq!(IDLE, Duration::from_secs(600));
        let (mut map, t0) = (Map::new(), Instant::now());
        let (idle, busy) = (("idle".to_string(), "app".to_string()), ("busy".to_string(), "app".to_string()));
        slot_in(&mut map, idle.clone(), MAX_SEEN, t0);
        let slot = slot_in(&mut map, busy.clone(), MAX_SEEN, t0);
        use_slot(&slot, t0 + IDLE / 2);
        sweep(&mut map, t0 + IDLE - Duration::from_millis(1));
        assert_eq!(map.len(), 2, "not idle long enough");
        sweep(&mut map, t0 + IDLE);
        assert!(!map.contains_key(&idle), "idle past the window: let go");
        assert!(map.contains_key(&busy), "used recently: kept");
        // A ref whose entry is gone answers `Unknown ref` (`mac::element` on a missing entry).
        let err = super::super::element("seen-test-gone", "app", "e1").err().unwrap_or_default();
        assert!(err.starts_with("Unknown ref e1"), "{err}");
    }
}
