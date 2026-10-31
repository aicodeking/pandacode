//! The nullable `cron` and `timezone` columns on `task_schedules`.
//!
//! Both are additive, like the version 38 objects: `user_version` stays at
//! [`super::SCHEMA_VERSION`] so older PandaCode releases can still open the database, and every
//! read-write open adds any missing column. A database with both columns takes no write lock.

use super::Result;
use rusqlite::{Connection, TransactionBehavior};

const SCHEDULE_COLUMNS: [(&str, &str); 2] = [("cron", "TEXT"), ("timezone", "TEXT")];

fn has_column(db: &Connection, name: &str) -> Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('task_schedules') WHERE name=?1)",
        [name],
        |row| row.get(0),
    )
    .map_err(|e| e.to_string())
}

fn all_columns_present(db: &Connection) -> Result<bool> {
    for (name, _) in SCHEDULE_COLUMNS {
        if !has_column(db, name)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Adds the `cron` and `timezone` columns a database lacks; both nullable, so syntax is
/// validated in Rust, like prompts. A database with both columns takes no write lock.
pub(super) fn ensure_schedule_columns(db: &mut Connection) -> Result<()> {
    if all_columns_present(db)? {
        return Ok(());
    }
    let upgrade = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    // Another app instance may have added them while this one waited.
    for (name, definition) in SCHEDULE_COLUMNS {
        if !has_column(&upgrade, name)? {
            upgrade
                .execute_batch(&format!("ALTER TABLE task_schedules ADD COLUMN {name} {definition};"))
                .map_err(|e| e.to_string())?;
        }
    }
    upgrade.commit().map_err(|e| e.to_string())
}
