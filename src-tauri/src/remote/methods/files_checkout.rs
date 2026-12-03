//! `files.write`'s checkout guard: reserve the task root's checkout and the saved file's own
//! (it may sit in a nested checkout) together, then revalidate both before writing. Split from `files.rs`.
use super::{names_git, resolve, running_in_state, Target, WRITE_FILE_CHANGED, WRITE_RUNNING, WRITE_TASK_CHANGED};
use crate::checkout_busy::{checkout_identity, Reservation};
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
    for _ in 0..4 {
        let (_, root) = resolve(state, target).await?;
        let checkouts = write_checkouts(&root, path).await?;
        let mut roots = vec![checkouts.root.clone()];
        if checkouts.file != checkouts.root {
            roots.push(checkouts.file.clone());
        }
        for checkout in &roots {
            if running_in_state(state, checkout).await? {
                return Err(WRITE_RUNNING.into());
            }
        }
        let reservation = reserve(roots).await?;
        // Retirement can register after the reservation's idle snapshot. Keep the reservation
        // through the wait and the save so any later retirement skips its SessionEnd hooks.
        if checkouts.file == checkouts.root {
            await_exits_in_checkout_patiently(&checkouts.root).await?;
        } else {
            tokio::try_join!(
                await_exits_in_checkout_patiently(&checkouts.root),
                await_exits_in_checkout_patiently(&checkouts.file),
            )?;
        }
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
