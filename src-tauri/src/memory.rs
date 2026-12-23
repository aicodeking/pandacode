//! Returns memory the allocator holds after launch and agent work to the OS.

use crate::{lock_agents, storage, Agents, Store};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

const MIN_GAP: Duration = Duration::from_secs(30);
const TEARDOWN_MIN_GAP: Duration = Duration::from_secs(5);
#[cfg(target_os = "macos")]
const BOOT_TRIM_DELAY: Duration = Duration::from_secs(1);

#[derive(Default)]
struct TrimSchedule {
    pending: bool,
    last_release: Option<Instant>,
}

impl TrimSchedule {
    fn request(&mut self, now: Instant) -> Option<Duration> {
        if self.pending {
            return None;
        }
        self.pending = true;
        Some(self.last_release.map_or(Duration::ZERO, |last| {
            (last + MIN_GAP).saturating_duration_since(now)
        }))
    }

    fn dequeue(&mut self, released_at: Option<Instant>) {
        self.pending = false;
        self.last_release = released_at.or(self.last_release);
    }
}

struct TeardownSchedule {
    pending: AtomicBool,
    last_release: Mutex<Option<Instant>>,
}

impl TeardownSchedule {
    const fn new() -> Self {
        Self {
            pending: AtomicBool::new(false),
            last_release: Mutex::new(None),
        }
    }

    fn request(&self, now: Instant, min_gap: Duration) -> Option<Duration> {
        if self
            .pending
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return None;
        }
        let delay = self
            .last_release
            .lock()
            .ok()
            .and_then(|last| *last)
            .map_or(Duration::ZERO, |last| {
                (last + min_gap).saturating_duration_since(now)
            });
        Some(delay)
    }

    fn finish(&self, released_at: Instant) {
        if let Ok(mut last) = self.last_release.lock() {
            *last = Some(released_at);
        }
        self.pending.store(false, Ordering::Release);
    }
}

static SCHEDULE: Mutex<TrimSchedule> = Mutex::new(TrimSchedule {
    pending: false,
    last_release: None,
});
static TEARDOWN_SCHEDULE: TeardownSchedule = TeardownSchedule::new();
static LOG: LazyLock<bool> = LazyLock::new(|| {
    let enabled = std::env::var_os("PANDACODE_MEMORY_RELEASE_LOG")
        .is_some_and(|v| !v.is_empty() && v != "0");
    if enabled {
        LazyLock::force(&LOG_START);
    }
    enabled
});
static LOG_START: LazyLock<Instant> = LazyLock::new(Instant::now);

pub(crate) fn log_enabled() -> bool {
    *LOG
}

/// Shared monotonic timeline, initialized when startup enables the release watcher.
pub(crate) fn log_elapsed_ms() -> u128 {
    LOG_START.elapsed().as_millis()
}

/// Trims AppKit/CoreText allocations after the launch editor detaches and its
/// autoreleases can drain. The startup trim has its own delay, leaving the first
/// completed turn free to trim the allocator and database again.
#[cfg(target_os = "macos")]
pub(crate) fn release_after_boot() {
    drop(tauri::async_runtime::spawn(async {
        tokio::time::sleep(BOOT_TRIM_DELAY).await;
        let _ = tauri::async_runtime::spawn_blocking(|| release(log_enabled(), "boot")).await;
    }));
}

/// Schedules one trim after the last run's teardown. Completions during the
/// cooldown share a pending trim for the end of the cooldown.
pub(crate) fn release_soon(agents: Agents, store: Arc<Mutex<Store>>) {
    #[cfg(target_os = "macos")]
    crate::memory_release::notify_turn_finished();
    let Some(delay) = SCHEDULE
        .lock()
        .ok()
        .and_then(|mut state| state.request(Instant::now()))
    else {
        return;
    };
    drop(tauri::async_runtime::spawn(async move {
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        let _ = tauri::async_runtime::spawn_blocking(move || {
            trim_idle_store(&agents, &store, &SCHEDULE, storage::scrub_strata_sidecar_at);
        })
        .await;
    }));
}

fn trim_idle_store(
    agents: &Agents,
    store: &Mutex<Store>,
    schedule: &Mutex<TrimSchedule>,
    scrub: impl FnOnce(&std::path::Path, &std::sync::atomic::AtomicUsize),
) {
    let mut strata_target = None;
    trim_if_idle(agents, schedule, || {
        let log = log_enabled();
        // Start and Stop also take the registry before the store.
        if let Ok(store) = store.lock() {
            strata_target = store.strata_sidecar_target();
            let before = log.then(|| store.memory_usage());
            let result = store.release_memory();
            if let Some((cache_before, statements_before)) = before {
                let (cache_after, statements_after) = store.memory_usage();
                eprintln!(
                    "[memory-release] elapsed_ms={} native source=turn sqlite_pager_bytes={cache_before:?}->{cache_after:?} \
                     sqlite_statement_bytes={statements_before:?}->{statements_after:?} result={result:?}",
                    log_elapsed_ms()
                );
            }
        }
        release(log, "turn");
    });
    // The trim closure and the registry guard in trim_if_idle have both returned.
    if let Some((dir, cursor)) = strata_target {
        scrub(&dir, &cursor);
    }
}

