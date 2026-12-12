//! The kept observers, one per app process (`Cache`), and the cached process start times
//! that tell a pid's process from a later one. Generic over the observer, so it is pure.
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

/// Observers kept at once (one per app).
pub(super) const KEPT: usize = 8;
/// An observer unused this long is let go: its app stops sending us notifications.
pub(super) const IDLE: Duration = Duration::from_secs(60);
/// After an observer could not be made, the same app is not tried again for this long (the
/// settle right after a failed `arm` polls instead of paying a hung app's timeouts twice).
pub(super) const RETRY: Duration = Duration::from_secs(2);
/// How long a read start time is reused (`start_time`).
pub(super) const START_KEPT: Duration = Duration::from_secs(10);

/// Kept observers by pid; a failed one is kept (as None) for `RETRY` so it is not tried twice
/// in one call.
pub(super) struct Entry<W> {
    pub(super) pid: i32,
    pub(super) started: u64,
    pub(super) used: Instant,
    pub(super) whole: bool,
    pub(super) watch: Option<Arc<W>>,
}

/// What `Cache::find` knows about an app.
#[derive(Debug, PartialEq)]
pub(super) enum Found<W> {
    /// A kept observer.
    Kept(Arc<W>),
    /// None can be made right now (it failed lately, or the process is gone).
    Failed,
    /// Make one (`Cache::keep`).
    Make,
}

pub(super) struct Cache<W> {
    pub(super) entries: Vec<Entry<W>>,
}

impl<W> Cache<W> {
    pub(super) const fn new() -> Self {
        Cache { entries: Vec::new() }
    }
    /// `pid`'s observer at `now`. Reused while it is the same process (`started`), was wholly
    /// registered or `renew` is false (the settle after an `arm` reuses a partial one; the next
    /// `arm` makes it again). Idle ones are let go first.
    pub(super) fn find(&mut self, now: Instant, pid: i32, started: Option<u64>, renew: bool) -> Found<W> {
        drop(self.sweep(now));
        let Some(started) = started else {
            self.entries.retain(|e| e.pid != pid);
            return Found::Failed;
        };
        let Some(at) = self.entries.iter().position(|e| e.pid == pid) else { return Found::Make };
        let entry = &mut self.entries[at];
        let reuse = entry.started == started
            && match &entry.watch {
                Some(_) => entry.whole || !renew,
                None => now.saturating_duration_since(entry.used) < RETRY,
            };
        if !reuse {
            self.entries.remove(at);
            return Found::Make;
        }
        match &entry.watch {
            Some(watch) => {
                entry.used = now;
                Found::Kept(watch.clone())
            }
            None => Found::Failed,
        }
    }
    /// Lets go of every observer unused for `IDLE` at `now` (the observer thread runs it on
    /// its own, so an app the agent left stops notifying without another act).
    /// The ones let go are returned, so the caller can drop them outside its lock.
    pub(super) fn sweep(&mut self, now: Instant) -> Vec<Entry<W>> {
        let (gone, kept) = std::mem::take(&mut self.entries).into_iter().partition(|e| now.saturating_duration_since(e.used) >= IDLE);
        self.entries = kept;
        gone
    }
    /// Every observer, taken out (computer use was stopped or turned off); dropping them
    /// releases them.
    pub(super) fn take_all(&mut self) -> Vec<Entry<W>> {
        std::mem::take(&mut self.entries)
    }
    /// Keeps what `make` gave for `pid` (a failure too), letting the least recently used go
    /// beyond `KEPT`.
    pub(super) fn keep(&mut self, now: Instant, pid: i32, started: u64, made: Option<(W, bool)>) -> Option<Arc<W>> {
        self.entries.retain(|e| e.pid != pid);
        if self.entries.len() >= KEPT {
            if let Some(oldest) = self.entries.iter().enumerate().min_by_key(|(_, e)| e.used).map(|(i, _)| i) {
                self.entries.remove(oldest);
            }
        }
        let (watch, whole) = made.map_or((None, false), |(watch, whole)| (Some(Arc::new(watch)), whole));
        self.entries.push(Entry { pid, started, used: now, whole, watch: watch.clone() });
        watch
    }
}

