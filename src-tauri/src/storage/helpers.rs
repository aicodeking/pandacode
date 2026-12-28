//! Small storage helpers kept out of `storage.rs`: the rollback detector, the newer-schema
//! recovery wrapper, the transaction runner, and path/subagent validation.
use crate::loom::state_machine::{Context, Decision, WorkerEvent, WorkerState};
use rusqlite::{ffi, Connection};
use std::{io::Write, path::PathBuf};

use super::schema_v38::{reconcile_team_meta, settle_restarting_sessions, settle_unfinished_subagents, settle_unfinished_tools};
use super::sessions::{has_sidebar_ranking_columns, rank_published_drafts};
use super::sql::{
    COUNT_RESTART_INTERRUPTED_SQL, INTERRUPT_SESSIONS_SQL, INTERRUPT_TEAMS_FALLBACK_SQL, INTERRUPT_TEAMS_SQL, PAUSE_GOALS_SQL,
    DELETE_UNSTARTED_COPIES_SQL, LINKED_DRAFT_QUEUES_SQL, PUBLISH_QUEUED_DRAFTS_SQL, RESET_REMOTE_STARTS_SQL,
};
use super::{Result, Store, SCHEMA_VERSION};

/// Borrow a UTF-8 TEXT field for a display reader. The caller marks any unreadable value.
pub(super) fn optional_text<'a>(row: &'a rusqlite::Row<'_>, column: usize) -> rusqlite::Result<Option<&'a str>> {
    Ok(row.get_ref(column)?.as_str().ok())
}

/// Saved JSON can be UTF-8 in either TEXT or BLOB storage.
pub(super) fn json_text<'a>(row: &'a rusqlite::Row<'_>, column: usize) -> rusqlite::Result<Option<&'a str>> {
    Ok(row.get_ref(column)?.as_bytes().ok().and_then(|bytes| std::str::from_utf8(bytes).ok()))
}

/// SQL validates JSON5 syntax and returns a text status beside the raw snapshot. Inspect the
/// original bytes too, since SQLite accepts invalid UTF-8 and stops at a raw NUL. An unknown
/// status cannot authorize local recovery or cascading project deletion.
pub(super) fn active_team_snapshot(row: &rusqlite::Row<'_>, at: usize) -> rusqlite::Result<Option<bool>> {
    let Some(text) = json_text(row, at)? else { return Ok(None) };
    if text.as_bytes().contains(&0) { return Ok(None); }
    Ok(match optional_text(row, at + 1)? {
        Some("running" | "waiting") => Some(true),
        Some("ready" | "completed" | "paused" | "failed" | "interrupted" | "stopped") => Some(false),
        _ => None,
    })
}

/// The ordinary page cache (8 MiB), restored after migration and repair.
const STEADY_CACHE: i64 = -8192;

pub(super) fn set_steady_storage_pragmas(db: &Connection) -> Result<()> {
    let cache = db.pragma_update(None, "cache_size", STEADY_CACHE);
    let temp_store = db.execute_batch("PRAGMA temp_store=MEMORY;");
    cache.and(temp_store).map_err(|error| error.to_string())
}

struct MigrationPragmasGuard<'db> {
    db: &'db Connection,
    restore_sidebar_trigger: bool,
}

impl Drop for MigrationPragmasGuard<'_> {
    fn drop(&mut self) {
        let pragmas = set_steady_storage_pragmas(self.db);
        let sidebar_trigger = if self.restore_sidebar_trigger {
            rank_published_drafts(self.db)
        } else {
            Ok(())
        };
        if let Err(error) = pragmas.and(sidebar_trigger) {
            let _ = writeln!(std::io::stderr(), "Restoring database storage settings: {error}");
        }
    }
}

/// Lets migration sorts spill to disk. The callback must finish any transaction it
/// starts before the guard restores the steady-state pragmas.
pub(crate) fn with_migration_pragmas<T>(
    db: &Connection,
    large_cache: bool,
    work: impl FnOnce() -> Result<T>,
) -> Result<T> {
    // Changing temp_store clears SQLite's TEMP schema. Bot startup may run after
    // the Store has installed the connection-local sidebar ranking trigger.
    let restore_sidebar_trigger = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_temp_schema WHERE type='trigger' AND name='rank_published_draft')",
        [],
        |row| row.get(0),
    ).map_err(|error| error.to_string())?;
    let _guard = MigrationPragmasGuard { db, restore_sidebar_trigger };
    db.execute_batch("PRAGMA temp_store=FILE;").map_err(|error| error.to_string())?;
    if large_cache {
        db.execute_batch("PRAGMA cache_size=-65536;").map_err(|error| error.to_string())?;
    }
    work()
}