fn trim_if_idle(agents: &Agents, schedule: &Mutex<TrimSchedule>, trim: impl FnOnce()) {
    let registry = lock_agents(agents);
    let idle = registry.as_ref().is_ok_and(|runs| runs.is_empty());
    // A completion that drops its buffers after this point can queue a trailing trim.
    // A busy skip leaves the cooldown alone and clears pending before the run can finish.
    if let Ok(mut state) = schedule.lock() {
        state.dequeue(idle.then(Instant::now));
    }
    if idle {
        trim();
    }
}

/// Schedules one non-blocking trim after a run finishes while other runs remain active.
/// Rapid completions coalesce via an atomic pending flag onto a single trim per cooldown.
pub(crate) fn release_after_run(store: Arc<Mutex<Store>>) {
    let Some(delay) = TEARDOWN_SCHEDULE.request(Instant::now(), TEARDOWN_MIN_GAP) else {
        return;
    };
    drop(tauri::async_runtime::spawn(async move {
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        let _ = tauri::async_runtime::spawn_blocking(move || {
            trim_after_run(&store, &TEARDOWN_SCHEDULE, |log| release(log, "teardown"));
        })
        .await;
    }));
}

fn trim_after_run(
    store: &Mutex<Store>,
    schedule: &TeardownSchedule,
    release_allocator: impl FnOnce(bool),
) -> bool {
    schedule.finish(Instant::now());
    let log = log_enabled();
    let trimmed_store = match store.try_lock() {
        Ok(store) => {
            let before = log.then(|| store.memory_usage());
            let result = store.release_memory();
            if let Some((cache_before, statements_before)) = before {
                let (cache_after, statements_after) = store.memory_usage();
                eprintln!(
                    "[memory-release] elapsed_ms={} native source=teardown sqlite_pager_bytes={cache_before:?}->{cache_after:?} \
                     sqlite_statement_bytes={statements_before:?}->{statements_after:?} result={result:?}",
                    log_elapsed_ms()
                );
            }
            true
        }
        Err(_) => {
            if log {
                eprintln!(
                    "[memory-release] elapsed_ms={} native source=teardown sqlite_release=skipped_contended",
                    log_elapsed_ms()
                );
            }
            false
        }
    };
    release_allocator(log);
    trimmed_store
}

