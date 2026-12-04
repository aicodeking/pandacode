//! The `git` group's checkout guards: refusing while an agent runs or exits in a checkout,
//! the per-checkout Connect Git locks, and the reserve-then-revalidate loops that hold a task's
//! current checkout steady while a change runs. Split from `git.rs`.
use super::{task_root, Ctx, RUNNING};
use crate::checkout_busy::{checkout_identity, publish_checkout_operation, Reservation};
use crate::Result;
use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex, OnceLock, Weak};
use std::time::Duration;
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

/// Shared `EXIT_HARD_CAP` budget across a Connect git call's preflight, post-lock reservation and
/// revalidation attempts (excluding time spent queued on the Connect checkout mutex itself).
pub(super) struct ExitBudget(StdMutex<Duration>);

impl ExitBudget {
    pub(super) fn new() -> Self {
        Self(StdMutex::new(crate::providers::EXIT_HARD_CAP))
    }
}

// ---- shared ----

pub(super) fn is_running(ctx: &Ctx<'_>, session_id: &str) -> Result<bool> {
    is_running_in_state(&ctx.state(), session_id)
}

pub(super) fn is_running_in_state(state: &crate::AppState, session_id: &str) -> Result<bool> {
    // Check `state.agents` before `pending_exits()` so a turn handing off to background reaping cannot slip between them.
    if is_live_in_state(state, session_id)? {
        return Ok(true);
    }
    Ok(crate::providers::pending_exits().iter().any(|(id, _)| id == session_id))
}

/// Whether this task's own run is live (not just its process exiting in the background).
pub(super) fn is_live_in_state(state: &crate::AppState, session_id: &str) -> Result<bool> {
    Ok(crate::run_requests::lock_agents(&state.agents).map_err(|e| e.to_string())?.contains_key(session_id))
}

/// `git.status`'s `running`: a live run is running at once; a run that has only handed off to
/// the background reaper (its CLI still exiting, about 0.5–3 s) is awaited, bounded by
/// `providers::EXIT_HARD_CAP` and never hurried, so the phone's reload at run end reads idle
/// instead of sticking on "The agent is working". An exit slower than the cap reads as running.
pub(super) async fn running_for_status(state: &crate::AppState, session_id: &str) -> Result<bool> {
    if is_live_in_state(state, session_id)? {
        return Ok(true);
    }
    if !is_running_in_state(state, session_id)? {
        return Ok(false);
    }
    if crate::providers::await_exit_patiently(session_id).await.is_err() {
        return Ok(true);
    }
    // A new turn may have started while this waited.
    is_running_in_state(state, session_id)
}

/// Refuses while any agent runs in `root` (another task sharing a main checkout too), a harness
/// console works there, or a checkout reservation holds it (`checkout_busy::CHECKS_RUNNING` when only Turn
/// checks do). When only background exits are left (finished runs whose CLIs are still flushing),
/// waits for them, hurrying their reap as a launch does: the user is waiting on this change.
/// Bounded by `providers::EXIT_HARD_CAP` (an exit still going at the cap refuses with
/// `checkout_busy::RUN_SHUTTING_DOWN`, like every exit wait), then the files.write check repeats
/// (`files::running_in_state`, here with the blocker named).
#[cfg(test)]
pub(super) async fn refuse_running_here(state: &crate::AppState, root: &Path) -> Result<()> {
    refuse_running_here_within(state, root, &ExitBudget::new()).await
}

pub(super) async fn refuse_running_here_within(
    state: &crate::AppState,
    root: &Path,
    budget: &ExitBudget,
) -> Result<()> {
    let roots = [root.to_path_buf()];
    loop {
        refuse_blocked(crate::checkout_busy::active_agent_or_reserved_blocker(state, root).await?)?;
        await_exits_here_for(state, root, None, budget).await?;
        match crate::checkout_busy::checkout_blocker_excluding(state, &roots, None).await? {
            None => return Ok(()),
            Some(crate::checkout_busy::Blocker::Exiting) => continue,
            blocker => return refuse_blocked(blocker),
        }
    }
}

