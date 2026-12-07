//! How a run's approvals and questions, and its end, are recorded: a team worker's requests
//! resolved through the run's sink, a pooled account switch settling what the old account left
//! open, a confirmed automatic stop's trace, and how the run's end reads for every client.
use super::*;

/// Saves an approval or question and, for a team worker, resolves it or stops the run at once,
/// even when it could not be saved (no request ID, a storage error). Command Code plan exits
/// require explicit human approval and are recorded like other interactive requests.
///
/// # Locking
/// Resolving a worker's request locks the agents registry (`worker_approvals::resolve_if_worker`)
/// with a plain `std::sync::Mutex`, which is not reentrant: the run's event sink, and so this
/// function, must never be called on a thread that already holds `agents`, or it deadlocks.
/// Providers emit events from their own tasks with no registry lock held; keep it that way, and
/// release any `agents` guard before emitting from code that holds one. Debug builds assert it
/// for guards taken through `lock_agents`, which every non-test registry lock uses; a plain
/// `agents.lock()` is not tracked, so don't add one.
pub(crate) fn record_request_event(
    store: &Arc<Mutex<Store>>,
    run: &worker_approvals::Run,
    worker: bool,
    agents: &Arc<Mutex<HashMap<String, RunningAgent>>>,
    event: &mut AgentEvent,
) -> Result<()> {
    #[cfg(debug_assertions)]
    debug_assert!(!registry_held(), "the run's event sink was called with the agents registry locked");
    let had_id = event.request_id.is_some();
    // The harness cancelled its own request: a decline reason kept for it has nothing to reach.
    if event.kind == "approval_cancelled" {
        if let Some(id) = &event.request_id {
            providers::take_decline_reason(&event.session_id, id);
        }
    }
    // Automatically resolved requests only join the internal approvals set. Human
    // approvals also enter the snapshot payload list and set the task's waiting status.
    let quiet = worker && worker_approvals::resolves_automatically(event);
    let requests = (!quiet).then_some(&*run.requests);
    let saved = save_pending_request(store, &run.approvals, requests, &run.id, event, !quiet);
    if saved.is_ok() || worker {
        let handled = worker_approvals::resolve_if_worker(worker, run, agents, store, event);
        // A worker request resolved or stopped here does not fail the run for its save: the
        // error is logged, and the run's error slot stays clear.
        if worker && handled {
            if let Err(error) = &saved {
                if had_id {
                    eprintln!("PandaCode: could not save team worker {} request: {error}", event.session_id);
                }
            }
            return Ok(());
        }
    }
    saved
}

/// The agents registry's guard. Debug builds count it per thread so `record_request_event` can
/// assert the sink never runs under the lock; release builds use the plain guard.
#[cfg(not(debug_assertions))]
pub(crate) type RegistryGuard<'a> = std::sync::MutexGuard<'a, HashMap<String, RunningAgent>>;

#[cfg(debug_assertions)]
thread_local! {
    static REGISTRY_HELD: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(debug_assertions)]
pub(crate) struct RegistryGuard<'a>(std::sync::MutexGuard<'a, HashMap<String, RunningAgent>>);

#[cfg(debug_assertions)]
impl<'a> RegistryGuard<'a> {
    fn new(guard: std::sync::MutexGuard<'a, HashMap<String, RunningAgent>>) -> Self {
        REGISTRY_HELD.with(|held| held.set(held.get() + 1));
        Self(guard)
    }
}

#[cfg(debug_assertions)]
impl Drop for RegistryGuard<'_> {
    fn drop(&mut self) {
        REGISTRY_HELD.with(|held| held.set(held.get().saturating_sub(1)));
    }
}

#[cfg(debug_assertions)]
impl std::ops::Deref for RegistryGuard<'_> {
    type Target = HashMap<String, RunningAgent>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

#[cfg(debug_assertions)]
impl std::ops::DerefMut for RegistryGuard<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

/// Whether this thread holds the agents registry through `lock_agents` (debug builds).
#[cfg(debug_assertions)]
pub(crate) fn registry_held() -> bool {
    REGISTRY_HELD.with(|held| held.get() > 0)
}

/// Locks the agents registry; in debug builds the guard marks this thread as its holder.
pub(crate) fn lock_agents(agents: &Mutex<HashMap<String, RunningAgent>>) -> std::sync::LockResult<RegistryGuard<'_>> {
    #[cfg(debug_assertions)]
    return match agents.lock() {
        Ok(guard) => Ok(RegistryGuard::new(guard)),
        Err(poison) => Err(std::sync::PoisonError::new(RegistryGuard::new(poison.into_inner()))),
    };
    #[cfg(not(debug_assertions))]
    agents.lock()
}

