//! `sessions_active_goal`: recognizing the current definition and replacing a stale one in place.

use super::super::{run_savepoint, Result, RollbackGuard};
use rusqlite::Connection;

/// Whether stored index `sql` is `sessions_active_goal` as `SCHEMA_38_INDEXES` creates it
/// (SQLite stores it without `IF NOT EXISTS`), ignoring formatting whitespace.
pub(super) fn active_goal_index_matches(sql: Option<&str>) -> bool {
    sql.is_some_and(|sql| sql.trim().trim_end_matches(';').split_ascii_whitespace().eq(ACTIVE_GOAL_INDEX.split_ascii_whitespace()))
}

/// `sessions_active_goal` as `SCHEMA_38_INDEXES` creates it.
pub(super) const ACTIVE_GOAL_INDEX: &str = concat!("CREATE INDEX sessions_active_goal ON sessions(id) WHERE ", super::super::sql::active_goal_pred!());

/// Replaces a stale `sessions_active_goal` with `ACTIVE_GOAL_INDEX` as one unit: drop and create
/// share a savepoint, so if the create fails (disk full, say) the drop is rolled back with it and
/// the old index stays. That failure is logged and returns `Ok`, since the goal index is optional
/// and the next open tries again. If SQLite rolled the whole transaction back, the error is
/// returned so the caller never goes on in autocommit mode.
pub(super) fn rebuild_goal_index(repair: &Connection) -> Result<()> {
    const LABEL: &str = "Rebuilding the goal index";
    let guard = RollbackGuard::new(repair);
    let swap = format!("DROP INDEX sessions_active_goal; {ACTIVE_GOAL_INDEX}");
    match run_savepoint(repair, "pandacode_v38_goal_index", || repair.execute_batch(&swap), |e| e) {
        Ok(()) => Ok(()),
        Err(error) if guard.rolled_back() => Err(format!("{LABEL}: {error}")),
        Err(error) => {
            eprintln!("{LABEL} (the previous index stays): {error}");
            Ok(())
        }
    }
}