pub(super) fn refuse_blocked(blocker: Option<crate::checkout_busy::Blocker>) -> Result<()> {
    refuse_blocked_with(blocker, RUNNING)
}

pub(super) fn refuse_blocked_with(
    blocker: Option<crate::checkout_busy::Blocker>,
    agent_message: &'static str,
) -> Result<()> {
    blocker.map_or(Ok(()), |blocker| Err(blocker.refusal(agent_message).into()))
}

pub(super) fn session_blocker_in_state(
    state: &crate::AppState,
    session_id: &str,
) -> Result<Option<crate::checkout_busy::Blocker>> {
    // Check live runs and consoles before `pending_exits()` so a turn handing off to background
    // reaping cannot slip between them, and a finished non-reaped turn is never misread as exiting.
    if crate::checkout_busy::session_holds_checkout(state, session_id)? {
        return Ok(Some(crate::checkout_busy::Blocker::Agent));
    }
    if crate::providers::pending_exits().iter().any(|(id, _)| id == session_id) {
        return Ok(Some(crate::checkout_busy::Blocker::Exiting));
    }
    Ok(None)
}

/// Every pending background exit in `root`'s checkout (by recorded cwd or the session's
/// persisted root), plus `session_id`'s own exit when named (`worktree.create`), hurried
/// (escalating at `EXIT_WAIT` instead of `BACKGROUND_EXIT_WAIT`) like
/// `providers::await_exits_in_checkout`: a stage, commit, push, branch switch, worktree create
/// or pull request is user-initiated, and the ordered-lane ones hold Connect's ordered lane. Turn
/// checks and warm spares keep the patient wait. One `providers::EXIT_HARD_CAP` bounds the whole
/// wait through `checkout_busy::await_exits_within_hard_cap`, and an exit still going at the cap
/// refuses with `checkout_busy::RUN_SHUTTING_DOWN`, the answer of every exit wait: the run has
/// finished, so an agent-running message would send the user looking for an agent that is not
/// there. The exit waits inside carry the same cap and the same answer, so whichever timer fires
/// first, the refusal is the same.
pub(super) async fn await_exits_here_for(
    state: &crate::AppState,
    root: &Path,
    session_id: Option<&str>,
    budget: &ExitBudget,
) -> Result<()> {
    let mut remaining = *budget.0.lock().unwrap_or_else(|e| e.into_inner());
    let result = crate::checkout_busy::await_exits_within_budget(&mut remaining, async {
        if let Some(id) = session_id {
            crate::providers::await_exit(id).await?;
        }
        crate::providers::exit::await_exits_in_checkout(root).await?;
        loop {
            let exiting = crate::checkout_busy::pending_exit_sessions_in_state(state, root).await?;
            if exiting.is_empty() {
                return Ok::<(), String>(());
            }
            for id in exiting {
                crate::providers::await_exit(&id).await?;
            }
        }
    })
    .await;
    *budget.0.lock().unwrap_or_else(|e| e.into_inner()) = remaining;
    result
}

#[cfg(test)]
pub(super) async fn await_exits_here(state: &crate::AppState, root: &Path) -> Result<()> {
    await_exits_here_for(state, root, None, &ExitBudget::new()).await
}

pub(super) const WORKTREE_CREATE_BUSY: &str = "Stop the agent before moving this task into a worktree.";

#[cfg(test)]
pub(super) async fn refuse_worktree_create_busy_in_state(
    state: &crate::AppState,
    session_id: &str,
    root: &Path,
) -> Result<()> {
    refuse_worktree_create_busy_in_state_within(state, session_id, root, &ExitBudget::new()).await
}

