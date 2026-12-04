//! `files.write`'s checkout guard: reserve the task root's checkout and the saved file's own
//! (it may sit in a nested checkout) together, then revalidate both before writing. Split from `files.rs`.
use super::{names_git, resolve, Target, WRITE_FILE_CHANGED, WRITE_RUNNING, WRITE_TASK_CHANGED};
use crate::checkout_busy::{
    active_agents_or_reserved_blocker, checkout_identity, exits_settled_patiently, Reservation, RUN_SHUTTING_DOWN,
};
use crate::providers::exit::await_exits_in_checkout_patiently;
use crate::{AppState, Result};
use std::path::{Path, PathBuf};

#[derive(PartialEq, Eq)]
pub(super) struct WriteCheckouts {
    pub(super) root: PathBuf,
    pub(super) file: PathBuf,
}

/// A save requires an existing file. Containment is checked before probing its Git checkout.
pub(super) fn canonical_write_file(root: &Path, path: &str) -> Result<PathBuf> {
    const UNAVAILABLE: &str = "That file is not available.";
    let base = root.canonicalize().map_err(|_| UNAVAILABLE)?;
    let file = root.join(path).canonicalize().map_err(|_| UNAVAILABLE)?;
    let relative = file.strip_prefix(&base).map_err(|_| UNAVAILABLE)?;
    if relative.as_os_str().is_empty() || names_git(relative) {
        return Err(UNAVAILABLE.into());
    }
    Ok(file)
}

pub(super) fn file_checkout_identity(file: &Path) -> Result<PathBuf> {
    file.parent()
        .map(checkout_identity)
        .ok_or_else(|| "That file is not available.".into())
}

pub(super) async fn write_checkouts(root: &Path, path: &str) -> Result<WriteCheckouts> {
    let (root, path) = (root.to_path_buf(), path.to_owned());
    crate::blocking(move || {
        let file = canonical_write_file(&root, &path)?;
        Ok(WriteCheckouts {
            root: checkout_identity(&root),
            file: file_checkout_identity(&file)?,
        })
    })
    .await
}

/// Wait for pending exits in both checkouts, bounded by the save's single `deadline` so the
/// pre-reservation and post-reservation waits together never exceed one `EXIT_HARD_CAP`.
async fn await_checkouts_exits(
    state: &AppState,
    checkouts: &WriteCheckouts,
    roots: &[PathBuf],
    deadline: tokio::time::Instant,
) -> Result<()> {
    let wait = async {
        if checkouts.file == checkouts.root {
            await_exits_in_checkout_patiently(&checkouts.root).await?;
        } else {
            tokio::try_join!(
                await_exits_in_checkout_patiently(&checkouts.root),
                await_exits_in_checkout_patiently(&checkouts.file),
            )?;
        }
        exits_settled_patiently(state, roots, None).await
    };
    tokio::time::timeout_at(deadline, wait)
        .await
        .map_err(|_| RUN_SHUTTING_DOWN.to_owned())?
}

/// Re-check exits registered after the reservation's idle snapshot, within the same deadline.
async fn await_late_exits(checkouts: &WriteCheckouts, deadline: tokio::time::Instant) -> Result<()> {
    let wait = async {
        if checkouts.file == checkouts.root {
            await_exits_in_checkout_patiently(&checkouts.root).await
        } else {
            tokio::try_join!(
                await_exits_in_checkout_patiently(&checkouts.root),
                await_exits_in_checkout_patiently(&checkouts.file),
            )
            .map(|_| ())
        }
    };
    tokio::time::timeout_at(deadline, wait)
        .await
        .map_err(|_| RUN_SHUTTING_DOWN.to_owned())?
}

/// Worktree creation can move an unstarted task, and a file can resolve inside a nested checkout.
/// Reserve the whole set together, then validate both the task root and the file's checkout.
pub(super) async fn reserve_current_target_checkout<F>(
    state: &AppState,
    target: &Target,
    path: &str,
    mut reserve: impl FnMut(Vec<PathBuf>) -> F,
) -> Result<(PathBuf, PathBuf, Reservation)>
where
    F: std::future::Future<Output = Result<Reservation>>,
{
    let mut changed = WRITE_TASK_CHANGED;
    let deadline = tokio::time::Instant::now() + crate::providers::EXIT_HARD_CAP;
    for _ in 0..4 {
        let (_, root) = resolve(state, target).await?;
        let checkouts = write_checkouts(&root, path).await?;
        let mut roots = vec![checkouts.root.clone()];
        if checkouts.file != checkouts.root {
            roots.push(checkouts.file.clone());
        }
        let reservation = loop {
            if let Some(blocker) = active_agents_or_reserved_blocker(state, &roots).await? {
                return Err(blocker.refusal(WRITE_RUNNING).into());
            }
            await_checkouts_exits(state, &checkouts, &roots, deadline).await?;
            match reserve(roots.clone()).await {
                Ok(reservation) => break reservation,
                Err(error) if error == RUN_SHUTTING_DOWN && tokio::time::Instant::now() < deadline => {}
                Err(error) => return Err(error),
            }
        };
        // Retirement can register after the reservation's idle snapshot. Keep the reservation
        // through the wait and the save so any later retirement skips its SessionEnd hooks.
        await_late_exits(&checkouts, deadline).await?;
        let (_, current_root) = resolve(state, target).await?;
        changed = if current_root != root {
            WRITE_TASK_CHANGED
        } else {
            let current_checkouts = write_checkouts(&root, path)
                .await
                .map_err(|_| WRITE_FILE_CHANGED)?;
            if current_checkouts == checkouts {
                return Ok((root, checkouts.file, reservation));
            }
            WRITE_FILE_CHANGED
        };
        drop(reservation);
    }
    Err(changed.into())
}