/// Detects when SQLite itself rolled back an active transaction (I/O, disk full, or
/// `RAISE(ROLLBACK)`), so best-effort batch loops stop instead of committing later rows
/// in autocommit mode.
pub(crate) struct RollbackGuard<'a> {
    db: &'a Connection,
    in_tx: bool,
}

impl<'a> RollbackGuard<'a> {
    pub(crate) fn new(db: &'a Connection) -> Self {
        Self { db, in_tx: !db.is_autocommit() }
    }
    pub(crate) fn rolled_back(&self) -> bool {
        self.in_tx && self.db.is_autocommit()
    }
}

/// Runs a startup recovery step. At or below `SCHEMA_VERSION` every error is fatal.
/// A newer schema may have dropped or renamed what the step reads. Log its error
/// and roll back its savepoint, unless SQLite rolled the whole transaction back.
pub(super) fn tracked_recovery<T>(
    recovery: &Connection,
    version: i64,
    step: &str,
    run: impl FnOnce(&Connection) -> Result<T>,
) -> Result<Option<T>> {
    if version <= SCHEMA_VERSION {
        return run(recovery).map(Some);
    }
    let guard = RollbackGuard::new(recovery);
    match run_savepoint(recovery, "pandacode_newer_recovery", || run(recovery), |e| e.to_string()) {
        Ok(value) => Ok(Some(value)),
        Err(error) if guard.rolled_back() => Err(error),
        Err(error) => {
            eprintln!("Skipping startup recovery ({step}) on newer schema v{version}: {error}");
            Ok(None)
        }
    }
}

// Persisted spellings, including the legacy name for Cancelled. Keep the match
// exhaustive so new LoomLang states require an explicit storage mapping.
fn worker_status(state: WorkerState) -> &'static str {
    match state {
        WorkerState::Queued => "queued",
        WorkerState::Running => "running",
        WorkerState::Waiting => "waiting",
        WorkerState::Parked => "parked",
        WorkerState::Completed => "completed",
        WorkerState::Failed => "failed",
        WorkerState::Cancelled => "stopped",
    }
}

#[cfg(test)]
const WORKER_STATES: [WorkerState; 7] = [
    WorkerState::Queued, WorkerState::Running, WorkerState::Waiting, WorkerState::Parked,
    WorkerState::Completed, WorkerState::Failed, WorkerState::Cancelled,
];

fn register_worker_recovery(db: &Connection) -> rusqlite::Result<()> {
    // NULL leaves ignored, unknown and non-text statuses untouched in all three passes.
    unsafe extern "C" fn cancel_worker(
        ctx: *mut ffi::sqlite3_context,
        _: std::ffi::c_int,
        args: *mut *mut ffi::sqlite3_value,
    ) {
        // SAFETY: SQLite supplies one protected value for this callback. Borrow its
        // text only until return. The result points to a static Rust string.
        unsafe {
            let value = *args;
            if ffi::sqlite3_value_type(value) != ffi::SQLITE_TEXT {
                return;
            }
            let text = ffi::sqlite3_value_text(value);
            if text.is_null() {
                ffi::sqlite3_result_error_nomem(ctx);
                return;
            }
            let status = std::slice::from_raw_parts(text, ffi::sqlite3_value_bytes(value) as usize);
            // Only in-flight workers lost a run. Queued and parked workers can resume.
            let Some(state) = [WorkerState::Running, WorkerState::Waiting]
                .into_iter()
                .find(|&s| worker_status(s).as_bytes() == status)
            else {
                return;
            };
            if let Decision::Commit { next, .. } = state.reduce(WorkerEvent::Cancel, Context::default()) {
                let target = worker_status(next);
                ffi::sqlite3_result_text(ctx, target.as_ptr().cast(), target.len() as i32, ffi::SQLITE_STATIC());
            }
        }
    }

    // SAFETY: As for pandacode_valid_utf8, the connection owns the fixed-arity
    // callback with no user data. rusqlite's functions feature is test-only.
    let code = unsafe {
        ffi::sqlite3_create_function_v2(
            db.handle(), c"pandacode_cancel_worker".as_ptr(), 1,
            ffi::SQLITE_UTF8 | ffi::SQLITE_DETERMINISTIC | ffi::SQLITE_DIRECTONLY,
            std::ptr::null_mut(), Some(cancel_worker), None, None, None,
        )
    };
    if code != ffi::SQLITE_OK {
        return Err(rusqlite::Error::SqliteFailure(ffi::Error::new(code), None));
    }
    Ok(())
}

