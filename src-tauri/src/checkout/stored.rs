//! The checkout a task works in (Design, Git, Connect): read from the database under the
//! Store lock, then checked on disk only after the lock is released.
use super::{open_checkout_dir, with_verified_worktree, Result};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};
use rusqlite::OptionalExtension;

/// A project or task checkout as stored, before anything touches the disk. Built under the
/// app-wide Store lock from SQLite alone ([`StoredCheckout::from_store`]); [`resolve`]
/// probes the folder after that lock is dropped, on a blocking thread.
///
/// The rules match `Store::raw_workspace_root`: cloud tasks and remote-device mirrors are
/// refused, a task must belong to the project, and the stored path is kept as written, so
/// the design tools open it without following links (a replaced or linked component fails
/// there).
///
/// [`resolve`]: StoredCheckout::resolve
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StoredCheckout {
    path: PathBuf,
    project: Option<PathBuf>,
}

impl StoredCheckout {
    /// Reads the checkout for `project_id` (and `session_id`'s worktree, if any). SQLite
    /// only: no file system access, so the caller may hold the Store lock.
    pub(crate) fn from_store(
        store: &crate::storage::Store,
        project_id: &str,
        session_id: Option<&str>,
    ) -> Result<Self> {
        Self::from_store_for_root(store, project_id, session_id, None)
    }

    /// Reads the checkout for a specific registered workspace root (`None` uses the primary root).
    pub(crate) fn from_store_for_root(
        store: &crate::storage::Store,
        project_id: &str,
        session_id: Option<&str>,
        requested_root: Option<&str>,
    ) -> Result<Self> {
        if let Some(session_id) = session_id {
            if task_has_cloud_record(store, session_id)? {
                return Err(
                    "This task runs on a cloud machine; its files are not on this computer.".into(),
                );
            }
        }
        if let Some(selector) = requested_root.map(str::trim).filter(|s| !s.is_empty()) {
            let (base, worktree) =
                store.workspace_paths_for_root(project_id, session_id, Some(selector))?;
            return Ok(Self {
                project: worktree.as_ref().map(|_| base.clone()),
                path: worktree.unwrap_or(base),
            });
        }
        let project = store.project(project_id)?;
        let worktree = match session_id {
            Some(session_id) => {
                let task = store.session(session_id)?;
                if task.project_id != project_id {
                    return Err("This task does not belong to the selected project.".into());
                }
                // A mirror's checkout is on the other computer, never this disk.
                if let Some(device) = task.remote_device {
                    return Err(format!("This task runs on {}.", device.name));
                }
                task.worktree_path
            }
            None => None,
        };
        Ok(Self {
            project: worktree.as_ref().map(|_| PathBuf::from(&project.path)),
            path: PathBuf::from(worktree.unwrap_or(project.path)),
        })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// The stored path once it is available on disk. A worktree must still have
    /// a local Git registration that points back to its pinned checkout.
    pub(crate) fn resolve(&self) -> Result<PathBuf> {
        self.with_resolved(|root| Ok(root.to_owned()))
    }

    pub(crate) fn with_resolved<T>(&self, action: impl FnOnce(&Path) -> Result<T>) -> Result<T> {
        if let Some(project) = &self.project {
            const UNAVAILABLE: &str =
                "Worktree checkout is unavailable. Its Git metadata is missing or invalid.";
            let checkout = open_checkout_dir(&self.path).map_err(|_| UNAVAILABLE)?;
            let token = checkout
                .verified_worktree_token(project)
                .ok_or(UNAVAILABLE)?;
            drop(checkout);
            return with_verified_worktree(&self.path, project, token, action);
        }
        open_checkout_dir(&self.path).map_err(|_| "Project folder is unavailable.")?;
        action(&self.path)
    }
}

/// SQLite still marks a task as cloud-hosted if its record cannot be decoded.
pub(crate) fn task_has_cloud_record(
    store: &crate::storage::Store,
    session_id: &str,
) -> Result<bool> {
    let cloud = store
        .db
        .query_row(
            "SELECT cloud IS NOT NULL FROM sessions WHERE id=?1",
            [session_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    Ok(cloud.unwrap_or(false))
}

#[cfg(test)]
pub(crate) fn register_test_worktree(main: &Path, worktree: &Path) {
    let main = std::fs::canonicalize(main).unwrap();
    let worktree = std::fs::canonicalize(worktree).unwrap();
    let name = uuid::Uuid::new_v4().simple().to_string();
    let registration = main.join(".git/worktrees").join(name);
    std::fs::create_dir_all(&registration).unwrap();
    std::fs::write(registration.join("HEAD"), "ref: refs/heads/test\n").unwrap();
    std::fs::write(registration.join("commondir"), "../..\n").unwrap();
    let dot_git = worktree.join(".git");
    let (dot_git_path, registration_path) = (dot_git.as_path(), registration.as_path());
    #[cfg(windows)]
    let (dot_git_path, registration_path) = (
        dunce::simplified(dot_git_path),
        dunce::simplified(registration_path),
    );
    std::fs::write(
        registration.join("gitdir"),
        format!("{}\n", dot_git_path.display()),
    )
    .unwrap();
    std::fs::write(
        worktree.join(".git"),
        format!("gitdir: {}\n", registration_path.display()),
    )
    .unwrap();
}

/// The checkout of `project_id`/`session_id`: the Store lock is held only while reading
/// the database, then released before [`StoredCheckout::resolve`] probes the disk.
pub(crate) fn stored_checkout(
    store: &Mutex<crate::storage::Store>,
    project_id: &str,
    session_id: Option<&str>,
) -> Result<StoredCheckout> {
    let store = store.lock().map_err(|e| e.to_string())?;
    StoredCheckout::from_store(&store, project_id, session_id)
}
