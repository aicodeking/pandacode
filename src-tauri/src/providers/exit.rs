//! Background exit of clean Claude-family runs: `reap` finishes the process after the run
//! returns, and `await_exit` makes the next same-session launch wait for it.

use super::{wait_child, BACKGROUND_EXIT_WAIT, Child, ChildStdin, ChildStdout, ProcessGroup, StderrReader, EXIT_HARD_CAP, EXIT_WAIT};
use crate::checkout_busy::{any_operation_reserved, checkout_identity, path_in_checkout_identity};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex, OnceLock},
    time::Duration,
};
use tokio::time::Instant;

/// Set when something is actually waiting for a pending exit: its reap then escalates at
/// `EXIT_WAIT` after it began (as before the background reap) instead of `BACKGROUND_EXIT_WAIT`.
type Hurry = Arc<tokio::sync::watch::Sender<bool>>;

/// Hurry signals of the pending exits, by session id.
fn hurries() -> &'static Mutex<HashMap<String, Vec<Hurry>>> {
    static HURRIES: OnceLock<Mutex<HashMap<String, Vec<Hurry>>>> = OnceLock::new();
    HURRIES.get_or_init(Default::default)
}

fn hurry_session(session_id: &str) {
    if let Some(pending) = hurries().lock().unwrap_or_else(|p| p.into_inner()).get(session_id) {
        for hurry in pending {
            hurry.send_replace(true);
        }
    }
}

#[derive(Clone)]
pub(super) struct ExitEntry {
    pub(super) exiting: tokio::sync::watch::Receiver<()>,
    pub(super) cwd: Option<PathBuf>,
    pub(super) call_stopped: Option<Arc<AtomicBool>>,
}

/// Every pending exit of a session, oldest first: each keeps its own `cwd`, so a newer exit in
/// another folder never hides an older one from `await_exits_in`.
pub(super) type Registry = Mutex<HashMap<String, Vec<ExitEntry>>>;

/// Processes of clean Claude-family runs still exiting, by session id, and saved-tool invocations
/// still working in a checkout. Claude Code's natural exit
/// after its `result` frame is within `BACKGROUND_EXIT_WAIT` (`EXIT_WAIT` once a launch waits); the run returns at once and `reap` waits instead.
/// The sender drops when the process (and its group) is gone, or if the reaper is dropped.
pub(super) fn exit_registry() -> &'static Registry {
    static EXITING: OnceLock<Registry> = OnceLock::new();
    EXITING.get_or_init(Default::default)
}

fn clear_exit(id: &str, exiting: &tokio::sync::watch::Receiver<()>) {
    let mut registry = exit_registry().lock().unwrap_or_else(|p| p.into_inner());
    if let Some(entries) = registry.get_mut(id) {
        entries.retain(|entry| !entry.exiting.same_channel(exiting));
        if entries.is_empty() {
            registry.remove(id);
        }
    }
}

/// The blocking runner holds this through process cleanup. Waiters resolve when it drops,
/// even if the runtime dropped the handler that started the runner.
pub(crate) struct CheckoutWorkGuard {
    id: String,
    exiting: tokio::sync::watch::Receiver<()>,
    _done: tokio::sync::watch::Sender<()>,
}

impl Drop for CheckoutWorkGuard {
    fn drop(&mut self) {
        clear_exit(&self.id, &self.exiting);
    }
}

/// Register a saved tool by checkout. Its per-call key keeps the work visible to checkout
/// busy checks even when they exclude the task that requested the mutation.
pub(crate) fn track_checkout_work(cwd: PathBuf, call_stopped: Arc<AtomicBool>) -> CheckoutWorkGuard {
    let id = format!("saved-tool:{}", uuid::Uuid::new_v4());
    let (done, exiting) = tokio::sync::watch::channel(());
    exit_registry().lock().unwrap_or_else(|p| p.into_inner()).insert(
        id.clone(),
        vec![ExitEntry { exiting: exiting.clone(), cwd: Some(cwd), call_stopped: Some(call_stopped) }],
    );
    CheckoutWorkGuard { id, exiting, _done: done }
}