/// Tries to lock the agents registry without blocking. Failure settlement must still persist when
/// the registry is busy elsewhere, so it treats contention like an absent registry.
pub(crate) fn try_lock_agents(agents: &Mutex<HashMap<String, RunningAgent>>) -> Option<RegistryGuard<'_>> {
    #[cfg(debug_assertions)]
    {
        match agents.try_lock() {
            Ok(guard) => Some(RegistryGuard::new(guard)),
            Err(std::sync::TryLockError::Poisoned(poison)) => Some(RegistryGuard::new(poison.into_inner())),
            Err(std::sync::TryLockError::WouldBlock) => None,
        }
    }
    #[cfg(not(debug_assertions))]
    {
        match agents.try_lock() {
            Ok(guard) => Some(guard),
            Err(std::sync::TryLockError::Poisoned(poison)) => Some(poison.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => None,
        }
    }
}

/// The store's guard from `lock_store`. Debug builds count it per thread so the remote state's
/// lock can assert it is never taken while the store is (remote code locks remote, then store).
#[cfg(not(debug_assertions))]
pub(crate) type StoreGuard<'a> = std::sync::MutexGuard<'a, Store>;

#[cfg(debug_assertions)]
thread_local! {
    static STORE_HELD: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(debug_assertions)]
pub(crate) struct StoreGuard<'a>(std::sync::MutexGuard<'a, Store>);

#[cfg(debug_assertions)]
impl Drop for StoreGuard<'_> {
    fn drop(&mut self) {
        STORE_HELD.with(|held| held.set(held.get().saturating_sub(1)));
    }
}

#[cfg(debug_assertions)]
impl std::ops::Deref for StoreGuard<'_> {
    type Target = Store;
    fn deref(&self) -> &Store {
        &self.0
    }
}

/// Whether this thread holds the store through `lock_store` (debug builds).
#[cfg(debug_assertions)]
pub(crate) fn store_held() -> bool {
    STORE_HELD.with(|held| held.get() > 0)
}

/// Locks the store; in debug builds the guard marks this thread as its holder. Used where the
/// remote state is read nearby (ponytail: only those paths are tracked, not every store lock).
pub(crate) fn lock_store(store: &Mutex<Store>) -> Result<StoreGuard<'_>> {
    let guard = store.lock().map_err(|e| e.to_string())?;
    #[cfg(debug_assertions)]
    {
        STORE_HELD.with(|held| held.set(held.get() + 1));
        Ok(StoreGuard(guard))
    }
    #[cfg(not(debug_assertions))]
    Ok(guard)
}

/// Records and shows a confirmed automatic stop: its transcript notes and its error event.
pub(crate) fn show_settled_stop(app: &tauri::AppHandle, store: &Arc<Mutex<Store>>, settled: worker_approvals::Settled) {
    if !settled.notes.is_empty() {
        if let Ok(db) = store.lock() {
            for (session_id, text) in &settled.notes {
                if let Err(error) = db.message(session_id, "system", text) {
                    eprintln!("PandaCode: could not record a team worker stop: {error}");
                }
            }
        }
    }
    for event in settled.shown {
        let _ = app.emit("agent-event", event);
    }
}

/// A pooled run moved to another account (any run, a user's too): the old account's open
/// requests are cleared, the task reads as running again, approval cards forwarded to a bot
/// conversation are withdrawn, and the returned cancel events drop the window's cards.
pub(crate) fn settle_account_switch(store: &Arc<Mutex<Store>>, run: &worker_approvals::Run, session_id: &str) -> Vec<AgentEvent> {
    let cancelled = worker_approvals::account_switched(run, session_id);
    if cancelled.is_empty() {
        return cancelled;
    }
    if let Ok(db) = store.lock() {
        if let Err(error) = db.status(session_id, "running") {
            eprintln!("PandaCode: could not update task {session_id} after an account switch: {error}");
        }
    }
    let withdrawn: Vec<String> = cancelled.iter().filter(|e| e.kind == "approval_cancelled").filter_map(|e| e.request_id.clone()).collect();
    bots::approvals_withdrawn(session_id, &withdrawn);
    cancelled
}