/// Settles the running state that the previous process left behind. The writer lock
/// makes the version check and the recovery use the same schema.
pub(super) fn recover_after_restart(db: &mut Connection) -> Result<(usize, i64, bool)> {
    register_worker_recovery(db).map_err(|e| e.to_string())?;
    let recovery = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| e.to_string())?;
    let version: i64 = recovery.pragma_query_value(None, "user_version", |r| r.get(0)).map_err(|e| e.to_string())?;
    let trackers_usable = version <= SCHEMA_VERSION;
    let model_audit_usable = trackers_usable && super::model_audit::initialize(&recovery);
    let tracked = |step: &str, run: &dyn Fn(&Connection) -> Result<()>| tracked_recovery(&recovery, version, step, run);
    const TOOL_NOTICE: &str = "\n\n[PandaCode was interrupted before this tool reported a result.]";
    if trackers_usable {
        // Every later team step (legacy cutoff, interruption) reads the tracker.
        reconcile_team_meta(&recovery)?;
        settle_restarting_sessions(&recovery, TOOL_NOTICE).map_err(|e| e.to_string())?;
    }
    tracked("legacy prompt cutoff", &|db| Store::record_legacy_prompt_cutoff(db, trackers_usable))?;
    tracked("unfinished tools", &|db| {
        settle_unfinished_tools(db, None, TOOL_NOTICE, trackers_usable)
    })?;
    tracked("unfinished subagents", &|db| settle_unfinished_subagents(db, None, "stopped", trackers_usable))?;
    // Before the crash count: a failed start's leftover copy is no task to report.
    tracked_recovery(&recovery, version, "unstarted remote copies", |db| {
        delete_unstarted_copies(db);
        Ok(())
    })?;
    let restart_interrupted = tracked_recovery(&recovery, version, "interrupted tasks", |db| {
        let count: i64 = db.query_row(COUNT_RESTART_INTERRUPTED_SQL, [], |r| r.get(0)).map_err(|e| e.to_string())?;
        db.execute(INTERRUPT_SESSIONS_SQL, []).map_err(|e| e.to_string())?;
        Ok(usize::try_from(count).unwrap_or(0))
    })?.unwrap_or(0);
    // An unresolved remote start becomes a draft again. Machine threads retain their
    // starts so the viewer can query the host by request ID.
    tracked_recovery(&recovery, version, "remote starts", |db| db.execute(RESET_REMOTE_STARTS_SQL, []).map_err(|e| e.to_string()))?;
    tracked_recovery(&recovery, version, "linked drafts' queues", deliver_linked_queues)?;
    tracked_recovery(&recovery, version, "queued drafts", |db| db.execute(PUBLISH_QUEUED_DRAFTS_SQL, []).map_err(|e| e.to_string()))?;
    tracked_recovery(&recovery, version, "active goals", |db| db.execute(PAUSE_GOALS_SQL, []).map_err(|e| e.to_string()))?;
    tracked("interrupted teams", &|db| {
        let sql = if trackers_usable { INTERRUPT_TEAMS_SQL } else { INTERRUPT_TEAMS_FALLBACK_SQL };
        db.execute_batch(sql).map_err(|e| e.to_string())
    })?;
    tracked("sidebar ranking", &|db| {
        if trackers_usable || has_sidebar_ranking_columns(db)? {
            let ranked: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM sessions WHERE sidebar_order IS NOT NULL)", [], |r| r.get(0)).map_err(|e| e.to_string())?;
            if ranked { rank_published_drafts(db)?; }
        }
        Ok(())
    })?;
    recovery.commit().map_err(|e| e.to_string())?;
    Ok((restart_interrupted, version, model_audit_usable))
}

/// Follow-ups typed under a draft after its start linked go to the row of that host task.
fn deliver_linked_queues(db: &Connection) -> Result<()> {
    let mut linked = db.prepare(LINKED_DRAFT_QUEUES_SQL).map_err(|e| e.to_string())?;
    let rows = linked.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(|e| e.to_string())?;
    for (draft, mirror) in rows.collect::<rusqlite::Result<Vec<_>>>().map_err(|e| e.to_string())? {
        crate::message_queue::move_entries(db, &draft, &mirror)?;
    }
    Ok(())
}

