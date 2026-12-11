//! The PandaOS OS-install lock on a conversation row.
//!
//! The three `sessions` columns are additive, like the version 38 objects: `user_version` stays
//! at [`super::SCHEMA_VERSION`] so older PandaCode releases can still open the database, and
//! every read-write open adds any missing column. Locks only ever turn on, so every read-write
//! open also applies the locks a readable legacy sidecar file lists that the rows do not have yet,
//! in the same transaction; a corrupt sidecar is left alone and the admission check, which also
//! reads the sidecar, keeps failing closed.

use super::{Result, Store, SESSION_NOT_FOUND};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use std::path::Path;

const MARK_PANDAOS_INSTALL_LOCK: &str = "UPDATE sessions SET pandaos_install_locked=1,pandaos_install_host=?2,pandaos_install_op=?3 WHERE id=?1 AND pandaos_install_locked=0";

const INSTALL_LOCK_COLUMNS: [(&str, &str); 3] = [
    ("pandaos_install_locked", "INTEGER NOT NULL DEFAULT 0"),
    ("pandaos_install_host", "TEXT NOT NULL DEFAULT ''"),
    ("pandaos_install_op", "TEXT NOT NULL DEFAULT ''"),
];

fn has_column(db: &Connection, name: &str) -> Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('sessions') WHERE name=?1)",
        [name],
        |row| row.get(0),
    )
    .map_err(|e| e.to_string())
}

fn all_columns_present(db: &Connection) -> Result<bool> {
    for (name, _) in INSTALL_LOCK_COLUMNS {
        if !has_column(db, name)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Whether a listed sidecar lock is missing from its (existing) conversation row.
fn has_unapplied_lock(db: &Connection, locks: &[crate::pandaos::InstallLock]) -> Result<bool> {
    for lock in locks {
        let unapplied: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=?1 AND pandaos_install_locked=0)",
                [&lock.session_id],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?;
        if unapplied {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Adds the install-lock columns a database lacks and applies the legacy sidecar's locks the rows
/// do not have yet. A database with every column and no pending lock takes no write lock.
pub(super) fn ensure_install_lock_columns(db: &mut Connection, path: &Path) -> Result<()> {
    let locks = path
        .parent()
        .and_then(|dir| crate::pandaos::load_install_locks(dir).ok())
        .unwrap_or_default();
    if all_columns_present(db)? && !has_unapplied_lock(db, &locks)? {
        return Ok(());
    }
    let upgrade = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    // Another app instance may have added them while this one waited.
    for (name, definition) in INSTALL_LOCK_COLUMNS {
        if !has_column(&upgrade, name)? {
            upgrade
                .execute_batch(&format!("ALTER TABLE sessions ADD COLUMN {name} {definition};"))
                .map_err(|e| e.to_string())?;
        }
    }
    {
        let mut mark = upgrade.prepare(MARK_PANDAOS_INSTALL_LOCK).map_err(|e| e.to_string())?;
        for lock in &locks {
            mark.execute(params![lock.session_id, lock.host, lock.operation])
                .map_err(|e| e.to_string())?;
        }
    }
    upgrade.commit().map_err(|e| e.to_string())
}

impl Store {
    pub(crate) fn mark_pandaos_install_locked(&self, session_id: &str, host: &str, op: &str) -> Result<()> {
        crate::pandaos::validate_install_operation(op)?;
        let changed = self
            .db
            .execute(MARK_PANDAOS_INSTALL_LOCK, params![session_id, host, op])
            .map_err(|e| e.to_string())?;
        if changed == 0 && !self.is_pandaos_install_locked(session_id)? {
            return Err("Could not lock the PandaOS install chat.".into());
        }
        Ok(())
    }

    /// Whether the conversation is a locked PandaOS install chat (its row or the legacy sidecar).
    pub(crate) fn is_pandaos_install_locked(&self, session_id: &str) -> Result<bool> {
        let locked: bool = self
            .db
            .query_row(
                "SELECT pandaos_install_locked FROM sessions WHERE id=?1",
                [session_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?
            .ok_or(SESSION_NOT_FOUND)?;
        Ok(locked
            || self
                .path
                .parent()
                .is_some_and(|dir| crate::pandaos::is_install_locked_in(dir, session_id)))
    }
}
