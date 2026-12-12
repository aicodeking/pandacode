//! The additive `queued_messages.unattended` column: whether nobody at this Mac queued a message
//! (a schedule, an agent tool, Connect, a bot), so its turn gets no host computer tools when the
//! webview delivers it. Additive like `projects.display_name`, so `user_version` stays 37.

use super::Result;
use rusqlite::{Connection, TransactionBehavior};

const PRESENT: &str =
    "SELECT EXISTS(SELECT 1 FROM pragma_table_info('queued_messages') WHERE name='unattended')";

fn present(db: &Connection) -> Result<bool> {
    db.query_row(PRESENT, [], |row| row.get(0)).map_err(|e| e.to_string())
}

/// Adds the column on every writable open; a database that has it takes one read. Rows from
/// before were never recorded, so they default to 1 (unattended): an old row from a schedule or
/// an agent fails closed and never reaches computer tools. Older releases that insert without
/// the column get the same default.
pub(super) fn ensure_column(db: &mut Connection) -> Result<()> {
    if present(db)? {
        return Ok(());
    }
    #[cfg(test)]
    race::run();
    let upgrade = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    // Another app instance may have added it while this one waited.
    if !present(&upgrade)? {
        upgrade
            .execute_batch("ALTER TABLE queued_messages ADD COLUMN unattended INTEGER NOT NULL DEFAULT 1;")
            .map_err(|e| e.to_string())?;
    }
    upgrade.commit().map_err(|e| e.to_string())
}

/// Test seam: runs once between the first check and the write transaction, so a test can let
/// another connection add the column there.
#[cfg(test)]
pub(super) mod race {
    use std::cell::RefCell;

    thread_local!(static HOOK: RefCell<Option<Box<dyn FnOnce()>>> = RefCell::new(None));

    pub(in crate::storage) fn set(hook: impl FnOnce() + 'static) {
        HOOK.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
    }

    pub(super) fn run() {
        if let Some(hook) = HOOK.with(|slot| slot.borrow_mut().take()) {
            hook();
        }
    }
}