/// Snapshot of `(session_id, cwd)` for every pending or in-flight exit in the registry.
pub(crate) fn pending_exits() -> Vec<(String, Option<PathBuf>)> {
    exit_registry()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .iter()
        .flat_map(|(session_id, entries)| entries.iter().map(|entry| (session_id.clone(), entry.cwd.clone())))
        .collect()
}

/// Before any same-session launch, require the previous reaper to finish so the new
/// process never reads a half-flushed session file. Other sessions do not wait.
/// Delayed reaping may exceed the normal escalation time; the hard cap fails the
/// launch instead of treating a timeout as confirmed exit. No mutex is held while waiting.
pub(crate) async fn await_exit(session_id: &str) -> Result<(), String> {
    await_exit_with_cap(session_id, EXIT_HARD_CAP).await
}

/// `await_exit` that never hurries the reap: for a waiter that is not itself waiting on the
/// user's next turn (the warm spare, a Turn check), so the CLI keeps its natural exit up to
/// `BACKGROUND_EXIT_WAIT`. The same hard cap applies.
pub(crate) async fn await_exit_patiently(session_id: &str) -> Result<(), String> {
    wait_exit(session_id, EXIT_HARD_CAP, false).await
}

pub(super) async fn await_exit_with_cap(session_id: &str, cap: Duration) -> Result<(), String> {
    wait_exit(session_id, cap, true).await
}

async fn wait_exit(session_id: &str, cap: Duration, hurry: bool) -> Result<(), String> {
    // One cap for the whole wait, which follows the chain: an exit registered while this one
    // ran (a pending spare killed, then retired) waits on it, so look again until none is left.
    let wait = async {
        // A finished exit left in place (not removed) must not be waited on again.
        let mut waited: Vec<tokio::sync::watch::Receiver<()>> = Vec::new();
        loop {
            let fresh: Vec<_> = exit_registry()
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(session_id)
                .into_iter()
                .flatten()
                .map(|entry| &entry.exiting)
                .filter(|exiting| !waited.iter().any(|done| done.same_channel(exiting)))
                .cloned()
                .collect();
            if fresh.is_empty() {
                return;
            }
            if hurry {
                hurry_session(session_id);
            }
            for mut exiting in fresh {
                // Sender closure is the reaper's completion signal.
                let _ = exiting.changed().await;
                waited.push(exiting);
            }
        }
    };
    tokio::time::timeout(cap, wait)
        .await
        .map_err(|_| "The previous run of this conversation is still shutting down. Try again.".to_string())
}

/// Wait until every process in the registry has exited, or `cap` passes, whichever is first
/// (the app quitting: nothing may be left half-flushed). Never fails and never hangs; a miss of
/// the cap just returns. No mutex is held while waiting and no store lock is taken.
pub(crate) async fn await_all_exits(cap: Duration) {
    wait_all(exit_registry(), cap).await;
}

// Folder matching shared with warm spares and the checkout guard (`checkout_busy.rs`).
pub(crate) use crate::path_match::{path_in_folder, resolve_path};

/// Wait until every pending exit whose recorded working directory lies in `folder` has exited
/// (hurrying them as `await_exit` does), bounded by `EXIT_HARD_CAP`.
pub(crate) async fn await_exits_in(folder: &Path) -> Result<(), String> {
    wait_in(exit_registry(), folder, EXIT_HARD_CAP, true, WaitScope::Folder).await
}

/// Wait for pending exits in this checkout, excluding independent linked worktrees below it.
pub(crate) async fn await_exits_in_checkout(folder: &Path) -> Result<(), String> {
    wait_in(exit_registry(), folder, EXIT_HARD_CAP, true, WaitScope::Checkout).await
}

/// Patient version of [`await_exits_in_checkout`] for Turn checks and Connect saves, bounded by
/// `EXIT_HARD_CAP`.
pub(crate) async fn await_exits_in_checkout_patiently(folder: &Path) -> Result<(), String> {
    wait_in(exit_registry(), folder, EXIT_HARD_CAP, false, WaitScope::Checkout).await
}

