//! Stored fields used to choose a checkout, project or pull request for Connect work.
use crate::storage::{Store, SESSION_NOT_FOUND};
use crate::Result;
use rusqlite::OptionalExtension;

pub(crate) struct Checkout {
    pub project_id: String,
    pub worktree_path: Option<String>,
    pub remote_device: Option<String>,
}

pub(crate) fn checkout(store: &Store, id: &str) -> Result<Checkout> {
    store.db.prepare_cached("SELECT project_id,worktree_path,remote_device FROM sessions WHERE id=?1")
        .and_then(|mut stmt| stmt.query_row([id], |r| Ok(Checkout {
            project_id: r.get(0)?, worktree_path: r.get(1)?, remote_device: r.get(2)?,
        })))
        .optional().map_err(|e| e.to_string())?.ok_or_else(|| SESSION_NOT_FOUND.into())
}

/// Stop routes to either the team or the session. Its decision only needs the saved status.
pub(super) fn team_active(store: &Store, id: &str) -> Result<bool> {
    let status: Option<String> = store.db.prepare_cached(
        "SELECT CASE WHEN json_valid(content,2) THEN json_extract(content,'$.status') END
         FROM architect_teams WHERE session_id=?1")
        .and_then(|mut stmt| stmt.query_row([id], |row| row.get(0)))
        .optional().map_err(|e| e.to_string())?;
    match status.as_deref() {
        Some("running" | "waiting") => Ok(true),
        None | Some("ready" | "paused" | "completed" | "failed") => Ok(false),
        Some(_) => Err("Unknown saved team status.".into()),
    }
}

pub(crate) struct Pull {
    pub number: i64,
    pub url: String,
    pub state: String,
}

pub(crate) fn pull(store: &Store, id: &str) -> Result<Option<Pull>> {
    store.db.prepare_cached("SELECT number,url,state FROM task_links WHERE session_id=?1 AND kind='pull'")
        .and_then(|mut stmt| stmt.query_row([id], |r| Ok(Pull { number: r.get(0)?, url: r.get(1)?, state: r.get(2)? })))
        .optional().map_err(|e| e.to_string())
}
