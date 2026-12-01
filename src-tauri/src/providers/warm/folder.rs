//! Folder- and checkout-scoped quiescence: retire every warm spare (pooled or starting) whose
//! working directory is inside a folder, matched off the async runtime and outside the pool lock.
use super::*;

#[derive(Clone, Copy)]
pub(super) enum FolderMatch {
    Subtree,
    Checkout,
}

impl FolderMatch {
    fn resolve(self, folder: &Path) -> PathBuf {
        match self {
            Self::Subtree => resolve_path(folder),
            Self::Checkout => crate::checkout_busy::checkout_identity(folder),
        }
    }
}

/// Pooled spares and in-flight starts (not yet cancelled) with their working directories, copied
/// under the pool lock so filesystem lookups for folder matching run without a lock held.
struct InFolder {
    spares: Vec<(String, PathBuf)>,
    starting: Vec<(u64, String, PathBuf)>,
}

impl InFolder {
    fn snapshot(pool: &Pool) -> Self {
        let locked = spares(pool);
        Self {
            spares: locked.spares.iter().filter_map(|(id, spare)| Some((id.clone(), spare.cwd.clone()?))).collect(),
            starting: locked.starting.iter().filter(|(_, entry)| !entry.cancelled)
                .map(|(token, entry)| (*token, entry.session_id.clone(), entry.cwd.clone())).collect(),
        }
    }

    /// Only the entries inside `folder`. May touch the filesystem: never call it under a lock.
    fn within(self, folder: &Path, resolved: &Path, mode: FolderMatch) -> Self {
        let inside = |cwd: &Path| match mode {
            FolderMatch::Subtree => path_in_folder(cwd, folder, resolved),
            FolderMatch::Checkout => crate::checkout_busy::path_in_checkout_identity(cwd, resolved),
        };
        Self {
            spares: self.spares.into_iter().filter(|(_, cwd)| inside(cwd.as_path())).collect(),
            starting: self.starting.into_iter().filter(|(_, _, cwd)| inside(cwd.as_path())).collect(),
        }
    }

    /// `within`, on a blocking thread so the async runtime never waits on the filesystem.
    async fn within_off_runtime(
        self,
        folder: &Path,
        resolved: &Path,
        mode: FolderMatch,
    ) -> Result<Self, String> {
        if self.is_empty() {
            return Ok(self);
        }
        let folder = folder.to_path_buf();
        let resolved = resolved.to_path_buf();
        tokio::task::spawn_blocking(move || self.within(&folder, &resolved, mode))
            .await
            .map_err(|error| format!("Could not check this folder's warm agents: {error}"))
    }

    fn is_empty(&self) -> bool {
        self.spares.is_empty() && self.starting.is_empty()
    }
}

/// Drop the matched spares still pooled with the same working directory and cancel the matched
/// in-flight starts still present (kept until their guards drop, so `in_flight` never undercounts
/// them), advancing those sessions' launch epochs once so none can race back into the pool.
/// Returns the removed spares (to retire outside the lock) and the affected session IDs.
fn discard_within(pool: &Pool, within: InFolder) -> (Vec<(String, Spare, Pending)>, Vec<String>) {
    let mut locked = spares(pool);
    let ids: Vec<String> = within
        .spares
        .into_iter()
        .filter(|(id, cwd)| locked.spares.get(id).is_some_and(|spare| spare.cwd.as_ref() == Some(cwd)))
        .map(|(id, _)| id)
        .collect();
    let mut affected = ids.clone();
    for (token, id, _) in within.starting {
        let cancelled_now = locked.starting.get_mut(&token).is_some_and(|entry| !std::mem::replace(&mut entry.cancelled, true));
        if cancelled_now && !affected.contains(&id) {
            affected.push(id);
        }
    }
    if !affected.is_empty() {
        // Lock order: SPARES before LAUNCHES (matching `register`).
        let mut launches = LAUNCHES.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        for id in &affected {
            advance_launch_if_present(&mut launches, id);
        }
    }
    let removed = ids
        .into_iter()
        .filter_map(|id| locked.remove(&id, Gone::Discarded).map(|(spare, pending)| (id, spare, pending)))
        .collect();
    (removed, affected)
}

#[cfg(all(test, unix))]
pub(super) fn take_for_discard_in(pool: &Pool, folder: &Path) -> (Vec<(String, Spare, Pending)>, Vec<String>) {
    discard_within(
        pool,
        InFolder::snapshot(pool).within(folder, &resolve_path(folder), FolderMatch::Subtree),
    )
}

#[cfg(test)]
pub(super) fn has_spare_in(pool: &Pool, folder: &Path) -> bool {
    !InFolder::snapshot(pool)
        .within(folder, &resolve_path(folder), FolderMatch::Subtree)
        .is_empty()
}

pub(super) async fn quiesce_pool_spares_in(pool: &Pool, folder: &Path) -> Result<(), String> {
    quiesce_pool_spares_in_mode(pool, folder, FolderMatch::Subtree).await
}

/// Retire every spare in `folder` (folder matching off the runtime and outside the pool lock),
/// wait for their exits, and look again until none is pooled or starting there.
pub(super) async fn quiesce_pool_spares_in_mode(pool: &Pool, folder: &Path, mode: FolderMatch) -> Result<(), String> {
    let wait = async {
        let target = folder.to_path_buf();
        let resolved = tokio::task::spawn_blocking(move || mode.resolve(&target))
            .await
            .map_err(|error| format!("Could not check this folder's warm agents: {error}"))?;
        loop {
            // Cross the spawn gate after reservation so a spawn that already passed its
            // reservation check has registered its pending exit before we inspect the pool.
            let snapshot = {
                let _gate = pool.spawn_gate.lock().unwrap_or_else(|e| e.into_inner());
                InFolder::snapshot(pool)
            };
            let within = snapshot.within_off_runtime(folder, &resolved, mode).await?;
            let (removed, affected) = {
                let _gate = pool.spawn_gate.lock().unwrap_or_else(|e| e.into_inner());
                discard_within(pool, within)
            };
            for (id, spare, pending) in removed {
                retire_now(&id, spare, pending);
            }
            match mode {
                FolderMatch::Subtree => {
                    if !affected.is_empty() {
                        let results = futures_util::future::join_all(affected.iter().map(|id| await_exit(id))).await;
                        if let Some(error) = results.into_iter().find_map(Result::err) {
                            return Err(error);
                        }
                    }
                    await_exits_in(folder).await?;
                }
                // A session-wide wait could include an exit recorded in a different checkout.
                FolderMatch::Checkout => super::exit::await_exits_in_checkout(folder).await?,
            }
            if InFolder::snapshot(pool)
                .within_off_runtime(folder, &resolved, mode)
                .await?
                .is_empty()
            {
                return Ok(());
            }
        }
    };
    tokio::time::timeout(EXIT_HARD_CAP, wait)
        .await
        .map_err(|_| "A previous run in this folder is still shutting down. Try again.".to_string())?
}