/// [`DELETE_UNSTARTED_COPIES_SQL`]. Best effort: a failure (a damaged foreign key elsewhere, say)
/// is logged and those rows are reset to drafts as before; it never stops PandaCode opening. A
/// failed statement changes nothing.
fn delete_unstarted_copies(db: &Connection) {
    if let Err(error) = db.execute(DELETE_UNSTARTED_COPIES_SQL, []) {
        eprintln!("PandaCode: could not remove failed remote starts' leftover tasks: {error}");
    }
}

/// Runs `work` inside a SQLite savepoint named `name`, rolling back only the savepoint on
/// error or failed `RELEASE`. If cleanup itself fails, logs it; falls back to a full
/// `ROLLBACK` only when `standalone` (the savepoint opened the transaction), never silently
/// putting a caller's outer transaction into autocommit mode.
pub(crate) fn run_savepoint<T, E: std::fmt::Display>(
    db: &Connection,
    name: &str,
    work: impl FnOnce() -> std::result::Result<T, E>,
    map_sqlite: impl Fn(rusqlite::Error) -> E,
) -> std::result::Result<T, E> {
    let standalone = db.is_autocommit();
    let identifier = format!("\"{}\"", name.replace('"', "\"\""));
    db.execute_batch(&format!("SAVEPOINT {identifier}")).map_err(&map_sqlite)?;
    // Identically named savepoints nest; ROLLBACK TO / RELEASE target the innermost one.
    let release = format!("RELEASE SAVEPOINT {identifier}");
    let result = work().and_then(|value| {
        db.execute_batch(&release).map_err(&map_sqlite)?;
        Ok(value)
    });
    if result.is_err() && !db.is_autocommit() {
        let cleanup = format!("ROLLBACK TO SAVEPOINT {identifier}; {release}");
        if let Err(error) = db.execute_batch(&cleanup) {
            eprintln!("Rolling back savepoint {name}: {error}");
            if standalone && !db.is_autocommit() {
                if let Err(error) = db.execute_batch("ROLLBACK") {
                    eprintln!("Rolling back transaction opened by savepoint {name}: {error}");
                }
            }
        }
    }
    result
}

/// Resolves a task's checkout (or the project folder when it has none) on disk, without
/// silently falling back from a missing worktree to the main folder.
pub(crate) fn resolve_workspace_root(project_path: PathBuf, worktree: Option<PathBuf>) -> Result<PathBuf> {
    let is_worktree = worktree.is_some();
    let kind = if is_worktree { "Worktree" } else { "Project" };
    let path = worktree
        .unwrap_or(project_path)
        .canonicalize()
        .map_err(|e| format!("{kind} folder is unavailable: {e}"))?;
    if !path.is_dir() {
        return Err(format!("{kind} folder is unavailable."));
    }
    if is_worktree && !path.join(".git").is_file() {
        return Err("Worktree checkout is unavailable. Its Git metadata is missing.".into());
    }
    Ok(path)
}

/// A subagent snapshot as saved in `subagents.content`, after checking its id.
pub(crate) fn serialize_subagent(activity: &crate::providers::SubagentActivity) -> Result<String> {
    if activity.id.is_empty() || activity.id.len() > 1024 {
        return Err("Subagent activity has an invalid ID.".into());
    }
    serde_json::to_string(activity).map_err(|error| error.to_string())
}

/// Error from `Store::try_in_transaction_immediate`: distinguishes failing to acquire the
/// immediate write lock (before `work` ever ran) from any other error.
#[derive(Debug)]
pub(crate) enum ImmediateTxError {
    Busy(String),
    Other(String),
}

fn is_sqlite_lock_error(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
    )
}

impl Store {
    /// Runs `work` in one (deferred) transaction, or in a savepoint inside the caller's when one
    /// is already open. Either way an error rolls back exactly what `work` wrote: standalone its
    /// own transaction, nested its savepoint, leaving the caller's earlier and later writes in
    /// the outer transaction (unless SQLite itself rolled that whole transaction back).
    pub(crate) fn in_transaction<T>(&self, work: impl FnOnce() -> Result<T>) -> Result<T> {
        self.run_in_transaction(rusqlite::TransactionBehavior::Deferred, work)
    }

