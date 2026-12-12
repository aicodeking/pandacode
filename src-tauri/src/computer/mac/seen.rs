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
/// An entry unused this long is let go (a backstop for a run whose host outlives it; a run's
/// end forgets its session through `Hold`): well past the think time between an agent's
/// actions. Its refs then answer `Unknown ref`. The observer thread sweeps at least every
/// `IDLE / 2` while any entry is kept (`settle::observer_loop`).
pub(super) const IDLE: Duration = Duration::from_secs(10 * 60);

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
    let now = Instant::now();
    let slot = {
        let mut map = map();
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
/// none. The shared map is released before the entry is locked.
pub(super) fn with_new<R>(session: &str, bundle: &str, f: impl FnOnce(&mut Seen) -> R) -> R {
    let now = Instant::now();
    let slot = {
        let mut map = map();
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
    let fresh = || Arc::new(Slot { used: AtomicU64::new(0), at: Mutex::new(now), seen: Mutex::new(Seen { refs: Refs::default(), last: Arc::default(), last_partial: false, areas: HashMap::new(), tree: None, web: None }) });
    let slot = map.entry(key).or_insert_with(fresh).clone();
    use_slot(&slot, now);
    slot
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

/// Forgets every app's state of `session`.
fn forget_session(session: &str) {
    if let Some(map) = map().as_mut() {
        map.retain(|(owner, _), _| owner != session);
    }
}

/// Live computer tool hosts per session ([`hold`]).
static HOLDS: Mutex<Option<HashMap<String, usize>>> = Mutex::new(None);

/// Held by a run's computer tool host: when a session's last one drops (its run ended), the
/// session's refs and trees are forgotten.
pub struct Hold(String);

pub fn hold(session: &str) -> Hold {
    *HOLDS.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).entry(session.to_string()).or_default() += 1;
    Hold(session.to_string())
}

impl Drop for Hold {
    fn drop(&mut self) {
        let last = {
            let mut holds = HOLDS.lock().unwrap_or_else(|p| p.into_inner());
            let holds = holds.get_or_insert_with(HashMap::new);
            let count = holds.entry(self.0.clone()).or_default();
            *count = count.saturating_sub(1);
            *count == 0 && holds.remove(&self.0).is_some()
        };
        if last {
            forget_session(&self.0);
        }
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
        with_new("seen-test-b", "app", |seen| seen.last_partial = true);
        assert_eq!(with("seen-test-b", "app", false, |seen| seen.last_partial), Some(true));
    }

    #[test]
    fn a_run_ending_forgets_only_its_session() {
        let (ended, other) = ("seen-test-ended", "seen-test-other");
        let (first, second) = (hold(ended), hold(ended));
        with_new(ended, "app", |_| ());
        with_new(ended, "app2", |_| ());
        with_new(other, "app", |_| ());
        drop(first);
        assert!(with(ended, "app", false, |_| ()).is_some(), "another run of the session still holds it");
        drop(second);
        assert!(with(ended, "app", false, |_| ()).is_none(), "run over: forgotten");
        assert!(with(ended, "app2", false, |_| ()).is_none(), "every app of the session");
        assert!(with(other, "app", false, |_| ()).is_some(), "another session's kept");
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