pub(super) async fn refuse_worktree_create_busy_in_state_within(
    state: &crate::AppState,
    session_id: &str,
    root: &Path,
    budget: &ExitBudget,
) -> Result<()> {
    let roots = [root.to_path_buf()];
    loop {
        if crate::checkout_busy::session_holds_checkout(state, session_id)? {
            return Err(WORKTREE_CREATE_BUSY.into());
        }
        refuse_blocked_with(
            crate::checkout_busy::active_agent_or_reserved_blocker(state, root).await?,
            WORKTREE_CREATE_BUSY,
        )?;
        await_exits_here_for(state, root, Some(session_id), budget).await?;
        if let Some(blocker) = crate::checkout_busy::checkout_blocker_excluding(state, &roots, None).await? {
            if blocker == crate::checkout_busy::Blocker::Exiting {
                continue;
            }
            return refuse_blocked_with(Some(blocker), WORKTREE_CREATE_BUSY);
        }
        match session_blocker_in_state(state, session_id)? {
            None => return Ok(()),
            Some(crate::checkout_busy::Blocker::Exiting) => continue,
            blocker => return refuse_blocked_with(blocker, WORKTREE_CREATE_BUSY),
        }
    }
}

// ---- one change at a time per checkout ----

/// A lock per checkout folder. git.commit, git.push, worktree.merge and worktree.remove run on
/// the Background lane (beside the Ordered one), so without it two calls could change one
/// checkout at once (an index.lock clash, a push of half a commit, a merge over a switch).
pub(super) fn checkout_locks() -> &'static StdMutex<HashMap<PathBuf, Weak<AsyncMutex<()>>>> {
    static LOCKS: OnceLock<StdMutex<HashMap<PathBuf, Weak<AsyncMutex<()>>>>> = OnceLock::new();
    LOCKS.get_or_init(Default::default)
}

