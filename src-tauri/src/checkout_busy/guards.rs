//! Turn-check checkout preparation and worktree merge/removal guards, split from
//! `checkout_busy.rs` so both modules stay compact.
use super::{
    await_exits_until_deadline, blocker_in_state, checkout_blocker_excluding, checkout_identity,
    exit_deadline, path_in_checkout_identity, pending_exit_sessions_in_state, publish_reservation,
    session_holds_checkout, subtree_blocker_excluding, Blocker, Reservation, ReservationKind,
    ReservationScope,
};
use crate::storage::{Session, Store};
use crate::{blocking, providers, worktree_paths, AppState, Result};
use std::path::{Path, PathBuf};

#[cfg(test)]
pub(crate) async fn prepare_checkout_for_checks(state: &AppState, session_id: &str, root: &Path) -> Result<Reservation> {
    prepare_checkout_for_checks_until(state, session_id, root, exit_deadline()).await
}

/// Refuses checks while an agent works in the checkout or a worktree operation reserves it,
/// publishes a Turn check reservation (shared with other Turn checks) before inspecting `EXITING`,
/// and patiently waits for exits within `deadline`. Sibling exits match by recorded cwd or
/// persisted workspace root. A check can write files, so its reservation keeps worktree operations
/// and retiring spares' `SessionEnd` hooks out, while leaving pooled and starting warm spares alone
/// and never refusing a launch.
async fn prepare_checkout_for_checks_until(
    state: &AppState,
    session_id: &str,
    root: &Path,
    deadline: tokio::time::Instant,
) -> Result<Reservation> {
    const BUSY: &str = "Wait for the agent to finish first.";
    let root_path = root.to_path_buf();
    // Another Turn check running in the same checkout shares it; only an agent or a worktree
    // operation refuses. Publish before awaiting exits so retiring spares skip `SessionEnd`.
    let reservation =
        publish_reservation(state, vec![root_path.clone()], ReservationScope::Checkout, ReservationKind::Check, BUSY)
            .await?;
    let wait_all = || async {
        providers::await_exit_patiently(session_id).await?;
        providers::await_exits_in_checkout_patiently(root).await?;
        exits_settled_patiently(state, std::slice::from_ref(&root_path), None).await
    };
    await_exits_until_deadline(deadline, wait_all()).await?;
    providers::end_lingering_in_checkout(root).await;
    loop {
        match checkout_blocker_excluding(state, std::slice::from_ref(&root_path), None).await? {
            None | Some(Blocker::Checks) => {
                if providers::pending_exits().iter().any(|(id, _)| id == session_id) {
                    await_exits_until_deadline(deadline, providers::await_exit_patiently(session_id)).await?;
                    continue;
                }
                return Ok(reservation);
            }
            Some(Blocker::Exiting) => await_exits_until_deadline(deadline, wait_all()).await?,
            Some(blocker) => return Err(blocker.refusal(BUSY).to_owned()),
        }
    }
}

/// Non-waiting check for a late pending exit of `session_id` or in `root`'s checkout (excluding
/// independent linked worktrees). Used by `checks::turn_report_after_exit_guarded` after
/// `prepare_checkout_for_checks` already performed the single bounded exit wait.
pub(crate) fn has_pending_exit_in_checkout(session_id: &str, root: &Path) -> bool {
    let exiting = providers::pending_exits();
    if exiting.is_empty() {
        return false;
    }
    if exiting.iter().any(|(id, _)| id == session_id) {
        return true;
    }
    let root_id = checkout_identity(root);
    exiting
        .iter()
        .filter_map(|(_, cwd)| cwd.as_deref())
        .any(|cwd| path_in_checkout_identity(cwd, &root_id))
}

#[derive(Debug)]
pub(crate) enum TaskChecksError {
    Resolve(String),
    Prepare(String),
}

impl TaskChecksError {
    pub(crate) fn into_reason(self) -> String {
        match self {
            Self::Resolve(reason) | Self::Prepare(reason) => reason,
        }
    }
}

/// Resolve using the caller's task access rules, including during post-reservation validation.
pub(crate) async fn prepare_task_checkout_for_checks(
    state: &AppState,
    session_id: &str,
    read_session: fn(&Store, &str) -> Result<Session>,
) -> std::result::Result<(PathBuf, Reservation), TaskChecksError> {
    prepare_task_checkout_for_checks_with(state, session_id, || {
        let store = state.store.clone();
        let session_id = session_id.to_owned();
        blocking(move || {
            let store = store.lock().map_err(|e| e.to_string())?;
            let task = read_session(&store, &session_id)?;
            store.workspace_root(&task.project_id, Some(&session_id))
        })
    })
    .await
}

pub(super) async fn prepare_task_checkout_for_checks_with<F>(
    state: &AppState,
    session_id: &str,
    mut read_root: impl FnMut() -> F,
) -> std::result::Result<(PathBuf, Reservation), TaskChecksError>
where
    F: std::future::Future<Output = Result<PathBuf>>,
{
    let deadline = exit_deadline();
    for _ in 0..4 {
        let root = read_root().await.map_err(TaskChecksError::Resolve)?;
        let reservation = prepare_checkout_for_checks_until(state, session_id, &root, deadline)
            .await
            .map_err(TaskChecksError::Prepare)?;
        if read_root().await.map_err(TaskChecksError::Resolve)? == root {
            return Ok((root, reservation));
        }
        drop(reservation);
    }
    Err(TaskChecksError::Prepare("This task's checkout changed while preparing checks. Try again.".into()))
}

