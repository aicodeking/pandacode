//! The additive `sessions.remote_start_copy` column: 1 on a row `remote::mirror::mirror_row` made
//! fresh for a remote start (its prompt lives under the draft it came from), cleared once the row
//! is linked to its host task. Restart cleanup (`sql::DELETE_UNSTARTED_COPIES_SQL`) deletes only
//! marked rows. Additive like `queued_messages.unattended`, so `user_version` stays 37; rows from
//! older builds default to 0 and are never deleted by that cleanup.

use super::Result;
use rusqlite::{Connection, TransactionBehavior};

const PRESENT: &str =
    "SELECT EXISTS(SELECT 1 FROM pragma_table_info('sessions') WHERE name='remote_start_copy')";

fn present(db: &Connection) -> Result<bool> {
    db.query_row(PRESENT, [], |row| row.get(0)).map_err(|e| e.to_string())
}

/// Adds the column on every writable open; a database that has it takes one read.
pub(super) fn ensure_column(db: &mut Connection) -> Result<()> {
    if present(db)? {
        return Ok(());
    }
    let upgrade = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    // Another app instance may have added it while this one waited.
    if !present(&upgrade)? {
        upgrade
            .execute_batch("ALTER TABLE sessions ADD COLUMN remote_start_copy INTEGER NOT NULL DEFAULT 0;")
            .map_err(|e| e.to_string())?;
    }
    upgrade.commit().map_err(|e| e.to_string())
}

impl super::Store {
    /// Whether a failed start may delete the row `id`: the one rule restart cleanup also uses
    /// (`sql::UNSTARTED_COPY_SQL`).
    pub(crate) fn unstarted_copy(&self, id: &str) -> Result<bool> {
        self.db.query_row(super::sql::UNSTARTED_COPY_SQL, [id], |row| row.get(0)).map_err(|e| e.to_string())
    }

    /// The window took the row `id` as its task (a start whose reply was lost): it is no longer a
    /// copy that may be deleted, whatever the start's outcome.
    pub(crate) fn adopt_start_copy(&self, id: &str) -> Result<()> {
        self.db.execute("UPDATE sessions SET remote_start_copy=0 WHERE id=?1", [id]).map(|_| ()).map_err(|e| e.to_string())
    }
}