/// Wait before starting a saved tool so a retry cannot overlap a canceled one: only saved-tool
/// calls in this checkout that were stopped (`call_stopped` set) are awaited, and hurried.
/// Active tool calls run in parallel, and other tasks' turn-end reaps and warm-spare
/// retirements never delay a tool. Checkout mutations use the full checkout wait.
pub(crate) async fn await_checkout_before_tool(folder: &Path) -> Result<(), String> {
    wait_in(exit_registry(), folder, EXIT_HARD_CAP, true, WaitScope::BeforeTool).await
}

/// A saved-tool call (`track_checkout_work`) whose caller stopped it: its process may still be
/// shutting down. Running calls and turn-end or spare exits (no `call_stopped`) are not.
fn canceled_tool_call(entry: &ExitEntry) -> bool {
    entry.call_stopped.as_ref().is_some_and(|flag| flag.load(Ordering::SeqCst))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WaitScope {
    Folder,
    Checkout,
    BeforeTool,
}

async fn wait_in(registry: &Registry, folder: &Path, cap: Duration, hurry: bool, scope: WaitScope) -> Result<(), String> {
    let wait = async {
        let mut resolved = None;
        let mut waited: Vec<tokio::sync::watch::Receiver<()>> = Vec::new();
        loop {
            let snapshot: Vec<_> = registry
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .iter()
                .flat_map(|(id, entries)| entries.iter().map(move |entry| (id, entry)))
                .filter_map(|(id, entry)| {
                    if scope == WaitScope::BeforeTool && !canceled_tool_call(entry) {
                        return None;
                    }
                    if waited.iter().any(|done| done.same_channel(&entry.exiting)) {
                        return None;
                    }
                    entry.cwd.as_ref().map(|cwd| (id.clone(), cwd.clone(), entry.exiting.clone()))
                })
                .collect();
            if snapshot.is_empty() {
                return Ok::<(), String>(());
            }
            let target = folder.to_path_buf();
            let previous = resolved.take();
            let (target_resolved, matching) = tokio::task::spawn_blocking(move || {
                let target_resolved = previous.unwrap_or_else(|| {
                    if scope != WaitScope::Folder {
                        checkout_identity(&target)
                    } else {
                        resolve_path(&target)
                    }
                });
                let matching = snapshot
                    .into_iter()
                    .filter(|(_, cwd, _)| {
                        if scope != WaitScope::Folder {
                            path_in_checkout_identity(cwd, &target_resolved)
                        } else {
                            path_in_folder(cwd, &target, &target_resolved)
                        }
                    })
                    .collect::<Vec<_>>();
                (target_resolved, matching)
            })
            .await
            // Fail closed: skipping the wait could let the folder go while a process still runs in it.
            .map_err(|error| format!("Could not check exiting processes: {error}"))?;
            resolved = Some(target_resolved);
            if matching.is_empty() {
                return Ok(());
            }
            if hurry {
                for (session_id, _, _) in &matching {
                    hurry_session(session_id);
                }
            }
            for (_, _, mut exiting) in matching {
                // Sender closure is the reaper's completion signal.
                let _ = exiting.changed().await;
                waited.push(exiting);
            }
        }
    };
    tokio::time::timeout(cap, wait)
        .await
        .map_err(|_| crate::checkout_busy::RUN_SHUTTING_DOWN.to_owned())?
}

/// `await_all_exits` over a given registry. Exits registered while waiting (a pending spare
/// killed, then retired) are waited for too, so it looks again until nothing new is left.
pub(super) async fn wait_all(registry: &Registry, cap: Duration) {
    let wait = async {
        let mut waited: Vec<tokio::sync::watch::Receiver<()>> = Vec::new();
        loop {
            let fresh: Vec<_> = registry
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .values()
                .flatten()
                .map(|entry| &entry.exiting)
                .filter(|exiting| !waited.iter().any(|done| done.same_channel(exiting)))
                .cloned()
                .collect();
            if fresh.is_empty() {
                return;
            }
            for mut exiting in fresh {
                // Sender closure is the reaper's completion signal.
                let _ = exiting.changed().await;
                waited.push(exiting);
            }
        }
    };
    let _ = tokio::time::timeout(cap, wait).await;
}

/// Register `task`'s exit under the session and run it in the background: it waits for any exit
/// already registered for the session, then for `task`, then clears its own registration (never
/// a newer one). The one path every process removal takes (`reap`, `warm::retire`), so a
/// same-session launch (`await_exit`) always waits for the last of them. Outside a runtime
/// nothing can wait and `task` is dropped (its process dies with it).
#[cfg(all(test, unix))]
pub(super) fn spawn_exit(session_id: &str, task: impl std::future::Future<Output = ()> + Send + 'static) {
    spawn_exit_in_cwd(session_id, None, task);
}

pub(super) fn spawn_exit_in_cwd(
    session_id: &str,
    cwd: Option<PathBuf>,
    task: impl std::future::Future<Output = ()> + Send + 'static,
) {
    spawn_exit_hurried(session_id, cwd, |_| task);
}

/// `spawn_exit` for a task that can shorten its own wait: it receives the hurry signal.
fn spawn_exit_hurried<F: std::future::Future<Output = ()> + Send + 'static>(
    session_id: &str,
    cwd: Option<PathBuf>,
    make: impl FnOnce(tokio::sync::watch::Receiver<bool>) -> F,
) {
    let Ok(runtime) = tokio::runtime::Handle::try_current() else { return };
    let hurry: Hurry = Arc::new(tokio::sync::watch::channel(false).0);
    let task = make(hurry.subscribe());
    hurries().lock().unwrap_or_else(|p| p.into_inner()).entry(session_id.to_owned()).or_default().push(hurry.clone());
    let (done, exiting) = tokio::sync::watch::channel(());
    let previous = {
        let mut registry = exit_registry().lock().unwrap_or_else(|p| p.into_inner());
        let entries = registry.entry(session_id.to_owned()).or_default();
        let previous = entries.last().map(|entry| entry.exiting.clone());
        // Earlier entries keep their own `cwd` (a folder wait still finds them); an exit without
        // one inherits the latest, as it continues that run in the same folder.
        let cwd = cwd.or_else(|| entries.last().and_then(|entry| entry.cwd.clone()));
        entries.push(ExitEntry { exiting: exiting.clone(), cwd, call_stopped: None });
        previous
    };
    // Built before the spawn, so a panicking task, a canceled one, or a runtime that drops it
    // unpolled still clears its registration instead of leaving the checkout busy until restart.
    let cleanup = ExitCleanup { session_id: session_id.to_owned(), hurry, exiting, _done: done };
    runtime.spawn(async move {
        let _cleanup = cleanup;
        if let Some(mut previous) = previous {
            // Sender closure is the earlier exit's completion signal.
            let _ = previous.changed().await;
        }
        task.await;
    });
}