/// Every pending exit (other than `exclude_session`'s) in any checkout of `roots`, by recorded
/// cwd or persisted workspace root, awaited without hurrying, until none is left. Bound it with
/// [`await_exits_until_deadline`].
pub(crate) async fn exits_settled_patiently(state: &AppState, roots: &[PathBuf], exclude_session: Option<&str>) -> Result<()> {
    loop {
        let mut exiting = Vec::new();
        for root in roots {
            exiting.extend(pending_exit_sessions_in_state(state, root).await?);
        }
        exiting.retain(|id| exclude_session != Some(id.as_str()));
        if exiting.is_empty() {
            return Ok(());
        }
        for id in exiting {
            providers::await_exit_patiently(&id).await?;
        }
    }
}

/// Refuses a worktree merge at once while `session_id` is actively running or any OTHER session
/// runs (or has a harness console) in the main checkout or the worktree, or a reservation holds
/// either (operations and Turn checks get their own messages). Other sessions' pending exits
/// and starting or retiring warm spares are awaited patiently instead, as a branch switch and
/// Turn checks do, within one `providers::EXIT_HARD_CAP`; one still going at the cap refuses
/// with [`super::RUN_SHUTTING_DOWN`] like every exit wait. `session_id`'s own pending exit is left
/// to `merge_task_worktree`, which awaits it.
pub(crate) async fn refuse_worktree_merge_busy(state: &AppState, session_id: &str) -> Result<()> {
    refuse_worktree_merge_busy_until(state, session_id, exit_deadline()).await
}

pub(crate) async fn refuse_worktree_merge_busy_until(
    state: &AppState,
    session_id: &str,
    deadline: tokio::time::Instant,
) -> Result<()> {
    const BUSY: &str = "Wait for the agent to finish before merging its worktree.";
    if session_holds_checkout(state, session_id)? {
        return Err(BUSY.into());
    }
    let store = state.store.clone();
    let sid = session_id.to_owned();
    let roots = blocking(move || Ok(worktree_paths(&store, &sid).ok().map(|(main, path, _)| vec![main, path]))).await?;
    let Some(roots) = roots else { return Ok(()) };
    let refuse = |blocker: Option<Blocker>| blocker.map_or(Ok(()), |blocker| Err(blocker.refusal(BUSY).to_owned()));
    loop {
        if session_holds_checkout(state, session_id)? {
            return Err(BUSY.into());
        }
        refuse(blocker_in_state(state, &roots, Some(session_id), false, true, ReservationScope::Checkout).await?)?;
        await_exits_until_deadline(deadline, exits_settled_patiently(state, &roots, Some(session_id))).await?;
        match checkout_blocker_excluding(state, &roots, Some(session_id)).await? {
            None => return Ok(()),
            Some(Blocker::Exiting) => continue,
            blocker => return refuse(blocker),
        }
    }
}

/// Refuses a worktree removal while `session_id` is actively running or any OTHER session (a
/// forked task or team worker sharing `worktree_path`, or an unpersisted worker/spare with
/// matching `cwd`) is actively running or exiting in the worktree, or an active reservation
/// overlaps its subtree. Allows `session_id`'s own pending exit so `remove_task_worktree`
/// quiesces it cleanly.
pub(crate) async fn refuse_worktree_remove_busy(state: &AppState, session_id: &str) -> Result<()> {
    const BUSY: &str = "Stop the agent before removing its worktree.";
    if session_holds_checkout(state, session_id)? {
        return Err(BUSY.into());
    }
    let store = state.store.clone();
    let sid = session_id.to_owned();
    let path = blocking(move || Ok(worktree_paths(&store, &sid).ok().map(|(_, path, _)| path))).await?;
    if let Some(path) = path {
        if let Some(blocker) = subtree_blocker_excluding(state, std::slice::from_ref(&path), Some(session_id)).await? {
            return Err(blocker.refusal(BUSY).into());
        }
    }
    Ok(())
}

/// Refuse while `busy()`, wait for `wait` (the session's CLI exits), then refuse again: a run may
/// have started meanwhile. The one guard of worktree merge and removal.
pub(crate) async fn guard_idle(
    busy: impl Fn() -> bool,
    wait: impl std::future::Future<Output = Result<()>>,
    message: &str,
) -> Result<()> {
    if busy() {
        return Err(message.into());
    }
    wait.await?;
    if busy() {
        return Err(message.into());
    }
    Ok(())
}

/// Refuse other activity before and after retiring this task's CLI. Folder-wide retirement
/// happens after the caller reserves the checkout.
pub(crate) async fn quiesce_worktree<F: std::future::Future<Output = Result<()>>>(
    state: &AppState,
    session_id: &str,
    message: &str,
    refuse_busy: impl Fn() -> F,
) -> Result<()> {
    refuse_busy().await?;
    guard_idle(
        || session_holds_checkout(state, session_id).unwrap_or(true),
        providers::quiesce(session_id),
        message,
    )
    .await?;
    refuse_busy().await
}