/// `read` (the start time of `pid`) unless `kept` holds this pid's from under `START_KEPT`
/// ago and `fresh` is false; what was read is kept.
pub(super) fn start_time(kept: &mut Option<(i32, Option<u64>, Instant)>, pid: i32, now: Instant, fresh: bool, read: impl FnOnce() -> Option<u64>) -> Option<u64> {
    match *kept {
        Some((at, started, when)) if !fresh && at == pid && started.is_some() && now.saturating_duration_since(when) < START_KEPT => started,
        _ => {
            let started = read();
            *kept = Some((pid, started, now));
            started
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    #[test]
    fn observers_are_kept_per_process_and_made_again_when_needed() {
        let mut cache = Cache::<u8>::new();
        let t0 = Instant::now();
        assert_eq!(cache.find(t0, 1, Some(10), true), Found::Make, "nothing kept yet");
        cache.keep(t0, 1, 10, Some((7, true)));
        assert_eq!(cache.find(t0 + Duration::from_secs(5), 1, Some(10), true), Found::Kept(Arc::new(7)), "the next batch reuses it");
        assert_eq!(cache.find(t0, 1, None, false), Found::Failed, "the app quit");
        assert_eq!(cache.find(t0, 1, Some(10), false), Found::Make, "and its observer went with it");
        cache.keep(t0, 1, 10, Some((7, true)));
        assert_eq!(cache.find(t0, 1, Some(11), false), Found::Make, "a new process with the same pid");
        // A hung app's partial registration: the settle of the same call reuses it, the next arm retries.
        cache.keep(t0, 2, 20, Some((8, false)));
        assert_eq!(cache.find(t0, 2, Some(20), false), Found::Kept(Arc::new(8)));
        assert_eq!(cache.find(t0, 2, Some(20), true), Found::Make);
        // A failure is not retried within RETRY.
        cache.keep(t0, 3, 30, None);
        assert_eq!(cache.find(t0 + RETRY / 2, 3, Some(30), true), Found::Failed);
        assert_eq!(cache.find(t0 + RETRY, 3, Some(30), true), Found::Make);
    }

    #[test]
    fn a_batch_reads_the_process_start_time_once() {
        let (mut kept, reads, t0) = (None, Cell::new(0), Instant::now());
        let read = || {
            reads.set(reads.get() + 1);
            Some(7)
        };
        assert_eq!(start_time(&mut kept, 1, t0, true, read), Some(7), "arm reads it");
        for ms in [1, 50, 400] {
            assert_eq!(start_time(&mut kept, 1, t0 + Duration::from_millis(ms), false, read), Some(7));
        }
        assert_eq!(reads.get(), 1, "resets and the settle reuse it");
        start_time(&mut kept, 2, t0, false, read);
        start_time(&mut kept, 2, t0 + START_KEPT, false, read);
        start_time(&mut kept, 2, t0 + START_KEPT, true, read);
        assert_eq!(reads.get(), 4, "another pid, an old one and the next arm read again");
        let gone = || None;
        start_time(&mut kept, 3, t0, false, gone);
        assert_eq!(start_time(&mut kept, 3, t0, false, read), Some(7), "an exited process is never kept");
    }

    #[test]
    fn idle_and_surplus_observers_are_let_go() {
        let mut cache = Cache::<u8>::new();
        let t0 = Instant::now();
        cache.keep(t0, 1, 10, Some((1, true)));
        assert_eq!(cache.find(t0 + IDLE, 1, Some(10), false), Found::Make, "idle for a minute");
        for pid in 0..=KEPT as i32 {
            cache.keep(t0 + Duration::from_millis(pid as u64), pid, 1, Some((0, true)));
        }
        assert_eq!(cache.entries.len(), KEPT);
        assert_eq!(cache.find(t0, 0, Some(1), false), Found::Make, "the least recently used went");
        assert!(matches!(cache.find(t0, KEPT as i32, Some(1), false), Found::Kept(_)));
    }

    /// Counts its drops, standing in for an observer whose drop removes its source.
    struct Released<'a>(&'a Cell<u32>);
    impl Drop for Released<'_> {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }

    #[test]
    fn stop_and_turn_off_release_every_observer() {
        let (released, t0) = (Cell::new(0), Instant::now());
        let mut cache = Cache::new();
        for pid in 0..3 {
            cache.keep(t0, pid, 1, Some((Released(&released), true)));
        }
        drop(cache.take_all());
        assert!(cache.entries.is_empty());
        assert_eq!(released.get(), 3);
    }

    #[test]
    fn the_sweep_releases_idle_observers_without_another_act() {
        let (released, t0) = (Cell::new(0), Instant::now());
        let mut cache = Cache::new();
        cache.keep(t0, 1, 1, Some((Released(&released), true)));
        cache.keep(t0 + IDLE / 2, 2, 1, Some((Released(&released), true)));
        drop(cache.sweep(t0 + IDLE - Duration::from_millis(1)));
        assert_eq!((cache.entries.len(), released.get()), (2, 0), "both still in use");
        drop(cache.sweep(t0 + IDLE));
        assert_eq!((released.get(), cache.entries.iter().map(|e| e.pid).collect::<Vec<_>>()), (1, vec![2]), "only the idle one went");
        drop(cache.sweep(t0 + IDLE / 2 + IDLE));
        assert!(cache.entries.is_empty());
        assert_eq!(released.get(), 2);
    }
}