/// Clears one `spawn_exit_hurried` registration (its hurry signal, then its registry entry) and
/// then signals waiters, when the background exit finishes, panics or is dropped.
struct ExitCleanup {
    session_id: String,
    hurry: Hurry,
    exiting: tokio::sync::watch::Receiver<()>,
    _done: tokio::sync::watch::Sender<()>,
}

impl Drop for ExitCleanup {
    fn drop(&mut self) {
        {
            let mut all = hurries().lock().unwrap_or_else(|p| p.into_inner());
            if let Some(list) = all.get_mut(&self.session_id) {
                list.retain(|other| !Arc::ptr_eq(other, &self.hurry));
                if list.is_empty() {
                    all.remove(&self.session_id);
                }
            }
        }
        clear_exit(&self.session_id, &self.exiting);
        // `_done` drops after this body, so waiters wake only once the entry is gone.
    }
}

/// A process about to exist: held from before `spawn` until the spare owns it (pooled, or killed
/// and retired), so a launch or the harness console that calls `await_exit` in between waits
/// instead of resuming the session beside it. Dropping it resolves the wait.
pub(super) struct Pending {
    _guard: Option<tokio::sync::oneshot::Sender<()>>,
}

impl Pending {
    /// Nothing to wait for (a stub that spawns no process).
    #[cfg(all(test, unix))]
    pub(super) fn none() -> Self {
        Pending { _guard: None }
    }
}