#[cfg(target_os = "macos")]
pub(crate) fn release(log: bool, source: &str) {
    extern "C" {
        fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
    }
    // SAFETY: libSystem's documented API; a null zone means every zone and a goal of 0
    // means as much as possible. It touches only allocator-owned free memory.
    let bytes = unsafe { malloc_zone_pressure_relief(std::ptr::null_mut(), 0) };
    if log {
        eprintln!(
            "[memory-release] elapsed_ms={} native source={source} allocator_reclaimed_bytes={bytes}",
            log_elapsed_ms()
        );
    }
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn release(log: bool, source: &str) {
    extern "C" {
        fn malloc_trim(pad: usize) -> std::ffi::c_int;
    }
    // SAFETY: glibc's malloc_trim only returns free heap pages to the OS.
    let released = unsafe { malloc_trim(0) } != 0;
    if log {
        eprintln!(
            "[memory-release] elapsed_ms={} native source={source} allocator_released_pages={released}",
            log_elapsed_ms()
        );
    }
}

#[cfg(not(any(target_os = "macos", all(target_os = "linux", target_env = "gnu"))))]
fn release(log: bool, source: &str) {
    if log {
        eprintln!(
            "[memory-release] elapsed_ms={} native source={source} allocator_trim=unsupported",
            log_elapsed_ms()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_trim_coalesces_requests_and_keeps_one_pending_during_cooldown() {
        let mut schedule = TrimSchedule::default();
        let now = Instant::now();
        assert_eq!(schedule.request(now), Some(Duration::ZERO));
        assert_eq!(schedule.request(now), None);
        schedule.dequeue(Some(now));

        let later = now + Duration::from_secs(1);
        assert_eq!(schedule.request(later), Some(MIN_GAP - (later - now)));
        assert_eq!(schedule.request(later), None);
    }

    #[test]
    fn idle_trim_rechecks_the_registry_and_skips_without_a_cooldown() {
        use std::sync::atomic::AtomicBool;

        let agents = Agents::default();
        let schedule = Mutex::new(TrimSchedule::default());
        let now = Instant::now();
        assert_eq!(schedule.lock().unwrap().request(now), Some(Duration::ZERO));
        let (input, _receiver) = tokio::sync::mpsc::unbounded_channel();
        lock_agents(&agents).unwrap().insert(
            "new-run".into(),
            crate::RunningAgent::new(input, Arc::new(AtomicBool::new(false))),
        );
        trim_if_idle(&agents, &schedule, || {
            panic!("trim ran with an active agent");
        });

        lock_agents(&agents).unwrap().clear();
        assert_eq!(schedule.lock().unwrap().request(now), Some(Duration::ZERO));
        let mut trimmed = false;
        trim_if_idle(&agents, &schedule, || {
            trimmed = true;
            let mut state = schedule.lock().unwrap();
            let started = state.last_release.unwrap();
            assert_eq!(state.request(started), Some(MIN_GAP));
            assert_eq!(state.request(started), None);
        });
        assert!(trimmed);
    }

    #[test]
    fn idle_scrub_runs_outside_registry_and_store_locks() {
        let agents = Agents::default();
        let schedule = Mutex::new(TrimSchedule::default());
        let root = std::env::temp_dir().join(format!("idle-strata-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("store.db");
        let store = Mutex::new(Store::open(&path).unwrap());
        let mut called = false;
        trim_idle_store(&agents, &store, &schedule, |dir, cursor| {
            assert!(agents.try_lock().is_ok());
            assert!(store.try_lock().is_ok());
            assert_eq!(dir, path.with_added_extension("strata"));
            storage::scrub_strata_sidecar_at(dir, cursor);
            assert!(!dir.exists());
            called = true;
        });
        assert!(called);
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn teardown_trim_coalesces_requests_and_respects_cooldown() {
        let schedule = TeardownSchedule::new();
        let now = Instant::now();
        assert_eq!(schedule.request(now, TEARDOWN_MIN_GAP), Some(Duration::ZERO));
        assert_eq!(schedule.request(now, TEARDOWN_MIN_GAP), None);
        schedule.finish(now);

        let later = now + Duration::from_secs(1);
        assert_eq!(
            schedule.request(later, TEARDOWN_MIN_GAP),
            Some(TEARDOWN_MIN_GAP - (later - now))
        );
        assert_eq!(schedule.request(later, TEARDOWN_MIN_GAP), None);
        schedule.finish(later);

        let after_gap = later + TEARDOWN_MIN_GAP;
        assert_eq!(
            schedule.request(after_gap, TEARDOWN_MIN_GAP),
            Some(Duration::ZERO)
        );
    }

    #[test]
    fn teardown_trim_runs_while_agents_are_active_and_skips_contended_store() {
        let agents = Agents::default();
        let (input, _receiver) = tokio::sync::mpsc::unbounded_channel();
        lock_agents(&agents).unwrap().insert(
            "active-peer".into(),
            crate::RunningAgent::new(input, Arc::new(AtomicBool::new(false))),
        );

        let store = Mutex::new(Store::open(std::path::Path::new(":memory:")).unwrap());
        let schedule = TeardownSchedule::new();
        let now = Instant::now();
        assert_eq!(schedule.request(now, TEARDOWN_MIN_GAP), Some(Duration::ZERO));

        // Contended store lock: must not block, skips SQLite release, still trims allocator.
        let held = store.lock().unwrap();
        let mut allocator_calls = 0;
        let trimmed_store = trim_after_run(&store, &schedule, |_| allocator_calls += 1);
        assert!(!trimmed_store);
        assert_eq!(allocator_calls, 1);
        assert!(!lock_agents(&agents).unwrap().is_empty());
        drop(held);

        // Cooldown is active immediately after the teardown trim.
        let during_cooldown = Instant::now();
        let delay = schedule.request(during_cooldown, TEARDOWN_MIN_GAP);
        assert!(delay.is_some_and(|d| d <= TEARDOWN_MIN_GAP));
        assert_eq!(schedule.request(during_cooldown, TEARDOWN_MIN_GAP), None);

        // Uncontended store lock: runs SQLite release and allocator trim even with active agents.
        let trimmed_store = trim_after_run(&store, &schedule, |_| allocator_calls += 1);
        assert!(trimmed_store);
        assert_eq!(allocator_calls, 2);
        assert!(!lock_agents(&agents).unwrap().is_empty());
    }

    #[test]
    fn release_runs() {
        let blocks: Vec<Vec<u8>> = (0..50_000).map(|_| vec![1; 1024]).collect();
        drop(blocks);
        release(false, "test");
    }

    /// `cargo test --lib memory::tests::footprint -- --ignored --nocapture`
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn footprint() {
        let pid = std::process::id().to_string();
        let measure = || {
            let out = std::process::Command::new("footprint").arg(&pid).output().unwrap();
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            text.lines().find(|line| line.contains("Footprint")).unwrap_or("").to_string()
        };
        let blocks: Vec<Vec<u8>> = (0..200_000).map(|i| vec![1; 256 + i % 512]).collect();
        // Keep every 64th block so freed blocks stay scattered across the zone.
        let kept: Vec<Vec<u8>> = blocks.into_iter().step_by(64).collect();
        println!("after free: {}", measure());
        release(false, "test");
        println!("after: {}", measure());
        drop(kept);
    }
}
