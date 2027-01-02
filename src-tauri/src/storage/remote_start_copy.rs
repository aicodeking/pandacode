//! The additive `sessions.remote_start_copy` column: the start's own `last_prompt_at` on a row `remote::mirror::mirror_row` made
//! fresh for a remote start (its prompt lives under the draft it came from), cleared once the row
//! is linked to its host task. An older build does not clear it, but any prompt it sends from that
//! row moves `last_prompt_at`, so the marker no longer matches. Restart cleanup (`sql::DELETE_UNSTARTED_COPIES_SQL`) deletes only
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

    /// Marks the row `id`, whose start was just stamped in `last_prompt_at`, as a fresh copy.
    pub(crate) fn mark_start_copy(&self, id: &str) -> Result<()> {
        self.db.execute("UPDATE sessions SET remote_start_copy=last_prompt_at WHERE id=?1", [id]).map(drop).map_err(|e| e.to_string())
    }

    /// Whether the mirror row `id` has its host task.
    pub(crate) fn start_linked(&self, id: &str) -> Result<bool> {
        self.db.query_row("SELECT remote_device IS NOT NULL AND remote_session IS NOT NULL FROM sessions WHERE id=?1", [id], |row| row.get(0)).map_err(|e| e.to_string())
    }

    /// Notes on a draft that keeps its own row (a published one too) that its start linked, as `session`
    /// ([`Self::queue_elsewhere`]).
    pub(crate) fn mark_draft_linked(&self, id: &str, session: &str) -> Result<()> {
        self.db.execute("UPDATE sessions SET remote_session=?2 WHERE id=?1 AND remote_device IS NULL", [id, session]).map(drop).map_err(|e| e.to_string())
    }

    /// `id` is being sent to another computer: what is queued under it is for that one until the start links
    /// ([`Self::mark_draft_linked`]) or the user says otherwise, however it ends.
    pub(crate) fn mark_unstarted(&self, id: &str) -> Result<()> {
        self.db.execute("UPDATE sessions SET remote_session=?2 WHERE id=?1 AND remote_device IS NULL", [id, super::sql::UNSTARTED]).map(drop).map_err(|e| e.to_string())
    }

    /// A reused draft whose start did not happen is a draft again, its queue marked. False when it was not waiting.
    pub(crate) fn release_reused(&self, id: &str) -> Result<bool> {
        self.db.execute(super::sql::RELEASE_REUSED_SQL, [id]).map(|rows| rows != 0).map_err(|e| e.to_string())
    }

    /// The user asked for the queue of a start that made no task to run here. A linked one's stays refused.
    pub(crate) fn run_queue_here(&self, id: &str) -> Result<()> {
        self.db.execute("UPDATE sessions SET remote_session=NULL WHERE id=?1 AND remote_device IS NULL AND remote_session=?2", [id, super::sql::UNSTARTED]).map(drop).map_err(|e| e.to_string())
    }

    /// Whether what is queued under `id` was meant for another computer, so nothing sends it here by itself:
    /// a `remote_session` without a `remote_device`, which no mirror has. It holds the host task of a draft
    /// whose start linked, or [`super::sql::UNSTARTED`] for a start that failed or was cut off. A message
    /// the user sends in the task itself ends it.
    pub(crate) fn queue_elsewhere(&self, id: &str) -> Result<bool> {
        self.db.query_row(super::sql::QUEUE_ELSEWHERE_SQL, [id], |row| row.get(0)).map_err(|e| e.to_string())
    }

    /// Whether a queue kept from running here belongs to a start that linked, so [`Self::run_queue_here`] leaves it.
    pub(crate) fn queue_linked(&self, id: &str) -> Result<bool> {
        self.db.query_row("SELECT remote_device IS NULL AND remote_session IS NOT NULL AND remote_session<>?2 FROM sessions WHERE id=?1", [id, super::sql::UNSTARTED], |row| row.get(0)).map_err(|e| e.to_string())
    }

    /// Whether `from` has a persisted link to remote mirror `to`, with no local user messages.
    pub(crate) fn draft_linked_to_mirror(&self, from: &str, to: &str) -> Result<bool> {
        self.db.query_row(super::sql::DRAFT_LINKED_TO_MIRROR_SQL, [from, to], |row| row.get(0)).map_err(|e| e.to_string())
    }

    /// Whether `from` is a local draft with no user messages eligible to move entries into pending mirror `to`.
    pub(crate) fn draft_pending_for_mirror(&self, from: &str, to: &str) -> Result<bool> {
        self.db.query_row(super::sql::DRAFT_PENDING_FOR_MIRROR_SQL, [from, to], |row| row.get(0)).map_err(|e| e.to_string())
    }

    /// A failed start's row that must be kept (it holds a message or a queued follow-up, say)
    /// becomes an idle task of this computer that shows `error`. A row that is linked, or already
    /// put back, stays as it is.
    pub(crate) fn keep_unstarted(&self, id: &str, error: &str) -> Result<()> {
        self.in_transaction_immediate(|| {
            let rows = self
                .db
                .execute(super::sql::KEEP_UNSTARTED_SQL, [id])
                .map_err(|e| e.to_string())?;
            if rows == 0 { Ok(()) } else { self.message(id, "error", error) }
        })
    }
}