    /// `in_transaction`, but a standalone transaction takes the write lock up front (`BEGIN
    /// IMMEDIATE`). Use it when `work` reads before it writes: under WAL a deferred transaction
    /// that read a snapshot and then tries to write after another connection committed fails at
    /// once with `SQLITE_BUSY_SNAPSHOT`, without waiting for the busy timeout.
    pub(crate) fn in_transaction_immediate<T>(&self, work: impl FnOnce() -> Result<T>) -> Result<T> {
        self.run_in_transaction(rusqlite::TransactionBehavior::Immediate, work)
    }

    /// Like `in_transaction_immediate`, but when starting a standalone transaction fails with
    /// `SQLITE_BUSY` or `SQLITE_LOCKED` (before `work` runs), returns `ImmediateTxError::Busy`.
    pub(crate) fn try_in_transaction_immediate<T>(
        &self,
        work: impl FnOnce() -> Result<T>,
    ) -> std::result::Result<T, ImmediateTxError> {
        if self.db.is_autocommit() {
            let transaction = rusqlite::Transaction::new_unchecked(
                &self.db,
                rusqlite::TransactionBehavior::Immediate,
            )
            .map_err(|e| {
                if is_sqlite_lock_error(&e) {
                    ImmediateTxError::Busy(e.to_string())
                } else {
                    ImmediateTxError::Other(e.to_string())
                }
            })?;
            let value = work().map_err(ImmediateTxError::Other)?;
            transaction
                .commit()
                .map_err(|e| ImmediateTxError::Other(e.to_string()))?;
            return Ok(value);
        }
        run_savepoint(&self.db, "pandacode_nested", work, |e| e.to_string())
            .map_err(ImmediateTxError::Other)
    }

    fn run_in_transaction<T>(&self, behavior: rusqlite::TransactionBehavior, work: impl FnOnce() -> Result<T>) -> Result<T> {
        if self.db.is_autocommit() {
            let transaction = rusqlite::Transaction::new_unchecked(&self.db, behavior).map_err(|e| e.to_string())?;
            let value = work()?;
            transaction.commit().map_err(|e| e.to_string())?;
            return Ok(value);
        }
        run_savepoint(&self.db, "pandacode_nested", work, |e| e.to_string())
    }
}

#[cfg(test)]
impl Store {
    /// Release a competing connection's write lock on SQLite's first busy callback.
    pub(crate) fn commit_writer_on_busy(&self, writer: Connection) {
        thread_local! {
            static WRITER: std::cell::RefCell<Option<Connection>> = const { std::cell::RefCell::new(None) };
        }
        WRITER.with(|slot| assert!(slot.replace(Some(writer)).is_none()));
        self.db.busy_handler(Some(|_| {
            WRITER.with(|slot| slot.take().is_some_and(|writer| writer.execute_batch("COMMIT").is_ok()))
        })).unwrap();
    }
}

#[test]
fn restart_worker_status_matches_loom_cancel() {
    use serde_json::{json, Value};
    for (session_status, version) in [("running", SCHEMA_VERSION), ("idle", SCHEMA_VERSION), ("idle", SCHEMA_VERSION + 1)] {
        let (mut store, session) = super::tests_sessions::empty_session();
        let db = &mut store.db;
        db.execute("UPDATE sessions SET status=?1 WHERE id=?2", [session_status, &session.id]).unwrap();
        let workers = WORKER_STATES.map(|state| json!({"status": worker_status(state)}));
        let team = json!({"status": "running", "workers": workers});
        db.execute("INSERT INTO architect_teams(session_id,content) VALUES(?1,?2)", [&session.id, &team.to_string()]).unwrap();
        db.pragma_update(None, "user_version", version).unwrap();
        recover_after_restart(db).unwrap();
        let content: String = db.query_row("SELECT content FROM architect_teams WHERE session_id=?1", [&session.id], |r| r.get(0)).unwrap();
        let recovered: Value = serde_json::from_str(&content).unwrap();
        assert_eq!(recovered["status"], "interrupted");
        for (index, state) in WORKER_STATES.into_iter().enumerate() {
            let expected = match state {
                WorkerState::Running | WorkerState::Waiting => {
                    let Decision::Commit { next, .. } = state.reduce(WorkerEvent::Cancel, Context::default()) else {
                        panic!("expected cancellation for {state:?}");
                    };
                    assert_eq!(worker_status(next), "stopped");
                    next
                }
                WorkerState::Queued | WorkerState::Parked | WorkerState::Completed
                | WorkerState::Failed | WorkerState::Cancelled => state,
            };
            assert_eq!(recovered["workers"][index]["status"], worker_status(expected), "{session_status} v{version} {state:?}");
        }
    }
}