/// Held while a call changes these checkouts; dropping it lets the next call in.
#[must_use]
pub(super) struct CheckoutGuard(#[allow(dead_code)] pub(super) Vec<OwnedMutexGuard<()>>);

/// The lock for each resolved path in `roots`, sorted so two callers never wait on each other.
pub(super) fn checkout_lock_list(mut roots: Vec<PathBuf>) -> Vec<Arc<AsyncMutex<()>>> {
    roots.sort();
    roots.dedup();
    let mut table = checkout_locks().lock().unwrap_or_else(|e| e.into_inner());
    table.retain(|_, lock| lock.strong_count() > 0);
    roots
        .into_iter()
        .map(|root| {
            if let Some(lock) = table.get(&root).and_then(Weak::upgrade) {
                return lock;
            }
            let lock = Arc::new(AsyncMutex::new(()));
            table.insert(root, Arc::downgrade(&lock));
            lock
        })
        .collect()
}

/// Waits for each checkout in `roots` in turn (sorted, so two callers never wait on each other).
pub(super) async fn lock_checkouts(roots: Vec<PathBuf>) -> CheckoutGuard {
    let locks = checkout_lock_list(roots);
    let mut guards = Vec::with_capacity(locks.len());
    for lock in locks {
        guards.push(lock.lock_owned().await);
    }
    CheckoutGuard(guards)
}

/// Why an Ordered-lane git call is refused while a Background one holds the checkout.
pub(super) const CHECKOUT_BUSY: &str = "Another git change is running on this checkout — try again in a moment.";

/// Takes each checkout in `roots` without waiting, or refuses with [`CHECKOUT_BUSY`]. For calls
/// on the Ordered lane: waiting there behind a background push or merge would hold up Stop.
pub(super) fn try_lock_checkouts(roots: Vec<PathBuf>) -> Result<CheckoutGuard> {
    let locks = checkout_lock_list(roots);
    let mut guards = Vec::with_capacity(locks.len());
    for lock in locks {
        guards.push(lock.try_lock_owned().map_err(|_| CHECKOUT_BUSY.to_owned())?);
    }
    Ok(CheckoutGuard(guards))
}

pub(super) enum CheckoutWait {
    Wait,
    Try,
}

pub(super) const CHECKOUT_LOCK_ATTEMPTS: usize = 4;

async fn reserve_task_checkout_hurried(
    state: &crate::AppState,
    root: PathBuf,
    await_session: Option<&str>,
    busy: &'static str,
    budget: &ExitBudget,
) -> Result<Reservation> {
    if let Some(id) = await_session {
        if crate::checkout_busy::session_holds_checkout(state, id)? {
            return Err(busy.into());
        }
    }
    // Publish the operation reservation before inspecting `EXITING`, then hurry-await any
    // overlapping exits within the shared `EXIT_HARD_CAP` budget.
    let reservation = publish_checkout_operation(state, vec![root.clone()], busy).await?;
    await_exits_here_for(state, &root, await_session, budget).await?;
    Ok(reservation)
}

/// Desktop worktree attachment uses checkout reservations without taking the Connect Git lock.
/// Validate the task root with both guards held before handing it to a mutation.
#[cfg(test)]
pub(super) async fn lock_and_reserve_current_task_checkout(
    state: &crate::AppState,
    session_id: &str,
    wait: CheckoutWait,
    busy: &'static str,
) -> Result<(CheckoutGuard, Reservation, PathBuf)> {
    lock_and_reserve_current_task_checkout_within(state, session_id, wait, busy, &ExitBudget::new()).await
}

pub(super) async fn lock_and_reserve_current_task_checkout_within(
    state: &crate::AppState,
    session_id: &str,
    wait: CheckoutWait,
    busy: &'static str,
    budget: &ExitBudget,
) -> Result<(CheckoutGuard, Reservation, PathBuf)> {
    lock_and_reserve_current_task_checkout_for(state, session_id, None, wait, busy, budget).await
}

pub(super) async fn lock_and_reserve_current_task_checkout_for(
    state: &crate::AppState,
    session_id: &str,
    await_session: Option<&str>,
    wait: CheckoutWait,
    busy: &'static str,
    budget: &ExitBudget,
) -> Result<(CheckoutGuard, Reservation, PathBuf)> {
    lock_and_reserve_current_task_checkout_with(
        || task_root(state, session_id),
        wait,
        |root| reserve_task_checkout_hurried(state, root, await_session, busy, budget),
    )
    .await
}

pub(super) async fn lock_and_reserve_current_task_checkout_with<Read, Reserve>(
    mut read_root: impl FnMut() -> Read,
    wait: CheckoutWait,
    mut reserve: impl FnMut(PathBuf) -> Reserve,
) -> Result<(CheckoutGuard, Reservation, PathBuf)>
where
    Read: Future<Output = Result<PathBuf>>,
    Reserve: Future<Output = Result<Reservation>>,
{
    let mut root = read_root().await?;
    for _ in 0..CHECKOUT_LOCK_ATTEMPTS {
        let key_root = root.clone();
        // Sibling project folders in one Git checkout share the same lock.
        let key = crate::blocking(move || Ok(checkout_identity(&key_root))).await?;
        let roots = vec![key];
        let guard = match wait {
            CheckoutWait::Wait => lock_checkouts(roots).await,
            CheckoutWait::Try => try_lock_checkouts(roots)?,
        };
        // The reservation rechecks activity while holding the agents lock.
        let reservation = reserve(root.clone()).await?;
        let current = read_root().await?;
        if current == root {
            return Ok((guard, reservation, root));
        }
        drop(reservation);
        drop(guard);
        root = current;
    }
    Err(CHECKOUT_BUSY.into())
}

/// Read both paths together, including a missing worktree that removal can still prune.
pub(super) async fn worktree_checkout_keys(state: &crate::AppState, session_id: &str) -> Result<[PathBuf; 2]> {
    let store = state.store.clone();
    let session_id = session_id.to_owned();
    crate::blocking(move || {
        let (main, worktree, _) = crate::worktree_paths(&store, &session_id)?;
        Ok([
            crate::checkout_busy::checkout_identity(&main),
            crate::checkout_busy::checkout_identity(&worktree),
        ])
    })
    .await
}

pub(super) async fn lock_current_worktree_checkouts(state: &crate::AppState, session_id: &str) -> Result<CheckoutGuard> {
    let mut roots = worktree_checkout_keys(state, session_id).await?;
    for _ in 0..CHECKOUT_LOCK_ATTEMPTS {
        let guard = lock_checkouts(roots.to_vec()).await;
        let current = worktree_checkout_keys(state, session_id).await?;
        if current == roots {
            return Ok(guard);
        }
        roots = current;
    }
    Err(CHECKOUT_BUSY.into())
}