/// Register an exit for a process that is about to start or retire under `session_id` (and
/// optional working directory `cwd`). The caller drops the guard as soon as the process is
/// registered (`warm::register`), retired (`warm::retire`), or was never started; `await_exit`'s
/// hard cap still bounds any wait.
pub(super) fn pending_in_cwd(session_id: &str, cwd: Option<PathBuf>) -> Pending {
    let (guard, released) = tokio::sync::oneshot::channel::<()>();
    // The guard's sender closing is the signal; the value is never sent.
    spawn_exit_in_cwd(session_id, cwd, async move { let _ = released.await; });
    Pending { _guard: Some(guard) }
}

/// Test seam: an exit registered for `session_id` until the returned guard drops.
#[cfg(test)]
pub(crate) fn hold_for_test(session_id: &str) -> Box<dyn std::any::Any + Send> {
    Box::new(pending_in_cwd(session_id, None))
}

/// Test seam: an exit registered for `session_id` in `cwd` until the returned guard drops.
#[cfg(test)]
pub(crate) fn hold_in_cwd_for_test(session_id: &str, cwd: PathBuf) -> Box<dyn std::any::Any + Send> {
    Box::new(pending_in_cwd(session_id, Some(cwd)))
}

/// Kill a process the caller owns in pieces and cannot use (a spare that left the pool, or a
/// launch whose streams were unavailable) and register its exit under the session, so the next
/// same-session launch waits until it is really gone.
pub(super) fn retire_parts_in_cwd(
    session_id: &str,
    mut child: Child,
    group: ProcessGroup,
    server: Option<super::mcp_host::Server>,
    cwd: Option<PathBuf>,
) {
    drop(group);
    let _ = child.start_kill();
    spawn_exit_in_cwd(session_id, cwd, async move {
        let _ = child.wait().await;
        drop(server);
    });
}

/// How long an unused warm spare retired in the background (`retire_gracefully_in_cwd`) may take
/// to exit on its own once its stdin closes before it is killed.
pub(super) const SPARE_RETIRE_WAIT: Duration = Duration::from_secs(2);

/// Close stdin and drain both output pipes so an unused spare can run its `SessionEnd` hooks.
/// Kill it after `SPARE_RETIRE_WAIT` or when `await_exit` hurries it. With no piped stdin or
/// while a checkout operation holds a reservation, kill it without starting the hooks.
pub(super) fn retire_gracefully_in_cwd(session_id: &str, mut child: Child, group: ProcessGroup, server: Option<super::mcp_host::Server>, cwd: Option<PathBuf>) {
    if child.stdin.is_none() {
        retire_parts_in_cwd(session_id, child, group, server, cwd);
        return;
    }
    let checkout = cwd.clone();
    spawn_exit_hurried(session_id, cwd, move |mut hurry| async move {
        // Publish the exit before looking for a reservation. A Connect save publishes its
        // reservation before waiting for published exits, so one side always sees the other.
        let reserved = match checkout {
            Some(cwd) => tokio::task::spawn_blocking(move || any_operation_reserved(&cwd)).await.unwrap_or(true),
            None => false,
        };
        let drains = if !reserved && !*hurry.borrow() {
            drop(child.stdin.take());
            let stdout = child.stdout.take().map(|mut stdout| tokio::spawn(async move { tokio::io::copy(&mut stdout, &mut tokio::io::sink()).await.ok() }));
            let stderr = child.stderr.take().map(|mut stderr| tokio::spawn(async move { tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await.ok() }));
            let hurried = async {
                let _ = hurry.wait_for(|requested| *requested).await;
            };
            tokio::select! {
                _ = child.wait() => {}
                () = tokio::time::sleep(SPARE_RETIRE_WAIT) => {}
                () = hurried => {}
            }
            [stdout, stderr]
        } else {
            [None, None]
        };
        // Keep stdin open on the hard-kill path until termination has been requested.
        drop(group);
        let _ = child.start_kill();
        let _ = child.wait().await;
        for drain in drains.into_iter().flatten() {
            drain.abort();
        }
        drop(server);
    });
}

/// The one log line for a reaped process that exited nonzero.
pub(super) fn exit_note(session_id: &str, status: std::process::ExitStatus) -> Option<String> {
    (!status.success()).then(|| format!("The CLI of session {session_id} exited with {status} after finishing its turn"))
}