/// How a run's end reads: a worker PandaCode stopped for a request it could not resolve
/// failed (its team, the window, the tray and remote clients agree), it was not stopped.
pub(crate) fn run_end(successful: bool, was_stopped: bool, unresolved: bool) -> (bool, &'static str) {
    let stopped = was_stopped && !unresolved;
    let done = if stopped {
        "Turn stopped"
    } else if successful {
        "Turn complete"
    } else {
        "Turn failed"
    };
    (stopped, done)
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use super::*;

    type Worker = (Arc<Mutex<Store>>, worker_approvals::Run, Arc<Mutex<HashMap<String, RunningAgent>>>, AgentEvent);

    fn worker() -> Worker {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let project = store.add_project(&std::env::temp_dir()).unwrap();
        let sid = store.create_session(&project.id, "codex", "default", "full").unwrap().id;
        let (input, _receiver) = tokio::sync::mpsc::unbounded_channel();
        let agent = RunningAgent::new(input, Arc::new(std::sync::atomic::AtomicBool::new(false)));
        let run = worker_approvals::Run::of(&agent);
        let event = AgentEvent { session_id: sid.clone(), kind: "approval_cancelled".into(), text: String::new(), request_id: Some("7".into()), data: None, tool: None };
        (Arc::new(Mutex::new(store)), run, Arc::new(Mutex::new(HashMap::from([(sid, agent)]))), event)
    }

    #[test]
    fn a_workers_plan_exit_is_saved_for_reconnecting_clients() {
        let (store, run, agents, mut event) = worker();
        event.kind = "approval".into();
        event.request_id = Some(format!("{}fixture", providers::PLAN_EXIT_APPROVAL_PREFIX));
        record_request_event(&store, &run, true, &agents, &mut event).unwrap();

        let request_id = event.request_id.as_ref().unwrap();
        assert!(providers::is_plan_exit_approval(request_id));
        assert!(run.approvals.lock().unwrap().contains(request_id));
        assert_eq!(run.requests.lock().unwrap()[request_id].kind, "approval");
        let status: String = store.lock().unwrap().db.query_row(
            "SELECT status FROM sessions WHERE id=?1", [&event.session_id], |row| row.get(0),
        ).unwrap();
        assert_eq!(status, "waiting");
    }

    #[test]
    fn the_registry_guard_marks_only_its_own_thread() {
        let registry: Mutex<HashMap<String, RunningAgent>> = Mutex::default();
        assert!(!registry_held());
        let guard = lock_agents(&registry).unwrap();
        assert!(registry_held());
        assert!(std::thread::spawn(|| !registry_held()).join().unwrap(), "another thread is not marked");
        drop(guard);
        assert!(!registry_held());
    }

    #[test]
    fn the_store_guard_marks_only_its_own_thread() {
        let store = Mutex::new(Store::open(std::path::Path::new(":memory:")).unwrap());
        let guard = lock_store(&store).unwrap();
        assert!(store_held());
        assert!(std::thread::spawn(|| !store_held()).join().unwrap(), "another thread is not marked");
        drop(guard);
        assert!(!store_held());
    }

    /// Non-test code locks the agents registry only through `lock_agents`, so the debug guard
    /// always knows its holder. Test files and each file's trailing test module may lock it bare.
    #[test]
    fn non_test_code_locks_the_agents_registry_only_through_lock_agents() {
        fn scan(dir: &std::path::Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                if path.is_dir() {
                    if name != "tests" {
                        scan(&path, found);
                    }
                    continue;
                }
                if !name.ends_with(".rs") || name.contains("tests") || name == "run_requests.rs" {
                    continue;
                }
                let source = std::fs::read_to_string(&path).unwrap();
                let code = source.split("\n#[cfg(test)]\nmod ").next().unwrap_or_default();
                for (at, _) in code.match_indices("agents.lock()") {
                    let before = &code[..at];
                    let start = before.rfind(|c: char| !(c.is_alphanumeric() || c == '_')).map_or(0, |i| i + 1);
                    // `subagents` is another lock; any other `*agents` binding is the registry.
                    if &before[start..] != "sub" {
                        let line = code[..at].lines().count();
                        found.push(format!("{}:{line}", path.display()));
                    }
                }
            }
        }
        let mut found = Vec::new();
        scan(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut found);
        assert!(found.is_empty(), "lock the agents registry with run_requests::lock_agents: {found:?}");
    }

    #[test]
    #[should_panic(expected = "agents registry locked")]
    fn the_sink_under_the_registry_lock_fails_in_debug_builds() {
        let (store, run, agents, mut event) = worker();
        // Another registry, so the check fires instead of the deadlock it guards against.
        let other: Mutex<HashMap<String, RunningAgent>> = Mutex::default();
        let _held = lock_agents(&other).unwrap();
        let _ = record_request_event(&store, &run, true, &agents, &mut event);
    }
}