/// Process handles handed to [`reap`] once a clean Claude-family run finishes.
pub(super) struct Reaped {
    pub(super) session_id: String,
    pub(super) cwd: Option<PathBuf>,
    pub(super) child: Child,
    pub(super) stdin: ChildStdin,
    pub(super) stdout: ChildStdout,
    pub(super) group: ProcessGroup,
    pub(super) stderr: StderrReader,
}

/// Finish a clean run's process in the background, with `finish_child`'s escalation. stdin is
/// closed at once, before the wait behind any earlier exit of the session, so the CLI never
/// idles with it open. Both output streams are drained while it flushes after `result`.
/// A nonzero exit logs only its session and status. Child output can contain credentials.
pub(super) fn reap(reaped: Reaped) {
    reap_with_log(reaped, |note| eprintln!("{note}"));
}

pub(super) fn reap_with_log(reaped: Reaped, log: impl FnOnce(String) + Send + 'static) {
    let Reaped { session_id, cwd, mut child, stdin, mut stdout, mut group, stderr } = reaped;
    // Outside a runtime nothing can drain or wait; the process dies with its handles.
    let Ok(runtime) = tokio::runtime::Handle::try_current() else { return };
    drop(stdin);
    // Drained at once, not after an earlier exit of the session: a full pipe would stall the
    // flushing process and so the very exit this waits for.
    let drain = runtime.spawn(async move {
        let mut sink = tokio::io::sink();
        let _ = tokio::io::copy(&mut stdout, &mut sink).await;
    });
    let id = session_id.clone();
    let began = Instant::now();
    spawn_exit_hurried(&session_id, cwd, move |hurry| async move {
        wait_natural_exit(&mut child, hurry, began).await;
        // Past the natural deadline this escalates at once; a finished exit just returns.
        let (status, escalated) = wait_child(&mut child, &mut group, Duration::ZERO).await;
        drain.abort();
        if escalated {
            // The status is PandaCode's own SIGTERM/SIGKILL, not a CLI failure.
            log(format!("The CLI of session {id} was still exiting after {:.1}s and was stopped", began.elapsed().as_secs_f32()));
        } else if let Some(note) = status.and_then(|status| exit_note(&id, status)) {
            log(note);
        }
        drop(stderr);
    });
}

/// Wait for the process to exit on its own: until `BACKGROUND_EXIT_WAIT` after the reap began,
/// or once hurried (a real launch waits) until `EXIT_WAIT` after it began, or at once if later.
async fn wait_natural_exit(child: &mut Child, mut hurry: tokio::sync::watch::Receiver<bool>, began: Instant) {
    let deadline = async {
        let patient = tokio::time::sleep_until(began + BACKGROUND_EXIT_WAIT);
        tokio::pin!(patient);
        loop {
            tokio::select! {
                () = &mut patient => return,
                changed = hurry.changed() => {
                    if changed.is_err() || *hurry.borrow() {
                        tokio::time::sleep_until(began + EXIT_WAIT).await;
                        return;
                    }
                }
            }
        }
    };
    tokio::select! {
        _ = child.wait() => {}
        () = deadline => {}
    }
}

/// Default-on marker switch (shared by the desktop app and headless host): with it present every
/// clean run finishes its process before returning, as managed workers and cloud runs always do.
const BACKGROUND_REAP_OFF_FILE: &str = "background-reap-off";

#[cfg(test)]
thread_local! {
    static BACKGROUND_REAP_OVERRIDE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// On while the marker is absent, read off the async runtime through the handle both entry points
/// save (`app_marker::init`). An unreadable settings folder, or no handle in production, fails
/// closed (finish in the run); unit tests default on unless overridden via the thread-local.
pub(super) async fn background_reap_enabled_off_runtime() -> bool {
    #[cfg(test)]
    if let Some(enabled) = BACKGROUND_REAP_OVERRIDE.with(std::cell::Cell::get) {
        return enabled;
    }
    crate::app_marker::default_on_off_runtime(BACKGROUND_REAP_OFF_FILE).await
}

#[cfg(test)]
#[path = "exit_unit_tests.rs"]
mod unit_tests;
