use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
pub fn id() -> String {
    Uuid::new_v4().to_string()
}

pub fn valid_permission_mode(mode: &str) -> bool {
    matches!(mode, "ask" | "auto" | "review" | "plan" | "full")
}

// Only new user tasks use this default. Persisted tasks always retain their
// selected mode, including restrictive modes chosen before this default changed.
pub const DEFAULT_PERMISSION_MODE: &str = "full";


#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    pub name: String,
    pub path: String,
    /// When the project was added, as an increasing number (its rowid): the sidebar's Added sort.
    pub added_order: i64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextUsage {
    pub used_tokens: u64,
    pub context_window: Option<u64>,
}
impl ContextUsage {
    // Far above current model limits, while preventing malformed provider data
    // from overflowing SQLite integers or making the frontend's meter unusable.
    const MAX_TOKENS: u64 = 1_000_000_000;

    pub fn from_value(value: &serde_json::Value) -> Option<Self> {
        let usage = Self {
            used_tokens: value.get("usedTokens")?.as_u64()?,
            context_window: match value.get("contextWindow") {
                None | Some(serde_json::Value::Null) => None,
                Some(value) => Some(value.as_u64()?),
            },
        };
        usage.is_valid().then_some(usage)
    }

    fn is_valid(&self) -> bool {
        self.used_tokens <= Self::MAX_TOKENS
            && self
                .context_window
                .is_none_or(|window| window > 0 && window <= Self::MAX_TOKENS)
    }
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub id: String,
    pub project_id: String,
    pub title: String,
    pub provider: String,
    pub model: String,
    pub reasoning_effort: Option<String>,
    pub context_usage: Option<ContextUsage>,
    pub mode: String,
    pub status: String,
    pub created_at: i64,
    pub updated_at: i64,
    /// Unix milliseconds of the latest saved nonempty assistant response.
    pub last_response_at: Option<i64>,
    /// Latest saved user prompt; independent of agent responses and metadata edits.
    pub last_prompt_at: Option<i64>,
    pub archived: bool,
    /// Sidebar preferences never change task activity or execution state.
    pub pinned: bool,
    pub sidebar_order: Option<i64>,
    /// Opened from New task but not yet sent a prompt: hidden from task lists
    /// and discarded if left empty. The first saved prompt publishes it.
    pub draft: bool,
    /// When the account hit a usage limit during this task's last run, if it did.
    pub limited_at: Option<i64>,
    /// When that limit resets, if the harness reported it.
    pub limited_until: Option<i64>,
    pub resume_at_reset: bool,
    pub resume_id: Option<String>,
    /// Checkout owned by this task; the project continues to identify its repository.
    pub worktree_path: Option<String>,
    /// Branch created for that checkout, kept so chips and recreation need no Git call.
    pub worktree_branch: Option<String>,
    pub task_stage: String,
    pub task_description: String,
    pub completed_at: Option<i64>,
    pub goal_state: Option<crate::goal_state::GoalState>,
    pub codex_settings: Option<serde_json::Value>,
    /// GitHub work linked to this task; at most one issue and one pull request.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issue: Option<TaskLink>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pull_request: Option<TaskLink>,
    /// A mirror of a task that runs on another computer (docs/remote-access.md).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_device: Option<RemoteDevice>,
    /// A task whose agent runs on a cloud machine (docs/cloud-agents.md):
    /// `{provider, label, machine, stage, detail}`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cloud: Option<serde_json::Value>,
}
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct RemoteDevice {
    pub id: String,
    pub name: String,
}
#[derive(Clone, Debug, Serialize, serde::Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TaskLink {
    pub kind: String,
    pub number: i64,
    pub url: String,
    pub title: String,
    pub state: String,
    pub checked_at: i64,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub id: i64,
    pub session_id: String,
    pub role: String,
    pub content: String,
    pub created_at: i64,
    /// Measured duration of the turn initiated by this user message.
    pub turn_duration_ms: Option<i64>,
    /// The saved response author, resolved independently of the visible page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author_provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn_changes: Option<crate::turn_changes::TurnChanges>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coordination_kind: Option<crate::architect::internal_turns::CoordinationKind>,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MessagePage {
    pub messages: Vec<Message>,
    pub has_older: bool,
}
/// A `get_messages` page: at most this many rows, within `PAGE_MAX_BYTES` of text and summaries.
pub const PAGE_LIMIT: usize = 100;
pub const PAGE_MAX_BYTES: usize = 2 * 1024 * 1024;
/// The tail a thread opens with (`open_thread`, `bootstrap_state`) unless the window asks for
/// another: enough to fill the view; earlier rows load through `get_messages` on scroll.
pub const OPEN_PAGE_LIMIT: usize = 50;
pub const OPEN_PAGE_MAX_BYTES: usize = 512 * 1024;
/// The smallest byte budget a caller may ask for: one capped preview (128 KiB) fits it.
pub const MIN_PAGE_BYTES: usize = 160 * 1024;
const DESCRIPTION_PREVIEW_SQL: &str = "substr(task_description,1,512)";

pub struct Store {
    pub db: Connection,
    pub path: PathBuf,
    pub(crate) bot_startup_recovery: std::cell::OnceCell<Result<()>>,
    /// Tasks this open marked `restart_interrupted` (running or waiting when the previous
    /// process ended, and not stopped by the user). The crash notice reads it.
    pub restart_interrupted: usize,
}
type Result<T> = std::result::Result<T, String>;
/// The newest `PRAGMA user_version`. Every migration step below must run for any
/// database older than this, so the guard reads this constant, never a literal.
pub const SCHEMA_VERSION: i64 = 37;
/// A team snapshot's `status` parsed from its row, NULL for a corrupt snapshot.
macro_rules! team_status_sql {
    () => { "CASE WHEN json_valid(content) THEN json_extract(content,'$.status') END" };
}
/// Each team's `status` beside its snapshot (megabytes for a large team), so a listing reads it
/// without parsing JSON and a save makes SQLite parse nothing either: `save_team` writes it from
/// the value it already has. Created at every open, never by a migration, so `user_version` stays
/// put and 0.3.129 still opens the database. `status` is untyped so a backfilled non-text status
/// keeps its type and reads exactly as it does from the row.
///
/// The triggers keep it honest without parsing anything: any write to a snapshot (open-time
/// recovery, other modules' SQL, an older build after a rollback, since triggers live in the
/// schema) drops that team's entry, and `team_status` then parses the row. `save_team` puts the
/// entry back in the same savepoint. The index an unreleased build of this branch kept on the
/// parsed status is dropped: SQLite parsed the old and new snapshot on every save to maintain it.
/// Sentinel status written by `architect_teams` triggers on direct SQL inserts/updates (zero
/// JSON parsing on write). Readers that encounter it repair only that row by primary key in O(1).
pub(crate) const TEAM_STATUS_STALE: &str = "__stale__";
const TEAM_STATUS_SCHEMA: &str = "DROP INDEX IF EXISTS architect_teams_status;
    CREATE TABLE IF NOT EXISTS architect_team_status(session_id TEXT PRIMARY KEY,status);
    CREATE INDEX IF NOT EXISTS architect_team_status_by_status ON architect_team_status(status);
    CREATE TRIGGER IF NOT EXISTS architect_team_status_insert AFTER INSERT ON architect_teams
      BEGIN INSERT INTO architect_team_status(session_id,status) VALUES(NEW.session_id,'__stale__')
            ON CONFLICT(session_id) DO UPDATE SET status='__stale__'; END;
    CREATE TRIGGER IF NOT EXISTS architect_team_status_update AFTER UPDATE ON architect_teams
      BEGIN DELETE FROM architect_team_status WHERE session_id=OLD.session_id AND OLD.session_id<>NEW.session_id;
            INSERT INTO architect_team_status(session_id,status) VALUES(NEW.session_id,'__stale__')
            ON CONFLICT(session_id) DO UPDATE SET status='__stale__'; END;
    CREATE TRIGGER IF NOT EXISTS architect_team_status_delete AFTER DELETE ON architect_teams
      BEGIN DELETE FROM architect_team_status WHERE session_id=OLD.session_id; END;";
const TEAM_STATUS_TRIGGERS: [&str; 3] = ["architect_team_status_insert", "architect_team_status_update", "architect_team_status_delete"];
/// Parses only the snapshots without a fresh entry: none on a typical launch, the few teams the
/// restart just interrupted, or every team the first time (or after the triggers went missing).
pub(crate) const TEAM_STATUS_BACKFILL: &str = concat!(
    "INSERT INTO architect_team_status(session_id,status) SELECT session_id,NULLIF(", team_status_sql!(), ",'__stale__')",
    " FROM architect_teams t WHERE NOT EXISTS(SELECT 1 FROM architect_team_status s WHERE s.session_id=t.session_id AND s.status IS NOT '__stale__')",
    " ON CONFLICT(session_id) DO UPDATE SET status=excluded.status"
);
/// Interrupts the teams a quit left running or waiting. The side table picks them (entries are
/// complete once `TEAM_STATUS_BACKFILL` has run in the same transaction), and the parsed status
/// confirms each, so the rows changed are exactly those the snapshots alone would select.
const TEAM_RECOVERY: &str = concat!("UPDATE architect_teams SET content=json_set(content,'$.status','interrupted','$.pendingTurn',NULL,'$.error','PandaCode restarted. Resume explicitly to continue.','$.generation',COALESCE(json_extract(content,'$.generation'),0)+1,'$.revision',COALESCE(json_extract(content,'$.revision'),0)+1,
    '$.workers',json((SELECT json_group_array(json(CASE WHEN json_extract(value,'$.status') IN ('running','waiting') THEN json_set(value,'$.status','stopped') ELSE value END)) FROM json_each(content,'$.workers') WHERE type='object')))
    WHERE session_id IN (SELECT session_id FROM architect_team_status WHERE status IN ('running','waiting')) AND ", team_status_sql!(), " IN ('running','waiting')");
const TEAM_STATUS_SAVED: &str = "SELECT status FROM architect_team_status WHERE session_id=?1";
const TEAM_STATUS_BY_ROW: &str = concat!("SELECT ", team_status_sql!(), " FROM architect_teams WHERE session_id=?1");
const TEAM_SAVE: &str = "INSERT INTO architect_teams(session_id,content) VALUES(?1,?2) ON CONFLICT(session_id) DO UPDATE SET content=excluded.content";
const TEAM_STATUS_SAVE: &str = "INSERT INTO architect_team_status(session_id,status) VALUES(?1,?2) ON CONFLICT(session_id) DO UPDATE SET status=excluded.status";
/// Most error rows one dismiss call may remove; the same limit as `DISMISS_BATCH` in src/thread-errors.ts (keep the two equal).
pub const MAX_DISMISS_ERROR_IDS: usize = 500;

const SIDEBAR_ORDER: &str = "pinned DESC,sidebar_order IS NULL,sidebar_order,COALESCE(MAX(last_response_at,last_prompt_at),last_response_at,last_prompt_at,created_at) DESC,id";

const DOCK_CANDIDATE_FILTER: &str = "WHERE draft=0
    AND NOT EXISTS (SELECT 1 FROM architect_workers WHERE session_id=sessions.id)
    AND id IN (
        SELECT id FROM sessions WHERE status IN ('running','waiting')
        UNION ALL
        SELECT session_id FROM architect_team_status WHERE status IN ('running','waiting','__stale__')
        UNION ALL
        SELECT value FROM json_each(?1)
    )";

/// Once the sidebar has been arranged by hand, a New task published by its first prompt goes to
/// the top: every rank moves down one and it takes rank 0. Without this the next reorder would
/// rank it after every arranged task. Forks and imports stay unranked. A TEMP trigger lives on
/// this connection only, so it needs no schema change; it is added once ranks exist.
fn rank_published_drafts(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TEMP TRIGGER IF NOT EXISTS rank_published_draft AFTER UPDATE OF draft ON main.sessions
        WHEN OLD.draft=1 AND NEW.draft=0 AND NEW.sidebar_order IS NULL AND NEW.pinned=0
          AND EXISTS(SELECT 1 FROM main.sessions WHERE sidebar_order IS NOT NULL)
        BEGIN
          UPDATE sessions SET sidebar_order=sidebar_order+1 WHERE sidebar_order IS NOT NULL;
          UPDATE sessions SET sidebar_order=0 WHERE id=NEW.id;
        END;").map_err(|e| e.to_string())
}

fn settle_unfinished_tools(db: &Connection, sid: Option<&str>, notice: &str) -> Result<()> {
    db.execute("UPDATE messages SET content=json_set(content,'$.status','failed','$.output',
        COALESCE(json_extract(content,'$.output'),'') || ?2)
      WHERE role='tool' AND tool_id IS NOT NULL
        AND session_id IN (SELECT id FROM sessions WHERE id=?1 OR (?1 IS NULL AND status IN ('running','waiting')))
        AND CASE WHEN json_valid(content) THEN
          json_extract(content,'$.type')='tool_activity' AND json_extract(content,'$.version')=1
          AND json_extract(content,'$.status')='running' ELSE 0 END",
      params![sid, notice]).map_err(|e| e.to_string())?;
    Ok(())
}

fn settle_unfinished_subagents(db: &Connection, sid: Option<&str>, status: &str) -> Result<()> {
    db.execute("UPDATE subagents SET content=json_set(content,'$.status',?2,'$.updatedAt',?3,
        '$.tools',json((SELECT json_group_array(json(CASE
            WHEN json_extract(value,'$.status') IN ('running','waiting') THEN json_set(value,'$.status','failed')
            ELSE value END)) FROM json_each(content,'$.tools')))),updated_at=?3
        WHERE (?1 IS NULL OR session_id=?1)
        AND json_extract(content,'$.status') IN ('running','waiting')",
        params![sid,status,now()]).map_err(|error| error.to_string())?;
    Ok(())
}

/// Stored paths canonicalized per launch lookup at most (`launch_project_at`).
const LAUNCH_CANDIDATES: usize = 64;

/// `[as given, resolved, then each one's last component after a / and after a \]`: a stored
/// path that names this folder another way (`..`, a trailing `.`) still ends in one of those.
fn launch_path_patterns(cwd: &Path, resolved: &Path) -> [String; 6] {
    let text = |p: &Path| p.to_string_lossy().into_owned();
    let suffix = |p: &Path, separator: char| {
        p.file_name().map_or_else(
            || text(p),
            |name| format!("{separator}{}", name.to_string_lossy()),
        )
    };
    [
        text(cwd),
        text(resolved),
        suffix(cwd, '/'),
        suffix(cwd, '\\'),
        suffix(resolved, '/'),
        suffix(resolved, '\\'),
    ]
}

impl Store {
    /// Launch lookups must never migrate or repair the database behind the live Store.
    pub(crate) fn open_read_only(path: &Path) -> Result<Self> {
        let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| e.to_string())?;
        db.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|e| e.to_string())?;
        let version: i64 = db
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if version != SCHEMA_VERSION {
            return Err(format!("Database schema {version} differs from expected {SCHEMA_VERSION}; open PandaCode to migrate it."));
        }
        Ok(Self {
            db,
            path: path.into(),
            bot_startup_recovery: Default::default(),
            restart_interrupted: 0,
        })
    }

    /// Parses one team's status by primary key and persists it into `architect_team_status`
    /// (removing an orphan status row if the team itself is gone). Safe on read-only stores.
    pub(crate) fn repair_team_status(&self, sid: &str) -> Result<Option<String>> {
        let raw = self.db.prepare_cached(TEAM_STATUS_BY_ROW)
            .map_err(|e| e.to_string())?
            .query_row([sid], |row| Ok(rusqlite::types::Value::from(row.get_ref(0)?)))
            .optional()
            .map_err(|e| e.to_string())?;
        let writable = !self.db.is_readonly(rusqlite::MAIN_DB).unwrap_or(true);
        let Some(value) = raw else {
            if writable {
                let _ = self.db.execute("DELETE FROM architect_team_status WHERE session_id=?1", [sid]);
            }
            return Ok(None);
        };
        let text = match &value {
            rusqlite::types::Value::Text(status) => Some(status.clone()),
            _ => None,
        };
        if writable {
            let stored = match &value {
                rusqlite::types::Value::Text(status) if status == TEAM_STATUS_STALE => rusqlite::types::Value::Null,
                other => other.clone(),
            };
            self.db.prepare_cached(TEAM_STATUS_SAVE)
                .map_err(|e| e.to_string())?
                .execute(params![sid, stored])
                .map_err(|e| e.to_string())?;
        }
        Ok(text)
    }

    /// A team's stored `status`; None without a team row, for a corrupt snapshot, or for a
    /// status that is not a string. Reads `architect_team_status`; a stale or missing entry
    /// (written by direct SQL, or a read-only database that lacks the table) parses the row by PK
    /// and repairs the side table when writable.
    pub(crate) fn team_status(&self, sid: &str) -> Option<String> {
        let saved = self.db.prepare_cached(TEAM_STATUS_SAVED)
            .and_then(|mut query| query.query_row([sid], |row| Ok(rusqlite::types::Value::from(row.get_ref(0)?))).optional());
        match saved {
            Ok(Some(rusqlite::types::Value::Text(status))) if status == TEAM_STATUS_STALE => {
                self.repair_team_status(sid).ok().flatten()
            }
            Ok(Some(rusqlite::types::Value::Text(status))) => Some(status),
            Ok(Some(_)) => None,
            Ok(None) => self.repair_team_status(sid).ok().flatten(),
            Err(_) => {
                let text = |value: rusqlite::types::ValueRef<'_>| value.as_str().ok().map(str::to_owned);
                self.db.prepare_cached(TEAM_STATUS_BY_ROW)
                    .and_then(|mut query| query.query_row([sid], |row| row.get_ref(0).map(text)))
                    .ok()
                    .flatten()
            }
        }
    }

    /// Writes a team's snapshot and its `status` in one savepoint (a caller may already hold a
    /// transaction), so a listing never reads a status the snapshot does not have. SQLite parses
    /// no JSON here: the status comes from the value being saved.
    pub(crate) fn save_team(&self, sid: &str, content: &str, status: &str) -> Result<()> {
        self.db.execute_batch("SAVEPOINT team_save").map_err(|e| e.to_string())?;
        let written = self.db.prepare_cached(TEAM_SAVE).and_then(|mut query| query.execute(params![sid, content]))
            .and_then(|_| self.db.prepare_cached(TEAM_STATUS_SAVE)?.execute(params![sid, status]));
        let end = if written.is_ok() { "RELEASE team_save" } else { "ROLLBACK TO team_save; RELEASE team_save" };
        let ended = self.db.execute_batch(end);
        written.map_err(|e| e.to_string())?;
        ended.map_err(|e| e.to_string())
    }

    /// Creates the status table and its triggers and drops the old status index. Without all
    /// three triggers (first open by this build, or a migration that rebuilt `architect_teams`)
    /// the entries may be stale, so they are cleared for `TEAM_STATUS_BACKFILL` to rebuild.
    /// Existing databases with older `DELETE`-based triggers are upgraded in place to the
    /// `'__stale__'` triggers without bumping `SCHEMA_VERSION`.
    fn prepare_team_status(db: &mut Connection) -> Result<()> {
        let tx = db.transaction().map_err(|e| e.to_string())?;
        let triggers: Vec<(String, String)> = {
            let mut stmt = tx.prepare(
                "SELECT name, COALESCE(sql,'') FROM sqlite_schema WHERE type='trigger' AND tbl_name='architect_teams' AND name IN (?1,?2,?3)",
            ).map_err(|e| e.to_string())?;
            let rows = stmt.query_map(TEAM_STATUS_TRIGGERS, |row| Ok((row.get(0)?, row.get(1)?))).map_err(|e| e.to_string())?;
            rows.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())?
        };
        let all_present = triggers.len() == TEAM_STATUS_TRIGGERS.len();
        let stale_triggers_current = triggers.iter().filter(|(name, sql)| {
            (*name == "architect_team_status_insert" || *name == "architect_team_status_update")
                && sql.contains("'__stale__'")
        }).count() == 2;
        if !all_present || !stale_triggers_current {
            tx.execute_batch(
                "DROP TRIGGER IF EXISTS architect_team_status_insert;
                 DROP TRIGGER IF EXISTS architect_team_status_update;
                 DROP TRIGGER IF EXISTS architect_team_status_delete;",
            ).map_err(|e| e.to_string())?;
        }
        tx.execute_batch(TEAM_STATUS_SCHEMA).map_err(|e| e.to_string())?;
        if !all_present {
            tx.execute_batch("DELETE FROM architect_team_status").map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())
    }

    pub(crate) fn launch_session_project(&self, sid: &str) -> Result<Option<(String, String)>> {
        self.db.query_row(
            "SELECT p.id,p.path FROM sessions s JOIN projects p ON p.id=s.project_id WHERE s.id=?1",
            [sid], |r| Ok((r.get(0)?, r.get(1)?)),
        ).optional().map_err(|e| e.to_string())
    }

    /// The project a launch folder belongs to: a task worktree first, then a main checkout.
    /// SQL keeps only rows whose stored path is the folder or ends in its name (as given or
    /// with links resolved), so only those few candidates are canonicalized.
    pub(crate) fn launch_project_at(&self, cwd: &Path) -> Result<Option<(String, String)>> {
        let canonical = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_owned());
        let wanted = canonical(cwd);
        let [exact, resolved, a, b, c, d] = launch_path_patterns(cwd, &wanted);
        let matches = |column: &str| {
            format!("({column} IN (?1,?2) OR substr({column},-length(?3))=?3 OR substr({column},-length(?4))=?4 OR substr({column},-length(?5))=?5 OR substr({column},-length(?6))=?6)")
        };
        let params = rusqlite::params![exact, resolved, a, b, c, d];
        let mut stmt = self.db.prepare(&format!("SELECT DISTINCT p.id,p.path,s.worktree_path FROM sessions s JOIN projects p ON p.id=s.project_id WHERE s.worktree_path IS NOT NULL AND {} ORDER BY s.worktree_path IN (?1,?2) DESC,p.id LIMIT {LAUNCH_CANDIDATES}", matches("s.worktree_path"))).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params, |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (id, path, worktree) = row.map_err(|e| e.to_string())?;
            if canonical(Path::new(&worktree)) == wanted {
                return Ok(Some((id, path)));
            }
        }
        let mut stmt = self.db.prepare(&format!("SELECT id,path FROM projects WHERE {} ORDER BY path IN (?1,?2) DESC,id LIMIT {LAUNCH_CANDIDATES}", matches("path"))).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params, |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (id, path) = row.map_err(|e| e.to_string())?;
            if canonical(Path::new(&path)) == wanted {
                return Ok(Some((id, path)));
            }
        }
        Ok(None)
    }

    /// Checkpoints available WAL frames and releases unpinned pager pages, keeping cached statements.
    pub(crate) fn release_memory(&self) -> rusqlite::Result<()> {
        use rusqlite::ErrorCode::{DatabaseBusy, DatabaseLocked};

        // PASSIVE never invokes the busy handler. The result row can report a partial
        // checkpoint under contention, and a busy or locked database can be retried later.
        let checkpoint = self.db.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |_| Ok(()));
        self.db.execute_batch("PRAGMA shrink_memory")?;
        self.db.release_memory()?;
        match checkpoint {
            Err(error) if matches!(error.sqlite_error_code(), Some(DatabaseBusy | DatabaseLocked)) => Ok(()),
            result => result,
        }
    }

    /// Approximate bytes used by SQLite pager caches and prepared statements for diagnostics.
    pub(crate) fn memory_usage(&self) -> (Option<i32>, Option<i32>) {
        use rusqlite::ffi;

        let bytes = |kind| {
            let (mut current, mut highwater) = (0, 0);
            // SAFETY: the connection is live and Store is serialized by its caller.
            // The output pointers are writable and this call does not reset any counters.
            let result = unsafe {
                ffi::sqlite3_db_status(self.db.handle(), kind, &mut current, &mut highwater, 0)
            };
            (result == ffi::SQLITE_OK).then_some(current)
        };
        (
            bytes(ffi::SQLITE_DBSTATUS_CACHE_USED),
            bytes(ffi::SQLITE_DBSTATUS_STMT_USED),
        )
    }

    pub fn open(path: &Path) -> Result<Self> {
        let mut db = Connection::open(path).map_err(|e| e.to_string())?;
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON; PRAGMA synchronous=NORMAL; PRAGMA cache_size=-1024; PRAGMA mmap_size=0;
            CREATE TABLE IF NOT EXISTS projects(id TEXT PRIMARY KEY, name TEXT NOT NULL, path TEXT NOT NULL UNIQUE);
            CREATE TABLE IF NOT EXISTS sessions(id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
              title TEXT NOT NULL, provider TEXT NOT NULL, model TEXT NOT NULL, mode TEXT NOT NULL, status TEXT NOT NULL,
              created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, archived INTEGER NOT NULL DEFAULT 0, resume_id TEXT);
            CREATE TABLE IF NOT EXISTS messages(id INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
              role TEXT NOT NULL, content TEXT NOT NULL, created_at INTEGER NOT NULL);
            CREATE INDEX IF NOT EXISTS messages_session ON messages(session_id, id);
            CREATE INDEX IF NOT EXISTS messages_handoffs ON messages(session_id, id) WHERE role='handoff';").map_err(|e| e.to_string())?;
        let version: i64 = db
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(|e| e.to_string())?;
        if version < SCHEMA_VERSION {
            // One transactional backfill, using the existing session/message
            // index. Listing tasks subsequently reads only session metadata.
            let migration = db
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(|e| e.to_string())?;
            // Another app instance may have migrated while this one waited.
            let version: i64 = migration
                .pragma_query_value(None, "user_version", |row| row.get(0))
                .map_err(|e| e.to_string())?;
            if version < 2 {
                migration.execute_batch("ALTER TABLE sessions ADD COLUMN last_response_at INTEGER;
                UPDATE sessions SET last_response_at=(
                  SELECT MAX(created_at) FROM messages
                  WHERE session_id=sessions.id AND role='assistant' AND content<>'');
                CREATE TRIGGER messages_record_response AFTER INSERT ON messages
                  WHEN NEW.role='assistant' AND NEW.content<>''
                  BEGIN
                    UPDATE sessions SET last_response_at=MAX(COALESCE(last_response_at,NEW.created_at),NEW.created_at)
                    WHERE id=NEW.session_id;
                  END;
                PRAGMA user_version=2;").map_err(|e| e.to_string())?;
            }
            if version < 3 {
                migration
                    .execute_batch(
                        "ALTER TABLE messages ADD COLUMN tool_id TEXT;
                  CREATE UNIQUE INDEX messages_tool ON messages(session_id,tool_id);
                  PRAGMA user_version=3;",
                    )
                    .map_err(|e| e.to_string())?;
            }
            if version < 4 {
                migration
                    .execute_batch("ALTER TABLE sessions ADD COLUMN worktree_path TEXT;")
                    .map_err(|e| e.to_string())?;
            }
            if version < 5 {
                Self::migrate_legacy_worktrees(&migration)?;
                migration
                    .pragma_update(None, "user_version", 5)
                    .map_err(|e| e.to_string())?;
            }
            if version < 6 {
                migration.execute_batch("ALTER TABLE messages ADD COLUMN turn_duration_ms INTEGER CHECK(turn_duration_ms >= 0);
                    PRAGMA user_version=6;").map_err(|e| e.to_string())?;
            }
            if version < 7 {
                migration.execute_batch("ALTER TABLE sessions ADD COLUMN reasoning_effort TEXT;
                    ALTER TABLE sessions ADD COLUMN context_used_tokens INTEGER CHECK(context_used_tokens >= 0 AND context_used_tokens <= 1000000000);
                    ALTER TABLE sessions ADD COLUMN context_window INTEGER CHECK(context_window > 0 AND context_window <= 1000000000);
                    PRAGMA user_version=7;").map_err(|e| e.to_string())?;
            }
            if version < 8 {
                migration.execute_batch("ALTER TABLE sessions ADD COLUMN task_stage TEXT NOT NULL DEFAULT 'pending' CHECK(task_stage IN ('pending','in_progress','review','completed'));
                    ALTER TABLE sessions ADD COLUMN task_description TEXT NOT NULL DEFAULT '';
                    ALTER TABLE sessions ADD COLUMN completed_at INTEGER;
                    UPDATE sessions SET task_stage=CASE
                      WHEN status IN ('running','waiting','interrupted','error') THEN 'in_progress'
                      WHEN EXISTS(SELECT 1 FROM messages WHERE session_id=sessions.id) THEN 'review'
                      ELSE 'pending' END,
                      task_description=COALESCE((SELECT substr(content,1,131072) FROM messages WHERE session_id=sessions.id AND role='user' ORDER BY id LIMIT 1),'');
                    CREATE INDEX sessions_completed_archive ON sessions(completed_at) WHERE archived=0 AND task_stage='completed';
                    PRAGMA user_version=8;").map_err(|e| e.to_string())?;
            }
            if version < 9 {
                migration
                    .execute_batch(
                        "CREATE TABLE subagents(
                    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                    id TEXT NOT NULL,content TEXT NOT NULL,updated_at INTEGER NOT NULL,
                    PRIMARY KEY(session_id,id));
                    CREATE INDEX subagents_session_updated ON subagents(session_id,updated_at DESC);
                    PRAGMA user_version=9;",
                    )
                    .map_err(|e| e.to_string())?;
            }
            if version < 10 {
                migration
                    .execute_batch(
                        "ALTER TABLE sessions ADD COLUMN goal_state TEXT;
                    ALTER TABLE sessions ADD COLUMN codex_settings TEXT;
                    PRAGMA user_version=10;",
                    )
                    .map_err(|e| e.to_string())?;
            }
            if version < 11 {
                migration.execute_batch("CREATE TABLE IF NOT EXISTS architect_teams(session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,content TEXT NOT NULL);
                    CREATE TABLE IF NOT EXISTS architect_workers(parent_session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,worker_id TEXT NOT NULL,session_id TEXT NOT NULL UNIQUE REFERENCES sessions(id) ON DELETE CASCADE,PRIMARY KEY(parent_session_id,worker_id));
                    CREATE INDEX IF NOT EXISTS architect_workers_parent ON architect_workers(parent_session_id);
                    CREATE TABLE IF NOT EXISTS architect_requests(parent_session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,key TEXT NOT NULL,kind TEXT NOT NULL,content TEXT NOT NULL,worker_id TEXT NOT NULL,PRIMARY KEY(parent_session_id,key));
                    PRAGMA user_version=11;").map_err(|e|e.to_string())?;
            }
            if version < 12 {
                migration.execute_batch("CREATE TABLE IF NOT EXISTS architect_library(id INTEGER PRIMARY KEY CHECK(id=1),content TEXT NOT NULL CHECK(json_valid(content))); PRAGMA user_version=12;").map_err(|e|e.to_string())?;
            }
            if version < 13 {
                migration.execute_batch("CREATE TABLE IF NOT EXISTS turn_changes(id TEXT PRIMARY KEY,session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,message_id INTEGER NOT NULL UNIQUE REFERENCES messages(id) ON DELETE CASCADE,summary TEXT NOT NULL CHECK(json_valid(summary)),created_at INTEGER NOT NULL,diff_bytes INTEGER NOT NULL DEFAULT 0); CREATE INDEX IF NOT EXISTS turn_changes_session ON turn_changes(session_id,message_id); CREATE INDEX IF NOT EXISTS turn_changes_retained ON turn_changes(created_at,id) WHERE diff_bytes>0; CREATE TABLE IF NOT EXISTS turn_change_files(change_id TEXT NOT NULL REFERENCES turn_changes(id) ON DELETE CASCADE,path TEXT NOT NULL,detail TEXT NOT NULL CHECK(json_valid(detail)),PRIMARY KEY(change_id,path)); PRAGMA user_version=13;").map_err(|e|e.to_string())?;
            }
            if version < 14 {
                migration.execute_batch("CREATE TABLE IF NOT EXISTS context_recovery(session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,through_message_id INTEGER NOT NULL); PRAGMA user_version=14;").map_err(|e|e.to_string())?;
                migration.execute("INSERT INTO context_recovery(session_id,through_message_id) SELECT s.id,MAX(m.id) FROM sessions s JOIN messages m ON m.session_id=s.id WHERE m.role IN ('user','assistant') AND m.content<>'' AND EXISTS(SELECT 1 FROM messages notice WHERE notice.session_id=s.id AND notice.role='system' AND notice.content=?1) GROUP BY s.id ON CONFLICT(session_id) DO UPDATE SET through_message_id=MAX(through_message_id,excluded.through_message_id)", [crate::context_recovery::LEGACY_NOTICE]).map_err(|e|e.to_string())?;
            }
            if version < 15 {
                migration.execute_batch("CREATE TABLE IF NOT EXISTS moodboards(id TEXT PRIMARY KEY,project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,name TEXT NOT NULL,created_at INTEGER NOT NULL,updated_at INTEGER NOT NULL); CREATE INDEX IF NOT EXISTS moodboards_project ON moodboards(project_id,updated_at); CREATE TABLE IF NOT EXISTS moodboard_images(id TEXT PRIMARY KEY,board_id TEXT NOT NULL REFERENCES moodboards(id) ON DELETE CASCADE,name TEXT NOT NULL,caption TEXT NOT NULL DEFAULT '',mime_type TEXT NOT NULL,width INTEGER NOT NULL,height INTEGER NOT NULL,original BLOB NOT NULL,thumbnail BLOB NOT NULL,agent_image BLOB NOT NULL,created_at INTEGER NOT NULL); CREATE INDEX IF NOT EXISTS moodboard_images_board ON moodboard_images(board_id,created_at); PRAGMA user_version=15;").map_err(|e|e.to_string())?;
            }
            if version < 16 {
                migration.execute_batch("CREATE TABLE IF NOT EXISTS architect_messages(id INTEGER PRIMARY KEY AUTOINCREMENT,parent_session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,sender TEXT NOT NULL,recipient TEXT NOT NULL,request_key TEXT NOT NULL,content TEXT NOT NULL,created_at INTEGER NOT NULL,UNIQUE(parent_session_id,sender,request_key)); CREATE INDEX IF NOT EXISTS architect_messages_mailbox ON architect_messages(parent_session_id,recipient,id); CREATE INDEX IF NOT EXISTS architect_messages_team ON architect_messages(parent_session_id,id); PRAGMA user_version=16;").map_err(|e|e.to_string())?;
                // Codex saves its dynamic-tool catalog in its native context. Start a
                // fresh context once for team tasks so existing teams receive the new
                // role-specific coordination tools, retaining only their own history.
                migration.execute_batch("INSERT INTO context_recovery(session_id,through_message_id) SELECT s.id,MAX(m.id) FROM sessions s JOIN messages m ON m.session_id=s.id WHERE s.provider='codex' AND s.resume_id IS NOT NULL AND (s.id IN (SELECT session_id FROM architect_teams) OR s.id IN (SELECT session_id FROM architect_workers)) GROUP BY s.id ON CONFLICT(session_id) DO UPDATE SET through_message_id=MAX(through_message_id,excluded.through_message_id); UPDATE sessions SET resume_id=NULL,context_used_tokens=NULL,context_window=NULL WHERE provider='codex' AND (id IN (SELECT session_id FROM architect_teams) OR id IN (SELECT session_id FROM architect_workers));").map_err(|e|e.to_string())?;
            }
            if version < 17 {
                migration.execute_batch("CREATE TABLE IF NOT EXISTS jev_assessments(id TEXT PRIMARY KEY,session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,created_at INTEGER NOT NULL,report TEXT NOT NULL CHECK(json_valid(report))); CREATE INDEX IF NOT EXISTS jev_assessments_task ON jev_assessments(session_id,created_at DESC,id); CREATE INDEX IF NOT EXISTS jev_assessments_retention ON jev_assessments(created_at DESC,id); CREATE TABLE IF NOT EXISTS jev_project_rules(project_id TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,rules TEXT NOT NULL CHECK(json_valid(rules))); PRAGMA user_version=17;").map_err(|e|e.to_string())?;
            }
            if version < 18 {
                // Linked GitHub work and the branch behind each worktree checkout. Test
                // fixtures rebuild old schemas selectively, so the column add is guarded.
                let has_branch: i64 = migration.query_row("SELECT COUNT(*) FROM pragma_table_info('sessions') WHERE name='worktree_branch'", [], |r| r.get(0)).map_err(|e| e.to_string())?;
                if has_branch == 0 {
                    migration.execute_batch("ALTER TABLE sessions ADD COLUMN worktree_branch TEXT;").map_err(|e| e.to_string())?;
                }
                migration.execute_batch("CREATE TABLE IF NOT EXISTS task_links(session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,kind TEXT NOT NULL CHECK(kind IN ('issue','pull')),number INTEGER NOT NULL,url TEXT NOT NULL,title TEXT NOT NULL DEFAULT '',state TEXT NOT NULL DEFAULT '',checked_at INTEGER NOT NULL DEFAULT 0,PRIMARY KEY(session_id,kind)); CREATE INDEX IF NOT EXISTS task_links_number ON task_links(kind,number); PRAGMA user_version=18;").map_err(|e|e.to_string())?;
            }
            if version < 19 {
                // Guard the column because migration fixtures selectively rebuild older schemas.
                let has_prompt: i64 = migration.query_row("SELECT COUNT(*) FROM pragma_table_info('sessions') WHERE name='last_prompt_at'", [], |r| r.get(0)).map_err(|e| e.to_string())?;
                if has_prompt == 0 {
                    migration.execute_batch("ALTER TABLE sessions ADD COLUMN last_prompt_at INTEGER;").map_err(|e| e.to_string())?;
                }
                migration.execute_batch("UPDATE sessions SET last_prompt_at=(SELECT MAX(created_at) FROM messages WHERE session_id=sessions.id AND role='user' AND trim(content)<>'');
                  CREATE TRIGGER IF NOT EXISTS messages_record_prompt AFTER INSERT ON messages
                    WHEN NEW.role='user' AND trim(NEW.content)<>''
                    BEGIN
                      UPDATE sessions SET last_prompt_at=MAX(COALESCE(last_prompt_at,NEW.created_at),NEW.created_at) WHERE id=NEW.session_id;
                    END;
                  PRAGMA user_version=19;").map_err(|e| e.to_string())?;
                Self::backfill_legacy_prompt_activity(&migration)?;
            }
            if version < 20 {
                let has_origin: i64 = migration.query_row("SELECT COUNT(*) FROM pragma_table_info('sessions') WHERE name='title_origin'", [], |r| r.get(0)).map_err(|e| e.to_string())?;
                if has_origin == 0 {
                    migration.execute_batch("ALTER TABLE sessions ADD COLUMN title_origin TEXT NOT NULL DEFAULT 'legacy' CHECK(title_origin IN ('legacy','auto','manual'));").map_err(|e| e.to_string())?;
                }
                migration.execute_batch("PRAGMA user_version=20;").map_err(|e| e.to_string())?;
            }
            if version < 21 {
                // Older migration fixtures may already retain these columns.
                for (name, definition) in [
                    ("pinned", "INTEGER NOT NULL DEFAULT 0 CHECK(pinned IN (0,1))"),
                    ("sidebar_order", "INTEGER CHECK(sidebar_order >= 0)"),
                ] {
                    let exists: bool = migration.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('sessions') WHERE name=?1)", [name], |r| r.get(0)).map_err(|e| e.to_string())?;
                    if !exists {
                        migration.execute_batch(&format!("ALTER TABLE sessions ADD COLUMN {name} {definition};")).map_err(|e| e.to_string())?;
                    }
                }
                migration.execute_batch(&format!("CREATE INDEX IF NOT EXISTS sessions_sidebar ON sessions({SIDEBAR_ORDER}); PRAGMA user_version=21;")).map_err(|e| e.to_string())?;
            }
            if version < 22 {
                let has_draft: bool = migration.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('sessions') WHERE name='draft')", [], |r| r.get(0)).map_err(|e| e.to_string())?;
                if !has_draft {
                    migration.execute_batch("ALTER TABLE sessions ADD COLUMN draft INTEGER NOT NULL DEFAULT 0 CHECK(draft IN (0,1));").map_err(|e| e.to_string())?;
                }
                // A draft becomes a task when its first prompt is saved, dated from that prompt.
                migration.execute_batch("CREATE TRIGGER IF NOT EXISTS messages_publish_draft AFTER INSERT ON messages
                    WHEN NEW.role='user' AND trim(NEW.content)<>''
                    BEGIN
                      UPDATE sessions SET draft=0,created_at=NEW.created_at,updated_at=MAX(updated_at,NEW.created_at) WHERE id=NEW.session_id AND draft=1;
                    END;
                  PRAGMA user_version=22;").map_err(|e| e.to_string())?;
            }
            if version < 23 {
                // Messages typed while an agent works, delivered in order after the run.
                migration.execute_batch("CREATE TABLE IF NOT EXISTS queued_messages(
                    id TEXT PRIMARY KEY,
                    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                    position INTEGER NOT NULL,
                    text TEXT NOT NULL,
                    attachments TEXT NOT NULL DEFAULT '[]' CHECK(json_valid(attachments)),
                    created_at INTEGER NOT NULL,
                    updated_at INTEGER NOT NULL);
                  CREATE INDEX IF NOT EXISTS queued_messages_session ON queued_messages(session_id,position);
                  PRAGMA user_version=23;").map_err(|e| e.to_string())?;
            }
            if version < 24 {
                // Usage limits: when one was hit, when it resets (null when unknown), and
                // whether to continue automatically then. New user work clears all three.
                for (name, definition) in [
                    ("limited_at", "INTEGER"),
                    ("limited_until", "INTEGER"),
                    ("resume_at_reset", "INTEGER NOT NULL DEFAULT 0 CHECK(resume_at_reset IN (0,1))"),
                ] {
                    let exists: bool = migration.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('sessions') WHERE name=?1)", [name], |r| r.get(0)).map_err(|e| e.to_string())?;
                    if !exists {
                        migration.execute_batch(&format!("ALTER TABLE sessions ADD COLUMN {name} {definition};")).map_err(|e| e.to_string())?;
                    }
                }
                migration.execute_batch("CREATE TRIGGER IF NOT EXISTS messages_clear_limit AFTER INSERT ON messages
                    WHEN NEW.role='user' AND trim(NEW.content)<>''
                    BEGIN
                      UPDATE sessions SET limited_at=NULL,limited_until=NULL,resume_at_reset=0 WHERE id=NEW.session_id AND limited_at IS NOT NULL;
                    END;
                  PRAGMA user_version=24;").map_err(|e| e.to_string())?;
            }
            if version < 25 {
                // Bots: always-on agents reachable from channels (docs/bots.md).
                migration.execute_batch(crate::bots::SCHEMA).map_err(|e| e.to_string())?;
                migration.execute_batch("PRAGMA user_version=25;").map_err(|e| e.to_string())?;
            }
            if version < 26 {
                // Mirrors: a task that runs on another computer, and the last of its
                // messages copied here (docs/remote-access.md).
                for (name, definition) in [("remote_device", "TEXT"), ("remote_session", "TEXT"), ("remote_synced_id", "INTEGER NOT NULL DEFAULT 0")] {
                    let exists: bool = migration.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('sessions') WHERE name=?1)", [name], |r| r.get(0)).map_err(|e| e.to_string())?;
                    if !exists {
                        migration.execute_batch(&format!("ALTER TABLE sessions ADD COLUMN {name} {definition};")).map_err(|e| e.to_string())?;
                    }
                }
                migration.execute_batch("CREATE UNIQUE INDEX IF NOT EXISTS sessions_remote ON sessions(remote_device,remote_session) WHERE remote_session IS NOT NULL; PRAGMA user_version=26;").map_err(|e| e.to_string())?;
            }
            if version < 27 {
                // Cloud agents: the machine and run behind a task (docs/cloud-agents.md).
                let exists: bool = migration.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('sessions') WHERE name='cloud')", [], |r| r.get(0)).map_err(|e| e.to_string())?;
                if !exists {
                    migration.execute_batch("ALTER TABLE sessions ADD COLUMN cloud TEXT CHECK(cloud IS NULL OR json_valid(cloud));").map_err(|e| e.to_string())?;
                }
                migration.execute_batch("PRAGMA user_version=27;").map_err(|e| e.to_string())?;
            }
            if version < 28 {
                // Bots: an optional personality (soul.md) kept apart from instructions (docs/bots.md).
                crate::bots::migrate_soul(&migration)?;
                migration.execute_batch("PRAGMA user_version=28;").map_err(|e| e.to_string())?;
            }
            if version < 29 {
                // Bots: skill and MCP references, and the bot a project task was started with (docs/bots.md).
                crate::bots::migrate_capabilities(&migration)?;
                migration.execute_batch("PRAGMA user_version=29;").map_err(|e| e.to_string())?;
            }
            if version < 30 {
                // Durable links let Connect load only attachments belonging to a saved message.
                migration.execute_batch("CREATE TABLE IF NOT EXISTS message_attachments(
                    message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
                    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                    id TEXT NOT NULL,
                    kind TEXT NOT NULL CHECK(kind='image'),
                    name TEXT NOT NULL,
                    mime TEXT NOT NULL,
                    width INTEGER,
                    height INTEGER,
                    bytes INTEGER NOT NULL CHECK(bytes>=0),
                    file TEXT,
                    source TEXT NOT NULL CHECK(source IN ('file','moodboard')),
                    moodboard_id TEXT REFERENCES moodboards(id) ON DELETE CASCADE,
                    moodboard_image_id TEXT REFERENCES moodboard_images(id) ON DELETE CASCADE,
                    PRIMARY KEY(session_id,id),
                    CHECK((source='file' AND file IS NOT NULL AND moodboard_id IS NULL AND moodboard_image_id IS NULL) OR (source='moodboard' AND file IS NULL AND moodboard_id IS NOT NULL AND moodboard_image_id IS NOT NULL))
                  );
                  CREATE INDEX IF NOT EXISTS message_attachments_session_id ON message_attachments(session_id,id,message_id);
                  CREATE INDEX IF NOT EXISTS message_attachments_message ON message_attachments(message_id,session_id);
                  PRAGMA user_version=30;").map_err(|e|e.to_string())?;
            }
            if version < 31 {
                // Connect viewer cursors: where this computer left off in each host's event
                // journal, so a restart replays what it missed (docs/remote-access.md).
                migration.execute_batch("CREATE TABLE IF NOT EXISTS remote_cursors(device TEXT NOT NULL,session TEXT NOT NULL,epoch TEXT NOT NULL,seq INTEGER NOT NULL CHECK(seq>=0),PRIMARY KEY(device,session)); PRAGMA user_version=31;").map_err(|e| e.to_string())?;
            }
            if version < 32 {
                // Mirrors copy the host's newest page first, then older pages behind it: copied
                // messages take local id `remote_backfill_base + host id`, a range kept free when
                // the newest page was stored. NULL once nothing older is left to copy.
                let exists: bool = migration.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('sessions') WHERE name='remote_backfill_base')", [], |r| r.get(0)).map_err(|e| e.to_string())?;
                if !exists {
                    migration.execute_batch("ALTER TABLE sessions ADD COLUMN remote_backfill_base INTEGER;").map_err(|e| e.to_string())?;
                }
                migration.execute_batch("PRAGMA user_version=32;").map_err(|e| e.to_string())?;
            }
            if version < 33 {
                // A mirror's copy of a message the host cut to fit a small first page holds the
                // host id here until it is fetched whole, across restarts. NULL for every other row.
                let exists: bool = migration.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('messages') WHERE name='remote_cut')", [], |r| r.get(0)).map_err(|e| e.to_string())?;
                if !exists {
                    migration.execute_batch("ALTER TABLE messages ADD COLUMN remote_cut INTEGER;").map_err(|e| e.to_string())?;
                }
                migration.execute_batch("PRAGMA user_version=33;").map_err(|e| e.to_string())?;
            }
            if version < 34 {
                // Per-task usage attribution: every harness session id each task has run
                // under, so its token totals can be summed from the agents' own logs.
                migration.execute_batch("CREATE TABLE IF NOT EXISTS task_usage_links(session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,harness_id TEXT NOT NULL,created_at INTEGER NOT NULL,PRIMARY KEY(session_id,harness_id)); PRAGMA user_version=34;").map_err(|e| e.to_string())?;
            }
            if version < 35 {
                // Task schedules: wake-ups and timed messages for any thread (docs/schedules.md).
                migration.execute_batch(crate::schedules::SCHEMA).map_err(|e| e.to_string())?;
                migration.execute_batch("PRAGMA user_version=35;").map_err(|e| e.to_string())?;
            }
            if version < 36 {
                // Machine orchestration (docs/machine-orchestration.md): threads a task launched on
                // another computer, the wake message that reported each, whether the restart (not
                // the user) interrupted a task, and the user's Stop saved before the run is
                // signalled, so a quit right after it never counts as a restart interruption.
                migration.execute_batch("CREATE TABLE IF NOT EXISTS machine_threads(parent_session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                    session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE, created_at INTEGER NOT NULL, reported INTEGER NOT NULL DEFAULT 0);
                  CREATE INDEX IF NOT EXISTS machine_threads_parent ON machine_threads(parent_session_id,reported);").map_err(|e| e.to_string())?;
                for (table, name, definition) in [("sessions", "restart_interrupted", "INTEGER NOT NULL DEFAULT 0"), ("sessions", "stop_requested", "INTEGER NOT NULL DEFAULT 0"), ("machine_threads", "reported_by", "INTEGER")] {
                    let exists: bool = migration.query_row(&format!("SELECT EXISTS(SELECT 1 FROM pragma_table_info('{table}') WHERE name=?1)"), [name], |r| r.get(0)).map_err(|e| e.to_string())?;
                    if !exists {
                        migration.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {name} {definition};")).map_err(|e| e.to_string())?;
                    }
                }
                migration.execute_batch("CREATE INDEX IF NOT EXISTS machine_threads_reported_by ON machine_threads(reported_by) WHERE reported_by IS NOT NULL;
                  PRAGMA user_version=36;").map_err(|e| e.to_string())?;
            }
            if version < 37 {
                // Whether a remote device last saved each schedule, so the team gate is checked
                // again when it fires (`schedules::remote_team_gate`). Version 35's schema already
                // carries the column on databases created since; ids an unreleased build kept in
                // the settings row's `remoteSaved` list move into it (malformed settings JSON is skipped,
                // never failing startup). Released version 36 recorded nothing, so a schedule saved from a
                // phone there is indistinguishable: fail closed and mark every user-made schedule (agents'
                // own wakeups stay unmarked); a skipped run tells the user to save it on the desktop.
                let exists: bool = migration.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('task_schedules') WHERE name='saved_remotely')", [], |r| r.get(0)).map_err(|e| e.to_string())?;
                if !exists {
                    migration.execute_batch("ALTER TABLE task_schedules ADD COLUMN saved_remotely INTEGER NOT NULL DEFAULT 0;").map_err(|e| e.to_string())?;
                }
                migration.execute_batch("UPDATE task_schedules SET saved_remotely=1 WHERE created_by='user';
                  UPDATE task_schedules SET saved_remotely=1 WHERE id IN (SELECT j.value FROM scheduler_settings s, json_each(CASE WHEN json_valid(s.content) THEN s.content ELSE '{}' END,'$.remoteSaved') j WHERE s.id=1);
                  UPDATE scheduler_settings SET content=json_remove(content,'$.remoteSaved') WHERE id=1 AND json_valid(content);
                  PRAGMA user_version=37;").map_err(|e| e.to_string())?;
            }
            migration.commit().map_err(|e| e.to_string())?;
        }
        db.execute_batch("CREATE INDEX IF NOT EXISTS sessions_active_status ON sessions(status) WHERE status IN ('running','waiting');")
            .map_err(|e| e.to_string())?;
        Self::prepare_team_status(&mut db)?;
        let recovery = db.transaction().map_err(|e| e.to_string())?;
        // Only rows from before typed coordination existed are eligible for the
        // narrowly scoped legacy display projection. New user copies stay user text.
        Self::record_legacy_prompt_cutoff(&recovery)?;
        settle_unfinished_tools(
            &recovery,
            None,
            "\n\n[PandaCode was interrupted before this tool reported a result.]",
        )?;
        settle_unfinished_subagents(&recovery, None, "stopped")?;
        // Archived tasks are left out: the page shows no Interrupted badge for them.
        let restart_interrupted: i64 = recovery
            .query_row(
                "SELECT COUNT(*) FROM sessions WHERE status IN ('running','waiting') AND stop_requested=0 AND archived=0 AND (remote_device IS NULL OR id NOT IN (SELECT session_id FROM machine_threads))",
                [],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        recovery
            .execute(
                // Marked `restart_interrupted`: the restart, not the user, stopped them, so a
                // machine-thread wake may still start their next turn. A task the user stopped
                // (`stop_requested`) was not interrupted by the restart. A machine thread keeps
                // its status: its host runs it, and the subscription catches up, so its parent
                // is never told it settled.
                "UPDATE sessions SET status='interrupted',task_stage='in_progress',completed_at=NULL,restart_interrupted=1-stop_requested WHERE status IN ('running','waiting') AND (remote_device IS NULL OR id NOT IN (SELECT session_id FROM machine_threads))",
                [],
            )
            .map_err(|e| e.to_string())?;
        // A remote start PandaCode quit during never got its host task: the row is a local
        // draft again (an empty one is discarded with the other drafts). A machine thread
        // stays: its start is asked about again by its id (`mirror::load_starts`).
        recovery
            .execute(
                "UPDATE sessions SET remote_device=NULL,status='idle',draft=NOT EXISTS(SELECT 1 FROM messages WHERE session_id=sessions.id) WHERE remote_device IS NOT NULL AND remote_session IS NULL AND id NOT IN (SELECT session_id FROM machine_threads)",
                [],
            )
            .map_err(|e| e.to_string())?;
        recovery
            .execute(
                "UPDATE sessions SET goal_state=json_set(goal_state,'$.status','paused')
            WHERE json_valid(goal_state) AND json_extract(goal_state,'$.status')='active'",
                [],
            )
            .map_err(|e| e.to_string())?;
        // Every snapshot written since the last open (or all of them after `prepare_team_status`
        // cleared the entries) gets its entry first, so the side table names every running or
        // waiting team and the recovery parses only those snapshots. Its writes drop the entries
        // of the teams it interrupted (the update trigger), so a second backfill in the same
        // transaction records them as interrupted.
        recovery.execute_batch(TEAM_STATUS_BACKFILL).map_err(|e| e.to_string())?;
        recovery.execute_batch(TEAM_RECOVERY).map_err(|e| e.to_string())?;
        recovery.execute_batch(TEAM_STATUS_BACKFILL).map_err(|e| e.to_string())?;
        recovery.commit().map_err(|e| e.to_string())?;
        let ranked: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM sessions WHERE sidebar_order IS NOT NULL)", [], |r| r.get(0)).map_err(|e| e.to_string())?;
        if ranked { rank_published_drafts(&db)?; }
        let store = Self {
            db,
            path: path.to_path_buf(),
            bot_startup_recovery: Default::default(),
            restart_interrupted: usize::try_from(restart_interrupted).unwrap_or(0),
        };
        crate::architect::profiles::initialize(&store)?;
        store.settle_archived()?;
        Ok(store)
    }
    /// Older team releases stored scheduler prompts as user rows. Reuse their exact
    /// provenance check once during migration, rather than reading transcripts on every list.
    fn record_legacy_prompt_cutoff(db: &Connection) -> Result<()> {
        db.execute_batch("UPDATE architect_teams SET content=json_set(content,'$.legacyPromptThroughId',COALESCE((SELECT MAX(id) FROM messages WHERE session_id=architect_teams.session_id),0)) WHERE json_valid(content) AND COALESCE(CASE WHEN json_valid(content) THEN json_type(content,'$.legacyPromptThroughId') END,'null')='null';").map_err(|e|e.to_string())?;
        Ok(())
    }

    fn backfill_legacy_prompt_activity(db: &Connection) -> Result<()> {
        Self::record_legacy_prompt_cutoff(db)?;
        let mut teams = db.prepare("SELECT session_id FROM architect_teams WHERE COALESCE(CASE WHEN json_valid(content) THEN json_extract(content,'$.legacyPromptThroughId') END,0)>0").map_err(|e| e.to_string())?;
        let ids = teams.query_map([], |row| row.get::<_, String>(0)).map_err(|e| e.to_string())?;
        let mut messages = db.prepare("SELECT id,content,created_at FROM messages WHERE session_id=?1 AND role='user' AND trim(content)<>'' ORDER BY created_at DESC,id DESC").map_err(|e| e.to_string())?;
        for sid in ids {
            let sid = sid.map_err(|e| e.to_string())?;
            let rows = messages.query_map([&sid], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, row.get::<_, i64>(2)?))).map_err(|e| e.to_string())?;
            let mut prompt_at = None;
            for row in rows {
                let (id, content, created_at) = row.map_err(|e| e.to_string())?;
                if crate::architect::internal_turns::legacy_kind_in_db(db, &sid, id, &content)?.is_none() {
                    prompt_at = Some(created_at); break;
                }
            }
            db.execute("UPDATE sessions SET last_prompt_at=?2 WHERE id=?1", params![sid,prompt_at]).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn migrate_legacy_worktrees(db: &Connection) -> Result<()> {
        let projects = Self::read_projects(db)?;
        let registered: Vec<_> = projects
            .iter()
            .map(|project| PathBuf::from(&project.path))
            .collect();
        for legacy in &projects {
            let Some(parent) =
                crate::workspace::legacy_worktree_parent(Path::new(&legacy.path), &registered)
            else {
                continue;
            };
            let Some(project) = projects
                .iter()
                .find(|project| Path::new(&project.path) == parent)
            else {
                continue;
            };
            let moved = db.execute("UPDATE sessions SET project_id=?2,worktree_path=COALESCE(worktree_path,?3) WHERE project_id=?1",
                params![legacy.id,project.id,legacy.path]).map_err(|e| e.to_string())?;
            if moved == 0 {
                // An old worktree may have been created before its first task.
                let choice = db.query_row("SELECT provider,model FROM sessions WHERE project_id=?1 ORDER BY updated_at DESC LIMIT 1",
                    [&project.id], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
                    .optional().map_err(|e| e.to_string())?.unwrap_or_else(|| ("claude".into(), "default".into()));
                db.execute("INSERT INTO sessions(id,project_id,title,provider,model,mode,status,created_at,updated_at,worktree_path)
                    VALUES (?1,?2,'New conversation',?3,?4,'ask','idle',?5,?5,?6)",
                    params![id(),project.id,choice.0,choice.1,now(),legacy.path]).map_err(|e| e.to_string())?;
            }
            db.execute("DELETE FROM projects WHERE id=?1", [&legacy.id])
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn projects(&self) -> Result<Vec<Project>> {
        Self::read_projects(&self.db)
    }
    fn read_projects(db: &Connection) -> Result<Vec<Project>> {
        let mut stmt = db
            .prepare("SELECT id,name,path,rowid FROM projects ORDER BY name COLLATE NOCASE")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok(Project {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    path: r.get(2)?,
                    added_order: r.get(3)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }
    pub fn add_project(&self, path: &Path) -> Result<Project> {
        let path = path
            .canonicalize()
            .map_err(|e| format!("Cannot open folder: {e}"))?;
        if !path.is_dir() {
            return Err("Choose a folder.".into());
        }
        let path_str = path.to_string_lossy().to_string();
        let name = path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| path_str.clone());
        self.db
            .execute(
                "INSERT OR IGNORE INTO projects(id,name,path) VALUES (?1,?2,?3)",
                params![id(), name, path_str],
            )
            .map_err(|e| e.to_string())?;
        self.db
            .query_row(
                "SELECT id,name,path,rowid FROM projects WHERE path=?1",
                [path_str],
                |r| {
                    Ok(Project {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        path: r.get(2)?,
                        added_order: r.get(3)?,
                    })
                },
            )
            .map_err(|e| e.to_string())
    }
    pub fn project(&self, project_id: &str) -> Result<Project> {
        self.db
            .query_row(
                "SELECT id,name,path,rowid FROM projects WHERE id=?1",
                [project_id],
                |r| {
                    Ok(Project {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        path: r.get(2)?,
                        added_order: r.get(3)?,
                    })
                },
            )
            .optional()
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Project not found.".into())
    }
    /// Point a project at its folder's new location after the folder was renamed or
    /// moved outside PandaCode. Chats, tasks and history keep their ids.
    pub fn relink_project(&self, project_id: &str, path: &Path) -> Result<Project> {
        let project = self.project(project_id)?;
        if !path.is_absolute() {
            return Err("Choose an absolute folder path.".into());
        }
        let path = path
            .canonicalize()
            .map_err(|e| format!("Cannot open folder: {e}"))?;
        if !path.is_dir() {
            return Err("Choose a folder.".into());
        }
        // Chat folders are PandaCode-managed: never relink one, nor point a project into the chats root.
        let chats = crate::chats::root();
        let chats = chats.canonicalize().unwrap_or(chats);
        if crate::chats::is_chat_folder(Path::new(&project.path)) || path.starts_with(&chats) {
            return Err("Chat folders cannot be relinked.".into());
        }
        let path_str = path.to_string_lossy().to_string();
        if path_str == project.path {
            return Ok(project);
        }
        let taken: bool = self
            .db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE path=?1 AND id<>?2)",
                params![path_str, project_id],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if taken {
            return Err("Another project already uses this folder.".into());
        }
        // The project's name follows its folder's, as it did when the folder was added.
        let name = path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| project.name.clone());
        self.db
            .execute(
                "UPDATE projects SET name=?2,path=?3 WHERE id=?1",
                params![project_id, name, path_str],
            )
            .map_err(|e| e.to_string())?;
        self.project(project_id)
    }
    /// Worktree checkouts of a project's local tasks (they live beside the project folder,
    /// so a rename of the project leaves them in place but breaks their Git links).
    pub fn project_worktrees(&self, project_id: &str) -> Result<Vec<String>> {
        let mut stmt = self
            .db
            .prepare("SELECT DISTINCT worktree_path FROM sessions WHERE project_id=?1 AND worktree_path IS NOT NULL AND remote_device IS NULL")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([project_id], |r| r.get(0))
            .map_err(|e| e.to_string())?
            .collect::<std::result::Result<Vec<String>, _>>()
            .map_err(|e| e.to_string());
        rows
    }
    pub fn remove_project(&self, project_id: &str) -> Result<()> {
        self.db
            .execute("DELETE FROM projects WHERE id=?1", [project_id])
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    fn session_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Session> {
        let used_tokens: Option<i64> = r.get(14)?;
        let context_window: Option<i64> = r.get(15)?;
        let context_usage = used_tokens
            .and_then(|tokens| u64::try_from(tokens).ok())
            .and_then(|used_tokens| {
                let context_window = match context_window {
                    Some(window) => Some(u64::try_from(window).ok()?),
                    None => None,
                };
                let usage = ContextUsage {
                    used_tokens,
                    context_window,
                };
                usage.is_valid().then_some(usage)
            });
        Ok(Session {
            id: r.get(0)?,
            project_id: r.get(1)?,
            title: r.get(2)?,
            provider: r.get(3)?,
            model: r.get(4)?,
            mode: r.get(5)?,
            status: r.get(6)?,
            created_at: r.get(7)?,
            updated_at: r.get(8)?,
            archived: r.get(9)?,
            pinned: r.get(23)?,
            sidebar_order: r.get(24)?,
            draft: r.get(25)?,
            limited_at: r.get(26)?,
            limited_until: r.get(27)?,
            resume_at_reset: r.get(28)?,
            resume_id: r.get(10)?,
            last_response_at: r.get(11)?,
            last_prompt_at: r.get(22)?,
            worktree_path: r.get(12)?,
            reasoning_effort: r.get(13)?,
            context_usage,
            task_stage: r.get(16)?,
            task_description: r.get(17)?,
            completed_at: r.get(18)?,
            goal_state: r
                .get::<_, Option<String>>(19)?
                .and_then(|s| serde_json::from_str::<crate::goal_state::GoalState>(&s).ok())
                .filter(|g| g.is_valid()),
            codex_settings: r
                .get::<_, Option<String>>(20)?
                .and_then(|s| serde_json::from_str(&s).ok()),
            worktree_branch: r.get(21)?,
            remote_device: r.get::<_, Option<String>>(29)?.map(|id| RemoteDevice { name: crate::remote::device_label(&id), id }),
            cloud: r.get::<_, Option<String>>(30)?.as_deref().and_then(crate::cloud_agents::view),
            issue: None,
            pull_request: None,
        })
    }
    pub fn sessions(&self) -> Result<Vec<Session>> {
        // Lists only need a card preview. Full details remain in SQLite and are
        // fetched on demand by the task details panel or an agent's Start prompt.
        let mut stmt=self.db.prepare(&format!("SELECT id,project_id,title,provider,model,mode,status,created_at,updated_at,archived,resume_id,last_response_at,worktree_path,reasoning_effort,context_used_tokens,context_window,task_stage,{DESCRIPTION_PREVIEW_SQL},completed_at,goal_state,codex_settings,worktree_branch,last_prompt_at,pinned,sidebar_order,draft,limited_at,limited_until,resume_at_reset,remote_device,cloud FROM sessions WHERE draft=0 AND id NOT IN (SELECT session_id FROM architect_workers) ORDER BY {SIDEBAR_ORDER} LIMIT 500")).map_err(|e|e.to_string())?;
        let rows = stmt
            .query_map([], Self::session_row)
            .map_err(|e| e.to_string())?;
        let mut sessions = rows
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        self.attach_links(&mut sessions)?;
        Ok(sessions)
    }

    /// Narrow candidate query for the Running agents dock: only sessions whose SQLite status is
    /// running/waiting, whose architect team is active, or whose id is in `running_ids`.
    /// Preserves sidebar ordering without loading idle rows or `task_links`.
    pub(crate) fn dock_candidate_sessions(&self, running_ids: &[&str]) -> Result<Vec<Session>> {
        let running_json = serde_json::to_string(running_ids).map_err(|e| e.to_string())?;
        let mut stmt = self.db.prepare_cached(&format!(
            "SELECT id,project_id,title,provider,model,mode,status,created_at,updated_at,archived,resume_id,last_response_at,worktree_path,reasoning_effort,context_used_tokens,context_window,task_stage,{DESCRIPTION_PREVIEW_SQL},completed_at,goal_state,codex_settings,worktree_branch,last_prompt_at,pinned,sidebar_order,draft,limited_at,limited_until,resume_at_reset,remote_device,cloud \
             FROM sessions {DOCK_CANDIDATE_FILTER} \
             ORDER BY {SIDEBAR_ORDER} LIMIT 500"
        )).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([running_json], Self::session_row)
            .map_err(|e| e.to_string())?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }
    pub fn session(&self, sid: &str) -> Result<Session> {
        self.session_with_description(sid, "task_description")
    }

    pub(crate) fn session_preview(&self, sid: &str) -> Result<Session> {
        self.session_with_description(sid, DESCRIPTION_PREVIEW_SQL)
    }

    fn session_with_description(&self, sid: &str, description_sql: &str) -> Result<Session> {
        let mut session = self.db.query_row(&format!("SELECT id,project_id,title,provider,model,mode,status,created_at,updated_at,archived,resume_id,last_response_at,worktree_path,reasoning_effort,context_used_tokens,context_window,task_stage,{description_sql},completed_at,goal_state,codex_settings,worktree_branch,last_prompt_at,pinned,sidebar_order,draft,limited_at,limited_until,resume_at_reset,remote_device,cloud FROM sessions WHERE id=?1"),[sid],Self::session_row).optional().map_err(|e|e.to_string())?.ok_or_else(||String::from("Conversation not found."))?;
        self.attach_links(std::slice::from_mut(&mut session))?;
        Ok(session)
    }

    /// Saved Connect viewer cursors: (host device, host task, journal epoch, newest seq seen).
    pub fn remote_cursors(&self) -> Result<Vec<(String, String, String, u64)>> {
        let mut statement = self.db.prepare("SELECT device,session,epoch,seq FROM remote_cursors").map_err(|e| e.to_string())?;
        let rows = statement.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get::<_, i64>(3)?.max(0) as u64))).map_err(|e| e.to_string())?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())
    }

    /// Replaces one host's saved cursors with `seqs` under `epoch`.
    pub fn save_remote_cursors(&self, device: &str, epoch: &str, seqs: &[(String, u64)]) -> Result<()> {
        let transaction = self.db.unchecked_transaction().map_err(|e| e.to_string())?;
        transaction.execute("DELETE FROM remote_cursors WHERE device=?1", [device]).map_err(|e| e.to_string())?;
        let mut insert = transaction.prepare("INSERT INTO remote_cursors(device,session,epoch,seq) VALUES (?1,?2,?3,?4)").map_err(|e| e.to_string())?;
        for (session, seq) in seqs {
            insert.execute(params![device, session, epoch, i64::try_from(*seq).unwrap_or(i64::MAX)]).map_err(|e| e.to_string())?;
        }
        drop(insert);
        transaction.commit().map_err(|e| e.to_string())
    }

    /// Prompts sent from PandaCode per hour and agent since `since_ms`, for the usage calendar.
    pub fn prompt_activity(&self, since_ms: i64) -> Result<Vec<(i64, String, u64)>> {
        let mut statement = self
            .db
            .prepare("SELECT m.created_at/3600000,s.provider,COUNT(*) FROM messages m JOIN sessions s ON s.id=m.session_id WHERE m.role='user' AND m.created_at>=?1 GROUP BY 1,2 ORDER BY 1")
            .map_err(|e| e.to_string())?;
        let rows = statement
            .query_map([since_ms], |row| Ok((row.get(0)?, row.get(1)?, row.get::<_, i64>(2)?.max(0) as u64)))
            .map_err(|e| e.to_string())?;
        rows.collect::<std::result::Result<_, _>>().map_err(|e| e.to_string())
    }
    /// Tasks in a project whose title or conversation mentions `query`, newest first,
    /// each with a short excerpt around the first match in its messages.
    pub fn search_tasks(&self, project_id: &str, query: &str, limit: usize) -> Result<Vec<serde_json::Value>> {
        let query = query.trim();
        if query.is_empty() || query.chars().count() > 200 {
            return Err("Search for 1 to 200 characters.".into());
        }
        let pattern = format!("%{}%", query.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
        let mut statement = self.db.prepare(
            "SELECT s.id,s.title,s.updated_at,
               (SELECT m.content FROM messages m WHERE m.session_id=s.id AND m.role IN ('user','assistant') AND m.content LIKE ?2 ESCAPE '\\' ORDER BY m.id DESC LIMIT 1)
             FROM sessions s
             WHERE s.project_id=?1 AND s.draft=0 AND s.id NOT IN (SELECT session_id FROM architect_workers)
               AND (s.title LIKE ?2 ESCAPE '\\' OR EXISTS(SELECT 1 FROM messages m WHERE m.session_id=s.id AND m.role IN ('user','assistant') AND m.content LIKE ?2 ESCAPE '\\'))
             ORDER BY s.updated_at DESC LIMIT ?3").map_err(|e| e.to_string())?;
        let needle = query.to_lowercase();
        let rows = statement.query_map(params![project_id, pattern, limit as i64], |r| {
            let content: Option<String> = r.get(3)?;
            let excerpt = content.map(|text| {
                let lower = text.to_lowercase();
                let at = lower.find(&needle).unwrap_or(0);
                let start = text.char_indices().map(|(i, _)| i).take_while(|i| *i + 80 <= at).last().unwrap_or(0);
                text[start..].chars().take(220).collect::<String>()
            });
            Ok(serde_json::json!({"taskId": r.get::<_, String>(0)?, "title": r.get::<_, String>(1)?, "updatedAt": r.get::<_, i64>(2)?, "excerpt": excerpt}))
        }).map_err(|e| e.to_string())?;
        rows.collect::<std::result::Result<_, _>>().map_err(|e| e.to_string())
    }

    /// Records a usage limit hit by the task's run.
    pub fn set_limited(&self, sid: &str, until: Option<i64>) -> Result<()> {
        let until = until.filter(|at| *at > 0 && *at < 4_102_444_800_000);
        self.db.execute("UPDATE sessions SET limited_at=?2,limited_until=?3 WHERE id=?1", params![sid, now(), until]).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Turns automatic continuation at the reset on or off for a limited task.
    pub fn set_resume_at_reset(&self, sid: &str, enabled: bool) -> Result<Session> {
        let changed = self.db.execute("UPDATE sessions SET resume_at_reset=?2 WHERE id=?1 AND limited_at IS NOT NULL AND (?2=0 OR limited_until IS NOT NULL)", params![sid, enabled]).map_err(|e| e.to_string())?;
        if changed == 0 && enabled {
            return Err("This task has no usage limit with a known reset time.".into());
        }
        self.session(sid)
    }

    /// Clears a limit once it has been handled (resumed, archived or dismissed).
    pub fn clear_limited(&self, sid: &str) -> Result<()> {
        self.db.execute("UPDATE sessions SET limited_at=NULL,limited_until=NULL,resume_at_reset=0 WHERE id=?1", [sid]).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Tasks set to resume at reset whose limit has lifted (`pandacode serve` resumes them;
    /// the desktop window schedules the same sends from the frontend).
    pub fn due_limit_resumes(&self, now: i64) -> Result<Vec<String>> {
        let mut statement = self
            .db
            .prepare(
                "SELECT id FROM sessions WHERE resume_at_reset=1 AND limited_until IS NOT NULL AND limited_until<=?1 AND archived=0 AND draft=0 ORDER BY limited_until LIMIT 50",
            )
            .map_err(|e| e.to_string())?;
        let rows = statement.query_map([now], |r| r.get::<_, String>(0)).map_err(|e| e.to_string())?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(|e| e.to_string())
    }

    /// The PandaCode task already continuing an agent conversation, if any.
    pub fn imported_task(&self, provider: &str, resume_id: &str) -> Result<Option<String>> {
        self.db
            .query_row("SELECT id FROM sessions WHERE provider=?1 AND resume_id=?2 ORDER BY updated_at DESC LIMIT 1", params![provider, resume_id], |row| row.get(0))
            .optional()
            .map_err(|e| e.to_string())
    }

    /// Adds a conversation started outside PandaCode as a task that continues it:
    /// its history keeps original times, and the agent resumes `resume_id` on the next prompt.
    #[allow(clippy::too_many_arguments)]
    pub fn import_task(&self, project_id: &str, provider: &str, model: &str, title: &str, resume_id: &str, reasoning_effort: Option<&str>, created_at: i64, entries: &[(&str, String, i64)]) -> Result<Session> {
        let transaction = self.db.unchecked_transaction().map_err(|e| e.to_string())?;
        let task = self.create_session(project_id, provider, model, DEFAULT_PERMISSION_MODE)?;
        let title: String = title.chars().filter(|c| !c.is_control()).take(200).collect();
        let title = if title.trim().is_empty() { "Imported conversation".to_owned() } else { title.trim().to_owned() };
        let first = entries.first().map_or(created_at, |entry| entry.2).min(created_at.max(1));
        let last = entries.last().map_or(created_at, |entry| entry.2).max(first);
        self.db
            .execute(
                "UPDATE sessions SET resume_id=?2,title=?3,title_origin='manual',reasoning_effort=?4,task_stage='in_progress',created_at=?5,updated_at=?6 WHERE id=?1",
                params![task.id, resume_id, title, reasoning_effort, first, last],
            )
            .map_err(|e| e.to_string())?;
        for (role, content, at) in entries {
            self.db
                .execute("INSERT INTO messages(session_id,role,content,created_at) VALUES (?1,?2,?3,?4)", params![task.id, role, content, at])
                .map_err(|e| e.to_string())?;
        }
        transaction.commit().map_err(|e| e.to_string())?;
        self.session(&task.id)
    }

    /// Hides a task opened from New task until its first prompt is saved.
    pub fn mark_draft(&self, sid: &str) -> Result<Session> {
        self.db.execute("UPDATE sessions SET draft=1 WHERE id=?1 AND NOT EXISTS(SELECT 1 FROM messages WHERE session_id=?1)", [sid]).map_err(|e| e.to_string())?;
        self.session(sid)
    }

    /// Whether a task is still an unsent draft with no saved history.
    pub fn is_empty_draft(&self, sid: &str) -> Result<bool> {
        self.db.query_row("SELECT EXISTS(SELECT 1 FROM sessions WHERE id=?1 AND draft=1 AND NOT EXISTS(SELECT 1 FROM messages WHERE session_id=?1))", [sid], |r| r.get(0)).map_err(|e| e.to_string())
    }

    /// The ids among `ids` with no session row at all (drafts, archived tasks and architect
    /// workers all have one), in the order given. One query: the ids go in as one JSON
    /// parameter. Err when there are more than `MAX_MISSING_IDS` or one is too long.
    pub fn missing_sessions(&self, ids: &[String]) -> Result<Vec<String>> {
        if ids.len() > MAX_MISSING_IDS {
            return Err(format!("At most {MAX_MISSING_IDS} task ids can be checked at once."));
        }
        if ids.iter().any(|id| id.chars().count() > MAX_MISSING_ID_CHARS) {
            return Err(format!("A task id is longer than {MAX_MISSING_ID_CHARS} characters."));
        }
        let json = serde_json::to_string(ids).map_err(|e| e.to_string())?;
        let mut stmt = self
            .db
            .prepare_cached("SELECT value FROM json_each(?1) WHERE NOT EXISTS(SELECT 1 FROM sessions WHERE id=json_each.value) ORDER BY key")
            .map_err(|e| e.to_string())?;
        let rows = stmt.query_map([json], |r| r.get(0)).map_err(|e| e.to_string())?;
        rows.collect::<rusqlite::Result<Vec<String>>>().map_err(|e| e.to_string())
    }

    /// Removes drafts left from an earlier launch; none can be open yet.
    #[cfg(test)]
    pub fn discard_empty_drafts(&self) -> Result<usize> {
        self.discard_empty_drafts_before(i64::MAX)
    }

    /// Startup's sweep runs off the main thread, so a draft the window created since
    /// (`created_at >= cutoff`) is never taken with the ones left by the last launch.
    pub fn discard_empty_drafts_before(&self, cutoff: i64) -> Result<usize> {
        self.db.execute("DELETE FROM sessions WHERE draft=1 AND created_at<?1 AND NOT EXISTS(SELECT 1 FROM messages WHERE session_id=sessions.id) AND id NOT IN (SELECT session_id FROM architect_workers) AND id NOT IN (SELECT parent_session_id FROM architect_workers)", [cutoff]).map_err(|e| e.to_string())
    }

    pub fn pin_session(&self, sid: &str, pinned: bool) -> Result<Session> {
        let changed = self.db.execute(
            "UPDATE sessions SET pinned=?2 WHERE id=?1 AND id NOT IN (SELECT session_id FROM architect_workers)",
            params![sid, pinned],
        ).map_err(|e| e.to_string())?;
        if changed == 0 { return Err("Conversation not found or is a team worker.".into()); }
        self.session(sid)
    }

    pub fn reorder_sessions(&self, session_ids: &[String]) -> Result<Vec<Session>> {
        if session_ids.is_empty() || session_ids.len() > 500 {
            return Err("Reorder between 1 and 500 conversations at a time.".into());
        }
        let selected: std::collections::HashSet<&str> = session_ids.iter().map(String::as_str).collect();
        if selected.len() != session_ids.len() {
            return Err("A conversation may appear only once in the order.".into());
        }
        let transaction = rusqlite::Transaction::new_unchecked(&self.db, rusqlite::TransactionBehavior::Immediate).map_err(|e| e.to_string())?;
        // Work from the entire order, not the currently displayed project/search
        // result or the 500-row listing window, so hidden tasks keep their slots.
        let mut ordered = {
            let mut query = transaction.prepare(&format!("SELECT id,pinned FROM sessions WHERE draft=0 AND id NOT IN (SELECT session_id FROM architect_workers) ORDER BY {SIDEBAR_ORDER}")).map_err(|e| e.to_string())?;
            let rows = query.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?))).map_err(|e| e.to_string())?;
            rows.collect::<std::result::Result<Vec<_>, _>>().map_err(|e| e.to_string())?
        };
        let included = ordered.iter().filter(|(id, _)| selected.contains(id.as_str())).collect::<Vec<_>>();
        if included.len() != selected.len() {
            return Err("A conversation no longer exists or is a team worker.".into());
        }
        if included.iter().any(|(_, pinned)| *pinned != included[0].1) {
            return Err("Reorder pinned and unpinned conversations separately.".into());
        }
        let mut next = session_ids.iter();
        for (id, _) in &mut ordered {
            if selected.contains(id.as_str()) { *id = next.next().expect("validated selection count").clone(); }
        }
        {
            let mut update = transaction.prepare("UPDATE sessions SET sidebar_order=?2 WHERE id=?1").map_err(|e| e.to_string())?;
            for (rank, (id, _)) in ordered.iter().enumerate() {
                update.execute(params![id, rank as i64]).map_err(|e| e.to_string())?;
            }
        }
        transaction.commit().map_err(|e| e.to_string())?;
        rank_published_drafts(&self.db)?;
        self.sessions()
    }
    fn attach_links(&self, sessions: &mut [Session]) -> Result<()> {
        if sessions.is_empty() {
            return Ok(());
        }
        let mut stmt = self
            .db
            .prepare("SELECT session_id,kind,number,url,title,state,checked_at FROM task_links")
            .map_err(|e| e.to_string())?;
        let links = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    TaskLink {
                        kind: r.get(1)?,
                        number: r.get(2)?,
                        url: r.get(3)?,
                        title: r.get(4)?,
                        state: r.get(5)?,
                        checked_at: r.get(6)?,
                    },
                ))
            })
            .map_err(|e| e.to_string())?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        for (session_id, link) in links {
            if let Some(session) = sessions.iter_mut().find(|s| s.id == session_id) {
                if link.kind == "pull" {
                    session.pull_request = Some(link);
                } else {
                    session.issue = Some(link);
                }
            }
        }
        Ok(())
    }
    /// Replace the task's link of one kind; `None` removes it.
    pub fn set_task_link(&self, sid: &str, kind: &str, link: Option<&TaskLink>) -> Result<Session> {
        if !["issue", "pull"].contains(&kind) {
            return Err("Unknown link kind.".into());
        }
        self.session(sid)?;
        match link {
            Some(link) => {
                if link.number <= 0 || link.url.len() > 2048 || link.title.len() > 1024 || link.state.len() > 32 {
                    return Err("Invalid GitHub link.".into());
                }
                self.db.execute("INSERT INTO task_links(session_id,kind,number,url,title,state,checked_at) VALUES(?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(session_id,kind) DO UPDATE SET number=excluded.number,url=excluded.url,title=excluded.title,state=excluded.state,checked_at=excluded.checked_at",
                    params![sid, kind, link.number, link.url, link.title, link.state, now()]).map_err(|e| e.to_string())?;
            }
            None => {
                self.db
                    .execute("DELETE FROM task_links WHERE session_id=?1 AND kind=?2", params![sid, kind])
                    .map_err(|e| e.to_string())?;
            }
        }
        self.session(sid)
    }
    /// Linked numbers for one project, so states can be refreshed in one batch.
    pub fn project_links(&self, project_id: &str) -> Result<Vec<(String, TaskLink)>> {
        let mut stmt = self.db.prepare("SELECT l.session_id,l.kind,l.number,l.url,l.title,l.state,l.checked_at FROM task_links l JOIN sessions s ON s.id=l.session_id WHERE s.project_id=?1 ORDER BY l.number").map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([project_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    TaskLink {
                        kind: r.get(1)?,
                        number: r.get(2)?,
                        url: r.get(3)?,
                        title: r.get(4)?,
                        state: r.get(5)?,
                        checked_at: r.get(6)?,
                    },
                ))
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }
    /// Record refreshed states without touching which task owns which link.
    pub fn update_link_states(&self, project_id: &str, states: &[(String, i64, String, String)]) -> Result<()> {
        for (kind, number, state, title) in states {
            self.db.execute("UPDATE task_links SET state=?3,title=CASE WHEN ?4='' THEN title ELSE ?4 END,checked_at=?5 WHERE kind=?1 AND number=?2 AND session_id IN (SELECT id FROM sessions WHERE project_id=?6)",
                params![kind, number, state, title, now(), project_id]).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
    /// Give an unstarted task its own checkout, keeping the draft and settings.
    pub fn attach_worktree(&self, sid: &str, path: &Path, branch: &str) -> Result<Session> {
        let path = path
            .canonicalize()
            .map_err(|e| format!("Worktree folder is unavailable: {e}"))?;
        let changed = self.db.execute(
            "UPDATE sessions SET worktree_path=?2,worktree_branch=?3,updated_at=?4 WHERE id=?1 AND worktree_path IS NULL AND resume_id IS NULL AND status NOT IN ('running','waiting') AND NOT EXISTS (SELECT 1 FROM messages WHERE session_id=?1)",
            params![sid, path.to_string_lossy(), branch, now()],
        ).map_err(|e| e.to_string())?;
        if changed == 0 {
            return Err("This conversation already started. Create a new task in a worktree instead.".into());
        }
        self.session(sid)
    }
    /// How many messages the user has sent in a task, including the one being sent.
    pub fn user_turns(&self, sid: &str) -> Result<i64> {
        self.db.query_row("SELECT COUNT(*) FROM messages WHERE session_id=?1 AND role='user'", [sid], |r| r.get(0)).map_err(|e| e.to_string())
    }
    /// Whether a task can still be converted in place.
    pub fn worktree_attachable(&self, sid: &str) -> Result<bool> {
        let session = self.session(sid)?;
        if session.worktree_path.is_some() || session.resume_id.is_some() || ["running", "waiting"].contains(&session.status.as_str()) {
            return Ok(false);
        }
        let messages: i64 = self.db.query_row("SELECT COUNT(*) FROM messages WHERE session_id=?1", [sid], |r| r.get(0)).map_err(|e| e.to_string())?;
        Ok(messages == 0)
    }
    pub fn record_goal(
        &self,
        sid: &str,
        goal: Option<&crate::goal_state::GoalState>,
    ) -> Result<()> {
        let task = self.session(sid)?;
        if goal.is_some_and(|g| {
            !g.is_valid()
                || task.provider != "codex"
                || task.resume_id.as_deref() != Some(&g.thread_id)
        }) {
            return Err("Goal metadata does not belong to this Codex task.".into());
        }
        let data = goal
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| e.to_string())?;
        self.db
            .execute(
                "UPDATE sessions SET goal_state=?2 WHERE id=?1",
                params![sid, data],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// A cloud run re-attached after a restart: running again, so a Stop saved before the
    /// quit no longer counts.
    pub fn reattach_turn(&self, sid: &str) -> Result<()> {
        self.db.execute("UPDATE sessions SET status='running',task_stage='in_progress',completed_at=NULL,stop_requested=0 WHERE id=?1", [sid]).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn begin_goal_operation(&self, sid: &str) -> Result<()> {
        let task = self.session(sid)?;
        if task.archived || task.task_stage == "completed" {
            return Err("Reopen this task first.".into());
        }
        self.db.execute("UPDATE sessions SET status='running',task_stage='in_progress',completed_at=NULL,updated_at=?2,stop_requested=0 WHERE id=?1", params![sid,now()]).map_err(|e|e.to_string())?;
        Ok(())
    }

    pub fn create_session(
        &self,
        project_id: &str,
        provider: &str,
        model: &str,
        mode: &str,
    ) -> Result<Session> {
        self.project(project_id)?;
        if ![
            "claude",
            "codex",
            "kimi",
            "opencode",
            "glm",
            "antigravity",
            "grok",
            "mimo",
            "alibaba",
            "pi",
            "deepseek",
            "commandcode",
            "cline",
            "kilo",
            "omp",
            "github-copilot",
            "muse",
            "devin",
            "zcode",
            "hermes",
            "cursor",
        ]
        .contains(&provider)
        {
            return Err("Unknown provider.".into());
        }
        if !valid_permission_mode(mode) {
            return Err("Unknown permission mode.".into());
        }
        if model.len() > 200 {
            return Err("Model name is too long.".into());
        }
        let sid = id();
        let t = now();
        self.db.execute("INSERT INTO sessions(id,project_id,title,provider,model,mode,status,created_at,updated_at,title_origin) VALUES (?1,?2,'New conversation',?3,?4,?5,'idle',?6,?6,'auto')",params![sid,project_id,provider,model,mode,t]).map_err(|e|e.to_string())?;
        self.session(&sid)
    }

    pub fn create_board_task(
        &self,
        project_id: &str,
        provider: &str,
        model: &str,
        mode: &str,
        title: &str,
        description: &str,
    ) -> Result<Session> {
        Self::validate_task_details(title, description)?;
        // Validation happens before inserting, and rollback prevents orphaned
        // empty tasks if writing the description fails.
        let transaction = self.db.unchecked_transaction().map_err(|e| e.to_string())?;
        let task = self.create_session(project_id, provider, model, mode)?;
        self.db
            .execute(
                "UPDATE sessions SET title=?2,title_origin='manual',task_description=?3 WHERE id=?1",
                params![task.id, title.trim(), description.trim()],
            )
            .map_err(|e| e.to_string())?;
        transaction.commit().map_err(|e| e.to_string())?;
        self.session(&task.id)
    }

    fn validate_task_details(title: &str, description: &str) -> Result<()> {
        if title.trim().is_empty() || title.len() > 200 {
            return Err("Title must be 1–200 characters.".into());
        }
        if description.len() > crate::MESSAGE_LIMIT {
            return Err("Task details must be under 16 MiB.".into());
        }
        Ok(())
    }

    pub fn update_task_details(
        &self,
        sid: &str,
        title: &str,
        description: &str,
    ) -> Result<Session> {
        crate::architect::check_manual(self, sid)?;
        Self::validate_task_details(title, description)?;
        self.session(sid)?;
        let changed = self
            .db
            .execute(
                "UPDATE sessions SET title=?2,title_origin='manual',task_description=?3,updated_at=?4
             WHERE id=?1 AND status NOT IN ('running','waiting') AND archived=0",
                params![sid, title.trim(), description.trim(), now()],
            )
            .map_err(|e| e.to_string())?;
        if changed == 0 {
            return Err("Restore this task and stop its agent before editing its details.".into());
        }
        self.session(sid)
    }

    pub fn set_task_stage(&self, sid: &str, stage: &str) -> Result<Session> {
        crate::architect::check_manual(self, sid)?;
        let current = self.session(sid)?;
        // Work in progress comes from starting a task. The one way back by hand is undoing the
        // completion of a run that stopped or failed, which never left work in progress.
        let undoing = current.task_stage == "completed" && matches!(current.status.as_str(), "error" | "interrupted");
        if stage == "in_progress" && !undoing {
            return Err("Start the task to move it to work in progress.".into());
        }
        if !matches!(stage, "pending" | "review" | "completed" | "in_progress") {
            return Err("Unknown task stage.".into());
        }
        let changed = self
            .db
            .execute(
                "UPDATE sessions SET task_stage=?2,
               completed_at=CASE WHEN ?2='completed' THEN COALESCE(completed_at,?3) ELSE NULL END,
               updated_at=?3 WHERE id=?1 AND status NOT IN ('running','waiting') AND archived=0",
                params![sid, stage, now()],
            )
            .map_err(|e| e.to_string())?;
        if changed == 0 {
            return Err("Restore this task and stop its agent before changing its stage.".into());
        }
        self.session(sid)
    }

    /// Archiving is retired: archived tasks become ordinary completed ones.
    pub fn settle_archived(&self) -> Result<usize> {
        self.db
            .execute(
                "UPDATE sessions SET archived=0,task_stage='completed',
                 completed_at=COALESCE(completed_at,updated_at) WHERE archived=1",
                [],
            )
            .map_err(|e| e.to_string())
    }
    /// Resolve the selected task's checkout without silently falling back to the main folder.
    pub fn workspace_root(&self, project_id: &str, session_id: Option<&str>) -> Result<PathBuf> {
        let project = self.project(project_id)?;
        let worktree = if let Some(session_id) = session_id {
            let task = self.session(session_id)?;
            if task.project_id != project_id {
                return Err("This task does not belong to the selected project.".into());
            }
            // A mirror's checkout is on the other computer, never this disk.
            if let Some(device) = task.remote_device {
                return Err(format!("This task runs on {}.", device.name));
            }
            task.worktree_path
        } else {
            None
        };
        let is_worktree = worktree.is_some();
        let kind = if is_worktree { "Worktree" } else { "Project" };
        let path = PathBuf::from(worktree.unwrap_or(project.path))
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

    pub fn create_worktree_session_on(&self, source: &Session, path: &Path, branch: Option<&str>) -> Result<Session> {
        self.project(&source.project_id)?;
        let path = path
            .canonicalize()
            .map_err(|e| format!("Worktree folder is unavailable: {e}"))?;
        if !path.is_dir() {
            return Err("Worktree folder is unavailable.".into());
        }
        let sid = id();
        let t = now();
        self.db.execute("INSERT INTO sessions(id,project_id,title,provider,model,mode,status,created_at,updated_at,worktree_path,reasoning_effort,worktree_branch,title_origin)
            VALUES (?1,?2,'New conversation',?3,?4,?8,'idle',?5,?5,?6,?7,?9,'auto')",
            params![sid,source.project_id,source.provider,source.model,t,path.to_string_lossy(),source.reasoning_effort,source.mode,branch])
            .map_err(|e| e.to_string())?;
        self.session(&sid)
    }

    pub fn configure(
        &self,
        sid: &str,
        provider: &str,
        model: &str,
        project_id: Option<&str>,
    ) -> Result<Session> {
        crate::architect::check_manual(self, sid)?;
        if ![
            "claude",
            "codex",
            "kimi",
            "opencode",
            "glm",
            "antigravity",
            "grok",
            "mimo",
            "alibaba",
            "pi",
            "deepseek",
            "commandcode",
            "cline",
            "kilo",
            "omp",
            "github-copilot",
            "muse",
            "devin",
            "zcode",
            "hermes",
            "cursor",
        ]
        .contains(&provider)
        {
            return Err("Unknown provider.".into());
        }
        if model.len() > 200 {
            return Err("Model name is too long.".into());
        }
        if let Some(project_id) = project_id {
            self.project(project_id)?;
        }
        let current = self.session(sid)?;
        // Queue the handoff and replace the native context atomically. Keep the
        // project fixed once a conversation exists, but let another harness continue it.
        let switching = current.provider != provider;
        let needs_handoff = switching && (current.resume_id.is_some() || self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM messages WHERE session_id=?1 AND role IN ('user','assistant','coordination'))", [sid], |r| r.get::<_, bool>(0)
        ).map_err(|e| e.to_string())?);
        // New-task creation can already have a transaction. Without history,
        // configuration is still one atomic UPDATE, even if team defaults chose another harness.
        let transaction = needs_handoff.then(|| self.db.unchecked_transaction()).transpose().map_err(|e| e.to_string())?;
        if needs_handoff { crate::context_recovery::queue(self, sid)?; }
        let changed = self
            .db
            .execute(
                "UPDATE sessions SET provider=?2,model=?3,project_id=COALESCE(?5,project_id),
               resume_id=CASE WHEN provider<>?2 THEN NULL ELSE resume_id END,
               goal_state=CASE WHEN provider<>?2 THEN NULL ELSE goal_state END,
               codex_settings=CASE WHEN provider<>?2 THEN NULL ELSE codex_settings END,
               reasoning_effort=CASE WHEN provider<>?2 OR model<>?3 THEN NULL ELSE reasoning_effort END,
               context_used_tokens=CASE WHEN provider<>?2 OR model<>?3 THEN NULL ELSE context_used_tokens END,
               context_window=CASE WHEN provider<>?2 OR model<>?3 THEN NULL ELSE context_window END,
               updated_at=?4
             WHERE id=?1 AND status NOT IN ('running','waiting')
               AND (worktree_path IS NULL OR project_id=COALESCE(?5,project_id))
               AND (project_id=COALESCE(?5,project_id) OR (resume_id IS NULL AND NOT EXISTS
               (SELECT 1 FROM messages WHERE session_id=?1)))",
                params![sid, provider, model, now(), project_id],
            )
            .map_err(|e| e.to_string())?;
        let session = self.session(sid)?;
        if changed == 0 {
            if ["running", "waiting"].contains(&session.status.as_str()) {
                return Err(
                    "Stop the agent before changing its project, provider, or model.".into(),
                );
            }
            if session.worktree_path.is_some()
                && project_id.is_some_and(|id| id != session.project_id)
            {
                return Err("A worktree task stays in its original project. Create a new task to use another project.".into());
            }
            if project_id.is_some_and(|id| id != session.project_id) {
                return Err("Create a new task to use a different project after a conversation has started.".into());
            }
            return Err(
                "Create a new task to use a different provider after a conversation has started."
                    .into(),
            );
        }
        if needs_handoff {
            let notice = serde_json::json!({
                "fromProvider": current.provider, "toProvider": provider,
                "summary": "Switched harness. The next message includes up to 200 recent conversation entries (64 KiB). Files and project stay in place. Older text may be shortened; private reasoning, native tool state, and image contents are not transferred. Reattach images if needed."
            });
            self.message(sid, "handoff", &notice.to_string())?;
        }
        if let Some(transaction) = transaction { transaction.commit().map_err(|e| e.to_string())?; }
        Ok(session)
    }
    pub fn set_reasoning_effort(&self, sid: &str, effort: Option<&str>) -> Result<Session> {
        crate::architect::check_manual(self, sid)?;
        let session = self.session(sid)?;
        let effort = effort.map(str::trim).filter(|effort| !effort.is_empty());
        crate::providers::validate_reasoning_effort(&session.provider, effort)?;
        let changed = self.db.execute(
            "UPDATE sessions SET reasoning_effort=?2,updated_at=?3 WHERE id=?1 AND status NOT IN ('running','waiting')",
            params![sid, effort, now()],
        ).map_err(|e| e.to_string())?;
        if changed == 0 {
            return Err("Stop the agent before changing its reasoning effort.".into());
        }
        self.session(sid)
    }

    pub fn record_context_usage(&self, sid: &str, usage: &ContextUsage) -> Result<()> {
        if !usage.is_valid() {
            return Err("Invalid context usage metadata.".into());
        }
        let changed = self
            .db
            .execute(
                "UPDATE sessions SET context_used_tokens=?2,context_window=?3 WHERE id=?1",
                params![
                    sid,
                    usage.used_tokens as i64,
                    usage.context_window.map(|window| window as i64)
                ],
            )
            .map_err(|e| e.to_string())?;
        if changed == 0 {
            return Err("Conversation not found.".into());
        }
        Ok(())
    }
    pub fn update(
        &self,
        sid: &str,
        title: Option<String>,
        archived: Option<bool>,
        model: Option<String>,
        mode: Option<String>,
    ) -> Result<()> {
        crate::architect::check_manual(self, sid)?;
        let session = self.session(sid)?;
        if title
            .as_ref()
            .is_some_and(|s| s.trim().is_empty() || s.len() > 200)
        {
            return Err("Title must be 1–200 characters.".into());
        }
        if model.as_ref().is_some_and(|s| s.len() > 200) {
            return Err("Model name is too long.".into());
        }
        if mode.as_ref().is_some_and(|s| !valid_permission_mode(s)) {
            return Err("Unknown permission mode.".into());
        }
        if (model.is_some() || mode.is_some())
            && matches!(session.status.as_str(), "running" | "waiting")
        {
            return Err("Stop the agent before changing its model or approval behavior.".into());
        }
        let changed = self.db.execute("UPDATE sessions SET title=COALESCE(?2,title),title_origin=CASE WHEN ?2 IS NOT NULL THEN 'manual' ELSE title_origin END,archived=COALESCE(?3,archived),model=COALESCE(?4,model),mode=COALESCE(?5,mode),
            completed_at=CASE WHEN archived=1 AND ?3=0 AND task_stage='completed' THEN ?6 ELSE completed_at END,
            reasoning_effort=CASE WHEN model<>COALESCE(?4,model) THEN NULL ELSE reasoning_effort END,
            context_used_tokens=CASE WHEN model<>COALESCE(?4,model) THEN NULL ELSE context_used_tokens END,
            context_window=CASE WHEN model<>COALESCE(?4,model) THEN NULL ELSE context_window END,
            updated_at=?6 WHERE id=?1 AND ((?4 IS NULL AND ?5 IS NULL) OR status NOT IN ('running','waiting'))",params![sid,title,archived,model,mode,now()]).map_err(|e|e.to_string())?;
        if changed == 0 {
            return Err("Stop the agent before changing its model or approval behavior.".into());
        }
        Ok(())
    }
    /// Saves the user's Stop before the run is signalled (see `Store::open`). Only a
    /// running local task takes it; the next turn start clears it.
    pub fn request_stop(&self, sid: &str) -> Result<()> {
        self.db.execute("UPDATE sessions SET stop_requested=1 WHERE id=?1 AND status IN ('running','waiting') AND remote_device IS NULL", [sid]).map_err(|e| e.to_string())?;
        Ok(())
    }
    pub fn status(&self, sid: &str, status: &str) -> Result<()> {
        self.db
            .execute(
                "UPDATE sessions SET status=?2,updated_at=?3 WHERE id=?1",
                params![sid, status, now()],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    pub fn resume(&self, sid: &str, resume_id: &str) -> Result<()> {
        self.db
            .execute(
                "UPDATE sessions SET resume_id=?2,goal_state=CASE WHEN resume_id=?2 THEN goal_state ELSE NULL END WHERE id=?1",
                params![sid, resume_id],
            )
            .map_err(|e| e.to_string())?;
        self.db
            .execute(
                "INSERT OR IGNORE INTO task_usage_links(session_id,harness_id,created_at) VALUES (?1,?2,?3)",
                params![sid, resume_id, now()],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    /// Every harness session id the task has run under, including the current resume id.
    pub fn usage_links(&self, sid: &str) -> Result<Vec<String>> {
        let mut stmt = self
            .db
            .prepare("SELECT harness_id FROM task_usage_links WHERE session_id=?1 UNION SELECT resume_id FROM sessions WHERE id=?1 AND resume_id IS NOT NULL")
            .map_err(|e| e.to_string())?;
        let mut ids: Vec<String> = stmt
            .query_map([sid], |row| row.get(0))
            .map_err(|e| e.to_string())?
            .collect::<std::result::Result<_, _>>()
            .map_err(|e| e.to_string())?;
        ids.sort();
        ids.dedup();
        Ok(ids)
    }
    pub fn message(&self, sid: &str, role: &str, content: &str) -> Result<()> {
        self.insert_message(sid, role, content).map(|_| ())
    }
    /// `message`, returning the new row's id (an error event carries it so the window can dismiss that row).
    pub fn insert_message(&self, sid: &str, role: &str, content: &str) -> Result<i64> {
        self.db
            .execute(
                "INSERT INTO messages(session_id,role,content,created_at) VALUES (?1,?2,?3,?4)",
                params![sid, role, content, now()],
            )
            .map_err(|e| e.to_string())?;
        Ok(self.db.last_insert_rowid())
    }
    /// Deletes only `role='error'` rows of `sid` whose id is listed; every other id is left alone.
    /// Messages carry no derived state besides INSERT triggers, so a plain delete stays consistent.
    /// A task that runs on another computer (`remote_device`) deletes nothing: its rows are copies
    /// the mirror's backfill (`remote/mirror.rs` `oldest_copied`) could copy back, so the window
    /// only hides them for the app session.
    pub fn dismiss_error_messages(&self, sid: &str, ids: &[i64]) -> Result<usize> {
        if ids.len() > MAX_DISMISS_ERROR_IDS {
            return Err(format!("Dismiss at most {MAX_DISMISS_ERROR_IDS} errors at a time."));
        }
        if ids.is_empty() {
            return Ok(0);
        }
        let tx = self.db.unchecked_transaction().map_err(|e| e.to_string())?;
        let mut deleted = 0;
        {
            let mut stmt = tx
                .prepare("DELETE FROM messages WHERE session_id=?1 AND role='error' AND id=?2 AND NOT EXISTS (SELECT 1 FROM sessions WHERE id=?1 AND remote_device IS NOT NULL)")
                .map_err(|e| e.to_string())?;
            for id in ids {
                deleted += stmt.execute(params![sid, id]).map_err(|e| e.to_string())?;
            }
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(deleted)
    }
    /// The newest `limit` tool records of the session whose saved JSON contains
    /// `fragment` (see `tool_images::search_fragment`). Only a cheap prefilter: the
    /// caller parses and matches the records after releasing the store lock.
    /// Newest first, older than message `before` when given, so callers can page with the lock
    /// released between batches. Returns (message id, content).
    pub fn tool_records_containing(&self, sid: &str, fragment: &str, before: Option<i64>, limit: usize) -> Result<Vec<(i64, String)>> {
        let mut stmt = self.db.prepare_cached(
            "SELECT id, content FROM messages WHERE session_id=?1 AND role='tool' AND instr(content,?2)>0 AND id<?3 ORDER BY id DESC LIMIT ?4",
        ).map_err(|e| e.to_string())?;
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let before = before.unwrap_or(i64::MAX);
        let rows = stmt
            .query_map(params![sid, fragment, before, limit], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?;
        rows.collect::<std::result::Result<_, _>>().map_err(|e| e.to_string())
    }
    /// RETURNING ties the timer to this exact insert even with concurrent tasks.
    pub fn start_turn_message(&self, sid: &str, content: &str) -> Result<i64> {
        self.db
            .query_row(
                "INSERT INTO messages(session_id,role,content,created_at)
            VALUES (?1,'user',?2,?3) RETURNING id",
                params![sid, content, now()],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())
    }

    /// Claim execution and save its initiating message together. A failed insert
    /// rolls the claim back; concurrent callers cannot enqueue a second run.
    pub fn begin_task_turn(&self, sid: &str, content: &str) -> Result<i64> {
        self.begin_task_turn_with_kind(sid, content, None)
    }

    pub fn begin_task_turn_with_kind(
        &self,
        sid: &str,
        content: &str,
        kind: Option<crate::architect::internal_turns::CoordinationKind>,
    ) -> Result<i64> {
        self.begin_task_turn_reporting(sid, content, kind, &[])
    }

    /// As `begin_task_turn_with_kind`, also marking the machine threads `reported` reports
    /// in the same transaction, so a wake is never lost or repeated.
    pub fn begin_task_turn_reporting(
        &self,
        sid: &str,
        content: &str,
        kind: Option<crate::architect::internal_turns::CoordinationKind>,
        reported: &[String],
    ) -> Result<i64> {
        if content.trim().is_empty() || content.len() > crate::MESSAGE_LIMIT {
            return Err("Write a message under 16 MiB first.".into());
        }
        let transaction = self.db.unchecked_transaction().map_err(|e| e.to_string())?;
        let session = self.session(sid)?;
        let title: String = if kind.is_none() && session.title == "New conversation"
            && crate::session_titles::automatic(self, sid)? {
            content
                .lines()
                .next()
                .unwrap_or(content)
                .chars()
                .take(64)
                .collect()
        } else {
            session.title
        };
        let claimed = self
            .db
            .execute(
                "UPDATE sessions SET status='running',task_stage='in_progress',completed_at=NULL,
                title=?2,updated_at=?3,restart_interrupted=0,stop_requested=0 WHERE id=?1 AND archived=0 AND task_stage<>'completed'
                AND status NOT IN ('running','waiting')",
                params![sid, title, now()],
            )
            .map_err(|e| e.to_string())?;
        if claimed == 0 {
            return Err("Restore or reopen the task and stop its agent before starting it.".into());
        }
        let message_id = if let Some(kind) = kind {
            let saved = crate::architect::internal_turns::encode(kind, content)?;
            self.db.query_row("INSERT INTO messages(session_id,role,content,created_at) VALUES(?1,'coordination',?2,?3) RETURNING id",params![sid,saved,now()],|row|row.get(0)).map_err(|e|e.to_string())?
        } else {
            self.start_turn_message(sid, content)?
        };
        for child in reported {
            // A thread still running (its computer went offline) stays unreported: the wake told
            // of it once (`reported_by`), and its end reports as usual.
            self.db.execute("UPDATE machine_threads SET reported_by=?3,reported=NOT EXISTS(SELECT 1 FROM sessions WHERE id=?1 AND status IN ('running','waiting')) WHERE session_id=?1 AND parent_session_id=?2", params![child, sid, message_id]).map_err(|e| e.to_string())?;
        }
        transaction.commit().map_err(|e| e.to_string())?;
        Ok(message_id)
    }

    pub fn finish_task_turn(&self, sid: &str, successful: bool, stopped: bool) -> Result<()> {
        self.finish_task_operation(sid, successful, stopped, None)
    }

    pub fn finish_task_operation(
        &self,
        sid: &str,
        successful: bool,
        stopped: bool,
        restore_stage: Option<&str>,
    ) -> Result<()> {
        if restore_stage.is_some_and(|stage| !matches!(stage, "pending" | "in_progress" | "review"))
        {
            return Err("Invalid task stage for a context command.".into());
        }
        let status = if stopped {
            "interrupted"
        } else if successful {
            "idle"
        } else {
            "error"
        };
        self.db
            .execute(
                "UPDATE sessions SET status=?2,restart_interrupted=0,
               task_stage=CASE WHEN json_valid(goal_state) AND json_extract(goal_state,'$.status')<>'complete' THEN 'in_progress' ELSE COALESCE(?5, CASE WHEN ?3 THEN 'review' ELSE 'in_progress' END) END,
               completed_at=NULL,updated_at=?4 WHERE id=?1",
                params![sid, status, successful && !stopped, now(), restore_stage],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn finish_turn(&self, sid: &str, message_id: i64, duration_ms: i64) -> Result<()> {
        if duration_ms < 0 {
            return Err("Turn duration cannot be negative.".into());
        }
        let changed = self
            .db
            .execute(
                "UPDATE messages SET turn_duration_ms=COALESCE(turn_duration_ms,?3)
            WHERE session_id=?1 AND id=?2 AND role IN ('user','coordination')",
                params![sid, message_id, duration_ms],
            )
            .map_err(|e| e.to_string())?;
        if changed == 0 {
            return Err("The initiating turn message was not found.".into());
        }
        Ok(())
    }

    /// Keep tool start/progress/result snapshots in one ordered transcript row.
    pub fn tool_message(&self, sid: &str, tool_id: &str, content: &str) -> Result<()> {
        if tool_id.is_empty() || tool_id.len() > 512 || content.len() > 96 * 1024 {
            return Err("Tool activity exceeded its storage limit.".into());
        }
        self.db
            .execute(
                "INSERT INTO messages(session_id,role,content,created_at,tool_id)
          VALUES (?1,'tool',?2,?3,?4)
          ON CONFLICT(session_id,tool_id) DO UPDATE SET content=excluded.content",
                params![sid, content, now(), tool_id],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    pub fn finish_tools(&self, sid: &str) -> Result<()> {
        settle_unfinished_tools(
            &self.db,
            Some(sid),
            "\n\n[The turn ended before this tool reported a result.]",
        )
    }

    /// Subagent history is independent of the bounded parent message window.
    pub fn save_subagent(
        &self,
        sid: &str,
        activity: &crate::providers::SubagentActivity,
    ) -> Result<()> {
        let content = serde_json::to_string(activity).map_err(|error| error.to_string())?;
        if activity.id.is_empty() || activity.id.len() > 1024 {
            return Err("Subagent activity has an invalid ID.".into());
        }
        self.db.execute("INSERT INTO subagents(session_id,id,content,updated_at) VALUES (?1,?2,?3,?4)
            ON CONFLICT(session_id,id) DO UPDATE SET content=excluded.content,updated_at=excluded.updated_at",
            params![sid,activity.id,content,activity.updated_at]).map_err(|error| error.to_string())?;
        Ok(())
    }

    pub fn subagents(&self, sid: &str) -> Result<Vec<crate::providers::SubagentActivity>> {
        self.session(sid)?;
        let mut query = self
            .db
            .prepare(
                "SELECT content FROM subagents WHERE session_id=?1
            ORDER BY updated_at DESC,id DESC",
            )
            .map_err(|error| error.to_string())?;
        let rows = query
            .query_map([sid], |row| row.get::<_, String>(0))
            .map_err(|error| error.to_string())?;
        rows.map(|row| {
            let content = row.map_err(|error| error.to_string())?;
            serde_json::from_str(&content).map_err(|error| error.to_string())
        })
        .collect()
    }

    /// The list of a task's children without their tools and with short previews. SQLite still
    /// parses each snapshot, but only this much of it crosses into Rust and on to the webview.
    // ponytail: the parse is linear in saved bytes; give `subagents` plain columns if a task's
    // history ever makes opening its thread slow.
    pub fn subagent_rows(&self, sid: &str) -> Result<Vec<crate::subagent_state::SubagentRow>> {
        self.session(sid)?;
        let mut query = self
            .db
            .prepare(
                "SELECT id,json_extract(content,'$.parentId'),json_extract(content,'$.name'),
                    substr(json_extract(content,'$.prompt'),1,?2),json_extract(content,'$.status'),
                    substr(json_extract(content,'$.response'),1,?2),json_array_length(content,'$.tools'),
                    json_extract(content,'$.startedAt'),json_extract(content,'$.updatedAt')
                 FROM subagents WHERE session_id=?1 ORDER BY updated_at DESC,id DESC",
            )
            .map_err(|error| error.to_string())?;
        let rows = query
            .query_map(params![sid, crate::subagent_state::PREVIEW_CHARS], |row| {
                Ok(crate::subagent_state::SubagentRow {
                    id: row.get(0)?,
                    parent_id: row.get(1)?,
                    name: row.get(2)?,
                    prompt: row.get(3)?,
                    status: row.get(4)?,
                    response: row.get(5)?,
                    tool_count: row.get(6)?,
                    started_at: row.get(7)?,
                    updated_at: row.get(8)?,
                })
            })
            .map_err(|error| error.to_string())?;
        rows.map(|row| row.map_err(|error| error.to_string())).collect()
    }

    /// One saved child in full.
    pub fn subagent(&self, sid: &str, id: &str) -> Result<Option<crate::providers::SubagentActivity>> {
        let content: Option<String> = self
            .db
            .query_row("SELECT content FROM subagents WHERE session_id=?1 AND id=?2", [sid, id], |row| row.get(0))
            .optional()
            .map_err(|error| error.to_string())?;
        content.map(|content| serde_json::from_str(&content).map_err(|error| error.to_string())).transpose()
    }

    pub fn finish_subagents(&self, sid: &str, status: &str) -> Result<()> {
        settle_unfinished_subagents(&self.db, Some(sid), status)
    }

    /// Fetch one complete saved conversation message on demand. App-origin
    /// coordination prompts stay private even if older versions stored them as user text.
    pub fn message_content(&self, sid: &str, message_id: i64) -> Result<String> {
        let selected: Option<(String, String)> = self
            .db
            .query_row(
                "SELECT role,content FROM messages WHERE session_id=?1 AND id=?2",
                params![sid, message_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let (role, content) =
            selected.ok_or("This saved message does not belong to the selected task.")?;
        if !matches!(role.as_str(), "user" | "assistant")
            || (role == "user"
                && crate::architect::internal_turns::legacy_kind(self, sid, message_id, &content)?
                    .is_some())
        {
            return Err("Choose a saved user message or assistant response.".into());
        }
        Ok(content)
    }

    /// The next saved switch identifies the provider at this point, even when
    /// that switch lies outside the requested page or fork boundary. The partial
    /// index visits only handoffs and reads at most one small app-owned notice.
    pub(crate) fn provider_at_message(&self, sid: &str, message_id: i64) -> Result<String> {
        let current = self.db.query_row("SELECT provider FROM sessions WHERE id=?1", [sid], |r| r.get(0))
            .optional().map_err(|e| e.to_string())?.ok_or("Conversation not found.")?;
        let next: Option<String> = self.db.query_row(
            "SELECT substr(content,1,4096) FROM messages WHERE session_id=?1 AND role='handoff' AND id>?2 ORDER BY id LIMIT 1",
            params![sid, message_id], |row| row.get(0),
        ).optional().map_err(|e| e.to_string())?;
        Ok(next.as_deref().and_then(handoff_from_provider).unwrap_or(current))
    }

    pub fn messages(&self, sid: &str, before: Option<i64>) -> Result<Vec<Message>> {
        self.messages_within(sid, before, PAGE_LIMIT, PAGE_MAX_BYTES)
    }

    /// The newest `limit` messages before `before` whose text and change summaries fit in
    /// `max_bytes`, oldest first. The newest one is always kept, so a tight budget never hides
    /// the history (`has_older` is read from the first row returned).
    pub fn messages_within(&self, sid: &str, before: Option<i64>, limit: usize, max_bytes: usize) -> Result<Vec<Message>> {
        self.db.query_row("SELECT 1 FROM sessions WHERE id=?1", [sid], |_| Ok(()))
            .optional().map_err(|e| e.to_string())?.ok_or("Conversation not found.")?;
        let limit = i64::try_from(limit.clamp(1, PAGE_LIMIT)).unwrap_or(PAGE_LIMIT as i64);
        // Read only the assistant preview before allocating the saved response.
        // BLOB substr preserves embedded NUL; four extra bytes keep any partial
        // UTF-8 code point beyond the existing byte-safe display truncation.
        let mut stmt=self.db.prepare("SELECT m.id,m.session_id,m.role,CASE WHEN m.role='assistant' THEN COALESCE(substr(CAST(m.content AS BLOB),1,131076),X'') ELSE m.content END,m.created_at,m.turn_duration_ms,t.summary FROM messages m LEFT JOIN turn_changes t ON t.message_id=m.id WHERE m.session_id=?1 AND m.id<?2 ORDER BY m.id DESC LIMIT ?3").map_err(|e|e.to_string())?;
        let rows = stmt
            .query_map(params![sid, before.unwrap_or(i64::MAX), limit], |r| {
                let role: String = r.get(2)?;
                let content = match r.get_ref(3)? {
                    rusqlite::types::ValueRef::Blob(bytes) if role == "assistant" => {
                        String::from_utf8_lossy(bytes).into_owned()
                    }
                    _ => r.get(3)?,
                };
                Ok(Message {
                    id: r.get(0)?,
                    session_id: r.get(1)?,
                    role,
                    content,
                    created_at: r.get(4)?,
                    turn_duration_ms: r.get(5)?,
                    author_provider: None,
                    coordination_kind: None,
                    turn_changes: r
                        .get::<_, Option<String>>(6)?
                        .map(|s| {
                            serde_json::from_str(&s).map_err(|e| {
                                rusqlite::Error::FromSqlConversionFailure(
                                    6,
                                    rusqlite::types::Type::Text,
                                    Box::new(e),
                                )
                            })
                        })
                        .transpose()?,
                })
            })
            .map_err(|e| e.to_string())?;
        let mut page = Vec::new();
        let mut bytes = 0;
        for row in rows {
            let mut message = row.map_err(|e| e.to_string())?;
            crate::architect::internal_turns::project_message(self, &mut message)?;
            const NOTICE:&str="\n\n[Message preview truncated at 128 KiB. The provider retains the complete conversation.]";
            if message.content.len() > 128 * 1024 {
                let mut end = 128 * 1024 - NOTICE.len();
                while !message.content.is_char_boundary(end) {
                    end -= 1;
                }
                message.content.truncate(end);
                message.content.push_str(NOTICE);
            }
            let metadata_bytes = message
                .turn_changes
                .as_ref()
                .map(|c| serde_json::to_vec(c).map_or(0, |s| s.len()))
                .unwrap_or(0);
            if !page.is_empty() && bytes + message.content.len() + metadata_bytes > max_bytes {
                break;
            }
            bytes += message.content.len() + metadata_bytes;
            page.push(message);
        }
        if let Some(last) = page.first() {
            let mut author = self.provider_at_message(sid, last.id)?;
            // Rows are newest first. An in-page switch changes the author of
            // the preceding responses without another database lookup.
            for message in &mut page {
                if message.role == "handoff" {
                    if let Some(from) = handoff_from_provider(&message.content) { author = from; }
                } else if message.role == "assistant" {
                    message.author_provider = Some(author.clone());
                }
            }
        }
        page.reverse();
        Ok(page)
    }
    pub fn message_page(&self, sid: &str, before: Option<i64>) -> Result<MessagePage> {
        self.message_page_within(sid, before, PAGE_LIMIT, PAGE_MAX_BYTES)
    }

    /// `message_page` within `messages_within`'s bounds: thread open asks for a tighter tail.
    pub fn message_page_within(&self, sid: &str, before: Option<i64>, limit: usize, max_bytes: usize) -> Result<MessagePage> {
        let messages = self.messages_within(sid, before, limit, max_bytes)?;
        // IDs are shared by every task, so the first ID alone cannot tell us
        // whether this task has earlier history. The session/id index keeps
        // this lookup bounded even when the returned page hit its byte limit.
        let has_older = match messages.first() {
            Some(first) => self
                .db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM messages WHERE session_id=?1 AND id<?2)",
                    params![sid, first.id],
                    |row| row.get(0),
                )
                .map_err(|e| e.to_string())?,
            None => false,
        };
        Ok(MessagePage {
            messages,
            has_older,
        })
    }
}

fn handoff_from_provider(content: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(content).ok()?;
    let from = value.get("fromProvider")?.as_str()?;
    let to = value.get("toProvider")?.as_str()?;
    value.get("summary")?.as_str()?;
    let known = |provider: &str| {
        matches!(
            provider,
            "claude"
                | "codex"
                | "kimi"
                | "opencode"
                | "glm"
                | "antigravity"
                | "grok"
                | "mimo" | "alibaba"
                | "pi"
                | "deepseek"
                | "commandcode" | "cline" | "kilo"
                | "omp"
                | "github-copilot"
                | "muse"
                | "devin"
                | "zcode"
                | "hermes"
                | "cursor"
        )
    };
    (known(from) && known(to)).then(|| from.to_owned())
}

/// `missing_sessions` input limits (the `sessions_missing` IPC).
pub const MAX_MISSING_IDS: usize = 2000;
pub const MAX_MISSING_ID_CHARS: usize = 128;

#[cfg(test)]
#[path = "storage_sidebar_tests.rs"]
mod sidebar_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_memory_checkpoints_wal_with_no_writer_and_tolerates_a_busy_writer() {
        let directory = std::env::temp_dir().join(format!("pandacode-release-wal-{}", id()));
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("store.sqlite");
        let store = Store::open(&path).unwrap();
        store.db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())).unwrap();
        let before = std::fs::metadata(&path).unwrap().len();
        store.db.execute_batch(
            "CREATE TABLE release_probe (data BLOB);
             INSERT INTO release_probe VALUES (zeroblob(65536));",
        ).unwrap();
        let writer = Connection::open(&path).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        store.release_memory().unwrap();
        writer.execute_batch("ROLLBACK").unwrap();
        store.release_memory().unwrap();
        assert!(std::fs::metadata(&path).unwrap().len() > before);
        drop(writer);
        drop(store);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn release_memory_evicts_file_pages_and_preserves_cached_statements() {
        let directory = std::env::temp_dir().join(format!("pandacode-release-memory-{}", id()));
        std::fs::create_dir(&directory).unwrap();
        let store = Store::open(&directory.join("store.sqlite")).unwrap();
        store
            .db
            .execute_batch(
                "CREATE TABLE release_probe (data BLOB);
                 INSERT INTO release_probe VALUES (zeroblob(65536));",
            )
            .unwrap();
        let sql = "SELECT sum(length(data)) FROM release_probe";
        let query = || -> i64 {
            store
                .db
                .prepare_cached(sql)
                .unwrap()
                .query_row([], |row| row.get(0))
                .unwrap()
        };
        assert_eq!(query(), 65536);
        let (pager_before, statements_before) = store.memory_usage();
        store.release_memory().unwrap();
        let (pager_after, statements_after) = store.memory_usage();
        assert!(pager_after.unwrap() < pager_before.unwrap());
        assert!(statements_before.unwrap() > 0);
        assert_eq!(statements_after, statements_before);
        assert_eq!(query(), 65536);
        let cache_size: i64 = store
            .db
            .pragma_query_value(None, "cache_size", |row| row.get(0))
            .unwrap();
        assert_eq!(cache_size, -1024);
        drop(store);
        std::fs::remove_dir_all(directory).unwrap();
    }

    fn empty_session() -> (Store, Session) {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let project = store.add_project(&std::env::temp_dir()).unwrap();
        let session = store
            .create_session(&project.id, "claude", "sonnet", "auto")
            .unwrap();
        (store, session)
    }

    #[test]
    fn dock_candidates_use_active_indexes_and_preserve_sidebar_order() {
        let (store, task) = empty_session();
        store.db.execute(
            "WITH RECURSIVE counter(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM counter WHERE i<5000)
             INSERT INTO sessions(id,project_id,title,provider,model,mode,status,created_at,updated_at)
             SELECT 'idle-'||i,?1,'Idle','codex','default','ask','idle',0,0 FROM counter",
            [&task.project_id],
        ).unwrap();
        store.db.execute(
            "UPDATE sessions SET status=CASE id WHEN 'idle-1' THEN 'running' ELSE 'waiting' END, created_at=1
             WHERE id IN ('idle-1','idle-2','idle-6','idle-7')",
            [],
        ).unwrap();
        store.mark_draft("idle-6").unwrap();
        store.save_team("idle-3", r#"{"status":"waiting"}"#, "waiting").unwrap();
        store.pin_session("idle-3", true).unwrap();
        store.db.execute(
            "INSERT INTO architect_teams(session_id,content) VALUES('idle-4','{\"status\":\"running\"}')",
            [],
        ).unwrap();
        store.db.execute(
            "INSERT INTO architect_workers(parent_session_id,worker_id,session_id) VALUES('idle-3','worker','idle-7')",
            [],
        ).unwrap();
        let candidates = store.dock_candidate_sessions(&["idle-1", "idle-5", "missing"]).unwrap();
        let ids: Vec<_> = candidates.iter().map(|session| session.id.as_str()).collect();
        assert_eq!(ids, ["idle-3", "idle-1", "idle-2", "idle-4", "idle-5"]);

        let mut query = store.db.prepare(&format!(
            "EXPLAIN QUERY PLAN SELECT id FROM sessions {DOCK_CANDIDATE_FILTER} ORDER BY {SIDEBAR_ORDER} LIMIT 500",
        )).unwrap();
        let plan = query.query_map(["[]"], |row| row.get::<_, String>(3)).unwrap()
            .collect::<rusqlite::Result<Vec<_>>>().unwrap();
        assert!(plan.iter().any(|step| step.contains("SEARCH sessions USING INDEX sessions_active_status")), "{plan:?}");
        assert!(plan.iter().any(|step| step.contains("architect_team_status_by_status")), "{plan:?}");
        assert!(plan.iter().any(|step| step.contains("SEARCH sessions") && step.contains("(id=?)")), "{plan:?}");
        assert!(!plan.iter().any(|step| step.starts_with("SCAN sessions")), "{plan:?}");
    }

    #[test]
    fn missing_sessions_lists_only_ids_with_no_row_at_all() {
        let (store, task) = empty_session();
        let draft = store.create_session(&task.project_id, "claude", "sonnet", "auto").unwrap();
        store.mark_draft(&draft.id).unwrap();
        let archived = store.create_session(&task.project_id, "claude", "sonnet", "auto").unwrap();
        store.db.execute("UPDATE sessions SET archived=1 WHERE id=?1", [&archived.id]).unwrap();
        let ids: Vec<String> = ["gone-1", &task.id, &draft.id, "x' OR 1=1 --", &archived.id, "gone-2"].iter().map(|s| s.to_string()).collect();
        assert_eq!(store.missing_sessions(&ids).unwrap(), ["gone-1", "x' OR 1=1 --", "gone-2"]);
        assert_eq!(store.missing_sessions(&[]).unwrap(), Vec::<String>::new());
        let many: Vec<String> = (0..MAX_MISSING_IDS).map(|i| format!("id-{i}")).collect();
        assert_eq!(store.missing_sessions(&many).unwrap().len(), MAX_MISSING_IDS);
        let too_many: Vec<String> = (0..=MAX_MISSING_IDS).map(|i| format!("id-{i}")).collect();
        assert!(store.missing_sessions(&too_many).is_err());
        assert!(store.missing_sessions(&["é".repeat(MAX_MISSING_ID_CHARS)]).is_ok());
        assert!(store.missing_sessions(&["a".repeat(MAX_MISSING_ID_CHARS + 1)]).is_err());
    }

    #[test]
    fn tool_records_containing_reads_only_this_sessions_tool_records() {
        let (store, session) = empty_session();
        let other = store.create_session(&session.project_id, "claude", "sonnet", "auto").unwrap();
        for n in 0..5 {
            store.message(&session.id, "tool", &format!(r#"{{"type":"tool_activity","input":"/tmp/shot{n}.png"}}"#)).unwrap();
        }
        store.message(&session.id, "user", "/tmp/shot9.png").unwrap();
        store.message(&other.id, "tool", r#"{"type":"tool_activity","input":"/tmp/shot7.png"}"#).unwrap();
        let rows = store.tool_records_containing(&session.id, "shot", None, 3).unwrap();
        assert_eq!(rows.len(), 3);
        assert!(rows[0].1.contains("shot4.png"), "newest first: {rows:?}");
        // The next page starts below the oldest id of the previous one.
        let next = store.tool_records_containing(&session.id, "shot", Some(rows[2].0), 3).unwrap();
        assert_eq!(next.len(), 2);
        assert!(next[0].1.contains("shot1.png") && next[1].1.contains("shot0.png"), "{next:?}");
        assert!(store.tool_records_containing(&session.id, "shot9", None, 10).unwrap().is_empty());
        assert!(store.tool_records_containing(&session.id, "shot7", None, 10).unwrap().is_empty());
        assert_eq!(store.tool_records_containing(&other.id, "shot7", None, 10).unwrap().len(), 1);
    }

    /// Launch lookups consider only rows whose stored path could name the folder.
    #[test]
    fn launch_project_lookup_filters_rows_by_path_before_resolving_links() {
        let root = std::env::temp_dir().join(format!("pandacode-launch-{}", uuid::Uuid::new_v4()));
        let (main, worktree, other) = (root.join("main"), root.join("tree"), root.join("other"));
        for dir in [&main, &worktree, &other] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let store = Store::open(Path::new(":memory:")).unwrap();
        let project = store.add_project(&main).unwrap();
        let unrelated = store.add_project(&other).unwrap();
        let task = store
            .create_session(&project.id, "claude", "default", "ask")
            .unwrap();
        store
            .create_worktree_session_on(&task, &worktree, None)
            .unwrap();
        // Rows that can't name the folder are left out by SQL before anything is resolved.
        for i in 0..20 {
            let folder = root.join(format!("unrelated-{i}"));
            std::fs::create_dir_all(&folder).unwrap();
            let task = store
                .create_session(&unrelated.id, "claude", "default", "ask")
                .unwrap();
            store
                .create_worktree_session_on(&task, &folder, None)
                .unwrap();
        }
        let id = |cwd: &Path| store.launch_project_at(cwd).unwrap().map(|(id, _)| id);
        assert_eq!(id(&worktree), Some(project.id.clone()));
        assert_eq!(
            id(&root.join("other").join("..").join("tree")),
            Some(project.id.clone())
        );
        assert_eq!(id(&main.join(".")), Some(project.id.clone()));
        assert_eq!(id(&other), Some(unrelated.id.clone()));
        assert_eq!(id(&root), None);
        #[cfg(unix)]
        {
            // A link with another name still resolves through the folder it points at.
            let link = root.join("linked");
            std::os::unix::fs::symlink(&worktree, &link).unwrap();
            assert_eq!(id(&link), Some(project.id.clone()));
        }
        let [given, resolved, ..] = launch_path_patterns(&worktree, &worktree);
        assert_eq!(
            (given.as_str(), resolved.as_str()),
            (worktree.to_str().unwrap(), worktree.to_str().unwrap())
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// Usage-limit resumes list only flagged tasks whose reset has passed (serve mode).
    #[test]
    fn limit_resumes_are_only_the_due_flagged_live_tasks() {
        let (store, due) = empty_session();
        let future = store.create_session(&due.project_id, "claude", "sonnet", "auto").unwrap();
        let draft = store.create_session(&due.project_id, "claude", "sonnet", "auto").unwrap();
        store.mark_draft(&draft.id).unwrap();
        for (sid, until) in [(&due.id, Some(1000)), (&future.id, Some(4_000_000_000_000)), (&draft.id, Some(1000))] {
            store.set_limited(sid, until).unwrap();
            store.set_resume_at_reset(sid, true).unwrap();
        }
        assert!(store.due_limit_resumes(500).unwrap().is_empty());
        assert_eq!(store.due_limit_resumes(2000).unwrap(), vec![due.id.clone()]);
        // A task that is no longer flagged waits like any other.
        store.set_resume_at_reset(&due.id, false).unwrap();
        assert!(store.due_limit_resumes(2000).unwrap().is_empty());
    }

    #[test]
    fn a_new_task_published_after_a_manual_reorder_is_listed_first_and_stays_there() {
        let (store, first) = empty_session();
        let second = store.create_session(&first.project_id, "claude", "sonnet", "auto").unwrap();
        let ids = |store: &Store| store.sessions().unwrap().into_iter().map(|task| task.id).collect::<Vec<_>>();
        // Nothing arranged yet: a published draft stays unranked and activity orders the list.
        let early = store.mark_draft(&store.create_session(&first.project_id, "claude", "sonnet", "auto").unwrap().id).unwrap();
        store.message(&early.id, "user", "First").unwrap();
        assert_eq!(store.session(&early.id).unwrap().sidebar_order, None);
        store.reorder_sessions(&[first.id.clone(), second.id.clone(), early.id.clone()]).unwrap();
        let draft = store.mark_draft(&store.create_session(&first.project_id, "codex", "gpt-5", "auto").unwrap().id).unwrap();
        assert_eq!(store.session(&draft.id).unwrap().sidebar_order, None, "drafts are not ranked");
        store.message(&draft.id, "user", "Build the thing").unwrap();
        assert_eq!(store.session(&draft.id).unwrap().sidebar_order, Some(0));
        assert_eq!(ids(&store), vec![draft.id.clone(), first.id.clone(), second.id.clone(), early.id.clone()]);
        // Reordering two other tasks keeps it on top instead of ranking it last.
        store.reorder_sessions(&[second.id.clone(), first.id.clone()]).unwrap();
        assert_eq!(ids(&store), vec![draft.id.clone(), second.id.clone(), first.id.clone(), early.id.clone()]);
    }

    #[test]
    fn projects_list_by_name_and_carry_the_order_they_were_added() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let root = std::env::temp_dir().join(format!("pandacode-added-{}", id()));
        for name in ["zeta", "alpha", "mid"] { std::fs::create_dir_all(root.join(name)).unwrap(); }
        let added = ["zeta", "alpha", "mid"].map(|name| store.add_project(&root.join(name)).unwrap());
        assert!(added[0].added_order < added[1].added_order && added[1].added_order < added[2].added_order);
        let listed = store.projects().unwrap();
        assert_eq!(listed.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["alpha", "mid", "zeta"]);
        assert_eq!(listed.iter().find(|p| p.name == "zeta").unwrap().added_order, added[0].added_order);
        assert_eq!(store.project(&added[2].id).unwrap().added_order, added[2].added_order);
        let json = serde_json::to_value(&listed[0]).unwrap();
        assert!(json.get("addedOrder").is_some_and(|value| value.is_i64()));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn relinking_points_the_project_at_its_moved_folder() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let root = std::env::temp_dir().join(format!("pandacode-relink-{}", id()));
        std::fs::create_dir_all(root.join("before")).unwrap();
        std::fs::create_dir_all(root.join("after")).unwrap();
        let project = store.add_project(&root.join("before")).unwrap();
        let moved = store.relink_project(&project.id, &root.join("after")).unwrap();
        assert_eq!(moved.path, root.join("after").canonicalize().unwrap().to_string_lossy().to_string());
        // The project's label follows the folder's new name.
        assert_eq!(moved.name, "after");
        assert_eq!(store.project(&project.id).unwrap().path, moved.path);
        assert!(store.project_worktrees(&project.id).unwrap().is_empty());
        // Picking the folder the project already points at changes nothing.
        assert_eq!(store.relink_project(&project.id, &root.join("after")).unwrap().id, project.id);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn relinking_refuses_missing_taken_file_and_chat_folders() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let root = std::env::temp_dir().join(format!("pandacode-relink-{}", id()));
        std::fs::create_dir_all(root.join("one")).unwrap();
        std::fs::create_dir_all(root.join("two")).unwrap();
        let one = store.add_project(&root.join("one")).unwrap();
        let two = store.add_project(&root.join("two")).unwrap();
        // The folder was renamed away, so the chosen path does not resolve.
        assert!(store.relink_project(&one.id, &root.join("gone")).is_err());
        // Relative paths would resolve against the app's working directory.
        assert!(store.relink_project(&one.id, Path::new("two")).is_err());
        // The chats root itself is PandaCode's, not a project folder.
        assert!(store.relink_project(&one.id, &crate::chats::root()).is_err());
        // Another project already lives at the chosen folder.
        assert!(store.relink_project(&one.id, &root.join("two")).is_err());
        assert_eq!(store.project(&one.id).unwrap().path, one.path, "failed relinks keep the stored path");
        assert_eq!(store.project(&two.id).unwrap().path, two.path);
        // A file is not a folder.
        std::fs::write(root.join("file.txt"), "x").unwrap();
        assert!(store.relink_project(&one.id, &root.join("file.txt")).is_err());
        // Chat folders are PandaCode-managed and never relinked; the stored path is
        // inserted directly because add_project would refuse the missing folder.
        let chat_folder = crate::chats::root().join("chat-re1inktest");
        store.db.execute("INSERT INTO projects(id,name,path) VALUES ('chat-proj','Chat',?1)",
            params![chat_folder.to_string_lossy().to_string()]).unwrap();
        assert!(store.relink_project("chat-proj", &root.join("one")).is_err());
        // A project cannot be relinked into the chats root either.
        assert!(store.relink_project(&one.id, &crate::chats::root().join("chat-new")).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_draft_open_during_a_reorder_stays_unranked_and_publishes_to_the_top() {
        let (store, first) = empty_session();
        let second = store.create_session(&first.project_id, "claude", "sonnet", "auto").unwrap();
        let draft = store.mark_draft(&store.create_session(&first.project_id, "codex", "gpt-5", "auto").unwrap().id).unwrap();
        // The draft is invisible, so a reorder must not rank it (it would then skip the publish rank).
        store.reorder_sessions(&[second.id.clone(), first.id.clone()]).unwrap();
        assert_eq!(store.session(&draft.id).unwrap().sidebar_order, None);
        assert_eq!(store.session(&second.id).unwrap().sidebar_order, Some(0));
        store.message(&draft.id, "user", "Now publish").unwrap();
        assert_eq!(store.session(&draft.id).unwrap().sidebar_order, Some(0));
        let ids = store.sessions().unwrap().into_iter().map(|task| task.id).collect::<Vec<_>>();
        assert_eq!(ids, vec![draft.id.clone(), second.id.clone(), first.id.clone()]);
    }

    #[test]
    fn resume_links_harness_sessions_and_usage_links_include_the_current_id() {
        let (store, session) = empty_session();
        assert!(store.usage_links(&session.id).unwrap().is_empty(), "a fresh task has no harness sessions");
        store.resume(&session.id, "alpha").unwrap();
        store.resume(&session.id, "beta").unwrap();
        assert_eq!(store.usage_links(&session.id).unwrap(), vec!["alpha", "beta"]);
        // A task whose id arrived outside the run loop still reports through its links.
        store
            .db
            .execute("INSERT INTO sessions(id,project_id,title,provider,model,mode,status,created_at,updated_at) VALUES ('imported',?1,'Imported','claude','sonnet','auto',0,0,0)", [&session.project_id])
            .unwrap();
        store.resume("imported", "gamma").unwrap();
        assert_eq!(store.usage_links("imported").unwrap(), vec!["gamma"]);
        // Ids written without resume() (imports, forks) still count through the current resume id.
        store
            .db
            .execute("INSERT INTO sessions(id,project_id,title,provider,model,mode,status,created_at,updated_at,resume_id) VALUES ('forked',?1,'Forked','codex','gpt-5','auto',0,0,0,'direct-id')", [&session.project_id])
            .unwrap();
        assert_eq!(store.usage_links("forked").unwrap(), vec!["direct-id"]);
    }

    #[test]
    fn new_task_drafts_stay_hidden_until_their_first_prompt() {
        let (store, listed) = empty_session();
        let draft = store.create_session(&listed.project_id, "codex", "gpt-5", "auto").unwrap();
        let draft = store.mark_draft(&draft.id).unwrap();
        assert!(draft.draft);
        let ids = |store: &Store| store.sessions().unwrap().into_iter().map(|task| task.id).collect::<Vec<_>>();
        assert_eq!(ids(&store), vec![listed.id.clone()]);
        assert!(store.session(&draft.id).unwrap().draft, "the open draft still loads by id");
        assert!(store.is_empty_draft(&draft.id).unwrap());
        // A reply or tool output alone does not publish it; the first prompt does.
        store.message(&draft.id, "assistant", "hello").unwrap();
        assert!(store.session(&draft.id).unwrap().draft);
        store.message(&draft.id, "user", "   ").unwrap();
        assert!(store.session(&draft.id).unwrap().draft);
        store.message(&draft.id, "user", "Build the thing").unwrap();
        let published = store.session(&draft.id).unwrap();
        assert!(!published.draft);
        assert!(published.created_at >= draft.created_at);
        assert!(!store.is_empty_draft(&draft.id).unwrap());
        assert_eq!(ids(&store).len(), 2);
        // Marking a task that already has history is refused.
        assert!(!store.mark_draft(&draft.id).unwrap().draft);
    }

    #[test]
    fn usage_limits_record_resets_schedule_resumes_and_clear_on_new_work() {
        let (store, task) = empty_session();
        store.set_limited(&task.id, Some(1_791_013_800_000)).unwrap();
        let limited = store.session(&task.id).unwrap();
        assert!(limited.limited_at.is_some());
        assert_eq!(limited.limited_until, Some(1_791_013_800_000));
        assert!(store.set_resume_at_reset(&task.id, true).unwrap().resume_at_reset);
        assert!(!store.set_resume_at_reset(&task.id, false).unwrap().resume_at_reset);
        store.set_resume_at_reset(&task.id, true).unwrap();
        // Replies do not clear a limit; a new prompt is new work and does.
        store.message(&task.id, "assistant", "partial reply").unwrap();
        assert!(store.session(&task.id).unwrap().limited_at.is_some());
        store.message(&task.id, "user", "Continue").unwrap();
        let cleared = store.session(&task.id).unwrap();
        assert_eq!((cleared.limited_at, cleared.limited_until, cleared.resume_at_reset), (None, None, false));
        // An unknown reset cannot be scheduled, and absurd times are dropped.
        store.set_limited(&task.id, None).unwrap();
        assert!(store.set_resume_at_reset(&task.id, true).is_err());
        store.set_limited(&task.id, Some(i64::MAX)).unwrap();
        assert_eq!(store.session(&task.id).unwrap().limited_until, None);
        store.clear_limited(&task.id).unwrap();
        assert!(store.session(&task.id).unwrap().limited_at.is_none());
        assert!(store.set_resume_at_reset(&task.id, true).is_err(), "only a limited task can resume at reset");
    }

    #[test]
    fn task_search_matches_titles_and_messages_within_the_project() {
        let (store, task) = empty_session();
        store.update(&task.id, Some("Fix the login redirect".into()), None, None, None).unwrap();
        let other = store.create_session(&task.project_id, "codex", "gpt-5", "full").unwrap();
        store.message(&other.id, "user", "Please make the billing page load 100% faster").unwrap();
        store.message(&other.id, "assistant", "I will profile the billing page first.").unwrap();
        let folder = std::env::temp_dir().join(format!("pandacode-search-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&folder).unwrap();
        let elsewhere = store.add_project(&folder).unwrap();
        assert_ne!(elsewhere.id, task.project_id);
        let foreign = store.create_session(&elsewhere.id, "codex", "gpt-5", "full").unwrap();
        store.message(&foreign.id, "user", "billing secrets").unwrap();
        let ids = |query: &str| store.search_tasks(&task.project_id, query, 20).unwrap().into_iter().map(|row| row["taskId"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
        assert_eq!(ids("LOGIN"), vec![task.id.clone()]);
        let billing = store.search_tasks(&task.project_id, "billing", 20).unwrap();
        assert_eq!(billing.len(), 1, "other projects stay out of the results");
        assert!(billing[0]["excerpt"].as_str().unwrap().contains("billing page"));
        // LIKE wildcards are literal.
        assert_eq!(ids("100%"), vec![other.id.clone()]);
        assert!(ids("10_%").is_empty());
        assert!(store.search_tasks(&task.project_id, "  ", 20).is_err());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn startup_discards_only_empty_drafts() {
        let (store, board_like) = empty_session();
        let empty = store.create_session(&board_like.project_id, "codex", "gpt-5", "auto").unwrap();
        store.mark_draft(&empty.id).unwrap();
        let replied = store.create_session(&board_like.project_id, "codex", "gpt-5", "auto").unwrap();
        store.mark_draft(&replied.id).unwrap();
        store.message(&replied.id, "assistant", "partial").unwrap();
        assert_eq!(store.discard_empty_drafts().unwrap(), 1);
        assert!(store.session(&empty.id).is_err());
        assert!(store.session(&replied.id).is_ok(), "a draft with saved history is kept");
        assert!(store.session(&board_like.id).is_ok(), "empty non-draft tasks, such as board tasks, are kept");
    }

    #[test]
    fn the_background_startup_sweep_keeps_drafts_made_since_it_began() {
        let (store, task) = empty_session();
        let old = store.create_session(&task.project_id, "claude", "sonnet", "auto").unwrap();
        store.mark_draft(&old.id).unwrap();
        store.db.execute("UPDATE sessions SET created_at=1 WHERE id=?1", [&old.id]).unwrap();
        let fresh = store.create_session(&task.project_id, "claude", "sonnet", "auto").unwrap();
        store.mark_draft(&fresh.id).unwrap();
        assert_eq!(store.discard_empty_drafts_before(2).unwrap(), 1);
        assert!(store.session(&old.id).is_err(), "left by the last launch");
        assert!(store.session(&fresh.id).is_ok(), "made by the window after startup");
    }

    #[test]
    fn prompt_activity_counts_user_prompts_per_hour_and_agent() {
        let (store, task) = empty_session();
        store.message(&task.id, "user", "first").unwrap();
        store.message(&task.id, "assistant", "reply").unwrap();
        store.message(&task.id, "user", "second").unwrap();
        let activity = store.prompt_activity(0).unwrap();
        assert_eq!(activity, vec![(now() / 3_600_000, "claude".to_string(), 2)]);
        assert!(store.prompt_activity(now() + 3_600_000).unwrap().is_empty());
    }

    #[test]
    fn sidebar_metadata_has_unpinned_unordered_defaults() {
        let (store, task) = empty_session();
        let saved = serde_json::to_value(store.session(&task.id).unwrap()).unwrap();
        assert_eq!(saved["pinned"], false);
        assert_eq!(saved["sidebarOrder"], serde_json::Value::Null);
    }

    #[test]
    fn board_tasks_are_pending_without_starting_a_conversation() {
        let (store, source) = empty_session();
        let task = store
            .create_board_task(
                &source.project_id,
                "codex",
                "gpt-5",
                "plan",
                "  Build game  ",
                "  Add a board and timer.  ",
            )
            .unwrap();
        assert_eq!(task.title, "Build game");
        assert_eq!(task.task_description, "Add a board and timer.");
        assert_eq!(task.task_stage, "pending");
        assert_eq!(task.status, "idle");
        assert_eq!(task.mode, "plan");
        assert!(task.completed_at.is_none());
        assert!(store.messages(&task.id, None).unwrap().is_empty());
        let edited = store
            .update_task_details(&task.id, "Add leaderboard", "Rank the scores")
            .unwrap();
        assert_eq!(edited.task_description, "Rank the scores");
        assert!(store.messages(&task.id, None).unwrap().is_empty());
        let count = store.sessions().unwrap().len();
        for (provider, title, details) in [
            ("bad", "Valid", ""),
            ("codex", "  ", ""),
            ("codex", "Valid", &"x".repeat(crate::MESSAGE_LIMIT + 1)),
        ] {
            assert!(store
                .create_board_task(
                    &source.project_id,
                    provider,
                    "default",
                    "ask",
                    title,
                    details
                )
                .is_err());
        }
        assert_eq!(store.sessions().unwrap().len(), count);
        assert_eq!(serde_json::to_value(task).unwrap()["taskStage"], "pending");
    }

    #[test]
    fn task_lists_bound_description_previews_without_truncating_details_or_start_prompts() {
        let (store, source) = empty_session();
        let description = "λ".repeat(8_000);
        let task = store
            .create_board_task(
                &source.project_id,
                "codex",
                "default",
                "ask",
                "Long specification",
                &description,
            )
            .unwrap();
        let preview = store
            .sessions()
            .unwrap()
            .into_iter()
            .find(|item| item.id == task.id)
            .unwrap();
        assert_eq!(preview.task_description.chars().count(), 512);
        assert_eq!(
            store.session(&task.id).unwrap().task_description,
            description
        );
        // Start reads the full task through session(), independently of the
        // shortened board metadata returned to the frontend.
        let prompt = store.session(&task.id).unwrap().task_description;
        store.begin_task_turn(&task.id, &prompt).unwrap();
        assert_eq!(
            store.messages(&task.id, None).unwrap()[0].content,
            description
        );
    }

    #[test]
    fn dismiss_error_messages_deletes_only_this_sessions_error_rows() {
        let (store, task) = empty_session();
        let other = store
            .create_session(&task.project_id, "claude", "sonnet", "auto")
            .unwrap();
        for (sid, role) in [(&task.id, "error"), (&task.id, "error"), (&task.id, "user"), (&task.id, "assistant"), (&task.id, "tool"), (&other.id, "error")] {
            store.message(sid, role, "x").unwrap();
        }
        let rows = |sid: &str| store.messages(sid, None).unwrap();
        let mine = rows(&task.id);
        let id = |role: &str, n: usize| mine.iter().filter(|m| m.role == role).nth(n).unwrap().id;
        let (e1, e2, user, assistant, tool) = (id("error", 0), id("error", 1), id("user", 0), id("assistant", 0), id("tool", 0));
        let foreign = rows(&other.id)[0].id;
        assert_eq!(store.dismiss_error_messages(&task.id, &[user, assistant, tool, foreign, 9_999]).unwrap(), 0);
        assert_eq!(rows(&task.id).len(), 5);
        assert_eq!(store.dismiss_error_messages(&task.id, &[e1]).unwrap(), 1);
        assert_eq!(store.dismiss_error_messages(&task.id, &[e1, e2]).unwrap(), 1);
        let left: Vec<_> = rows(&task.id).iter().map(|m| m.role.clone()).collect();
        assert_eq!(left, ["user", "assistant", "tool"]);
        assert_eq!(rows(&other.id).len(), 1);
    }

    #[test]
    fn dismiss_error_insert_message_returns_the_row_id() {
        let (store, task) = empty_session();
        let first = store.insert_message(&task.id, "error", "boom").unwrap();
        let second = store.insert_message(&task.id, "error", "boom").unwrap();
        assert!(second > first);
        let ids: Vec<i64> = store.messages(&task.id, None).unwrap().iter().map(|m| m.id).collect();
        assert_eq!(ids, [first, second]);
        assert_eq!(store.dismiss_error_messages(&task.id, &[first]).unwrap(), 1);
        let left: Vec<i64> = store.messages(&task.id, None).unwrap().iter().map(|m| m.id).collect();
        assert_eq!(left, [second]);
    }

    #[test]
    fn dismiss_error_messages_handles_empty_and_oversized_lists() {
        let (store, task) = empty_session();
        store.message(&task.id, "error", "x").unwrap();
        assert_eq!(store.dismiss_error_messages(&task.id, &[]).unwrap(), 0);
        let too_many: Vec<i64> = (0..=MAX_DISMISS_ERROR_IDS as i64).collect();
        assert!(store.dismiss_error_messages(&task.id, &too_many).is_err());
        assert_eq!(store.messages(&task.id, None).unwrap().len(), 1);
    }

    #[test]
    fn dismiss_error_messages_never_deletes_a_mirrored_copy() {
        // A mirror's rows are copies of another computer's; the backfill could copy a deleted one back.
        let (store, task) = empty_session();
        let id = store.insert_message(&task.id, "error", "boom").unwrap();
        store.db.execute("UPDATE sessions SET remote_device='dev',remote_session='host-task' WHERE id=?1", [&task.id]).unwrap();
        assert_eq!(store.dismiss_error_messages(&task.id, &[id]).unwrap(), 0);
        assert_eq!(store.messages(&task.id, None).unwrap().len(), 1);
    }

    #[test]
    fn starting_a_task_claims_running_and_message_atomically() {
        let (store, task) = empty_session();
        store.db.execute_batch("CREATE TRIGGER reject_prompt BEFORE INSERT ON messages WHEN NEW.role='user' BEGIN SELECT RAISE(ABORT,'injected storage failure'); END;").unwrap();
        assert!(store.begin_task_turn(&task.id, "Build a game").is_err());
        let unchanged = store.session(&task.id).unwrap();
        assert_eq!(unchanged.task_stage, "pending");
        assert_eq!(unchanged.status, "idle");
        assert_eq!(unchanged.title, "New conversation");
        store
            .db
            .execute_batch("DROP TRIGGER reject_prompt;")
            .unwrap();
        let message_id = store.begin_task_turn(&task.id, "Build a game").unwrap();
        let running = store.session(&task.id).unwrap();
        assert_eq!(running.task_stage, "in_progress");
        assert_eq!(running.status, "running");
        assert_eq!(running.title, "Build a game");
        assert_eq!(store.messages(&task.id, None).unwrap()[0].id, message_id);
        assert!(store.begin_task_turn(&task.id, "Duplicate").is_err());
        assert_eq!(store.messages(&task.id, None).unwrap().len(), 1);
        for status in ["running", "waiting"] {
            store.status(&task.id, status).unwrap();
            for stage in ["pending", "review", "completed"] {
                assert!(store.set_task_stage(&task.id, stage).is_err());
            }
            assert!(store
                .update_task_details(&task.id, "Changed", "Changed")
                .is_err());
        }
    }

    #[test]
    fn successful_runs_go_to_review_but_errors_and_stops_stay_in_progress() {
        let (store, task) = empty_session();
        store.begin_task_turn(&task.id, "Build a game").unwrap();
        store.finish_task_turn(&task.id, false, false).unwrap();
        let failed = store.session(&task.id).unwrap();
        assert_eq!(failed.status, "error");
        assert_eq!(failed.task_stage, "in_progress");
        store.begin_task_turn(&task.id, "Retry").unwrap();
        // Providers intentionally return Ok after a graceful user cancellation.
        store.finish_task_turn(&task.id, true, true).unwrap();
        let stopped = store.session(&task.id).unwrap();
        assert_eq!(stopped.status, "interrupted");
        assert_eq!(stopped.task_stage, "in_progress");
        // Completing a stopped run can be undone back to work in progress.
        store.set_task_stage(&task.id, "completed").unwrap();
        let undone = store.set_task_stage(&task.id, "in_progress").unwrap();
        assert_eq!(undone.task_stage, "in_progress");
        assert!(undone.completed_at.is_none());
        store.begin_task_turn(&task.id, "Finish").unwrap();
        store.finish_task_turn(&task.id, true, false).unwrap();
        let review = store.session(&task.id).unwrap();
        // Undoing a completion puts a stopped run back in progress; nothing else may.
        assert!(store.set_task_stage(&task.id, "in_progress").is_err());
        assert_eq!(review.status, "idle");
        assert_eq!(review.task_stage, "review");
        assert!(review.completed_at.is_none());
        let completed = store.set_task_stage(&task.id, "completed").unwrap();
        assert!(completed.completed_at.is_some());
        assert!(store
            .begin_task_turn(&task.id, "Cannot run completed")
            .is_err());
        assert_eq!(
            store
                .set_task_stage(&task.id, "completed")
                .unwrap()
                .completed_at,
            completed.completed_at
        );
        assert!(store.set_task_stage(&task.id, "in_progress").is_err());
        assert!(store.set_task_stage(&task.id, "unknown").is_err());
        let reopened = store.set_task_stage(&task.id, "review").unwrap();
        assert!(reopened.completed_at.is_none());
        store.begin_task_turn(&task.id, "More feedback").unwrap();
        store.finish_task_turn(&task.id, true, false).unwrap();
        store
            .update(&task.id, None, Some(true), None, None)
            .unwrap();
        assert!(store
            .begin_task_turn(&task.id, "Cannot run archived")
            .is_err());
        assert!(store.set_task_stage(&task.id, "pending").is_err());
    }

    #[test]
    fn settle_archived_completes_archived_tasks_only() {
        let (store, review) = empty_session();
        let done = store.create_session(&review.project_id, "codex", "default", "ask").unwrap();
        let live = store.create_session(&review.project_id, "codex", "default", "ask").unwrap();
        store.set_task_stage(&done.id, "completed").unwrap();
        store
            .db
            .execute("UPDATE sessions SET archived=1,completed_at=5 WHERE id=?1", [&done.id])
            .unwrap();
        store
            .db
            .execute("UPDATE sessions SET archived=1,task_stage='review',updated_at=9,completed_at=NULL WHERE id=?1", [&review.id])
            .unwrap();
        assert_eq!(store.settle_archived().unwrap(), 2);
        let done = store.session(&done.id).unwrap();
        assert!(!done.archived);
        assert_eq!(done.completed_at, Some(5));
        let review = store.session(&review.id).unwrap();
        assert!(!review.archived);
        assert_eq!(review.task_stage, "completed");
        assert_eq!(review.completed_at, Some(9));
        assert_eq!(review.updated_at, 9);
        assert!(!store.session(&live.id).unwrap().archived);
        assert_eq!(store.settle_archived().unwrap(), 0);
    }

    fn saved_status(store: &Store, sid: &str) -> Option<Option<String>> {
        store.db.query_row("SELECT status FROM architect_team_status WHERE session_id=?1", [sid], |row| row.get(0)).optional().unwrap()
    }

    #[test]
    fn team_status_reads_the_side_table_without_parsing_the_snapshot() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let plan: Vec<String> = store.db.prepare(&format!("EXPLAIN QUERY PLAN {TEAM_STATUS_SAVED}")).unwrap()
            .query_map(["t"], |row| row.get::<_, String>(3)).unwrap().map(|row| row.unwrap()).collect();
        assert_eq!(plan, ["SEARCH architect_team_status USING INDEX sqlite_autoindex_architect_team_status_1 (session_id=?)"]);
        store.db.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
        store.save_team("t", r#"{"status":"running"}"#, "running").unwrap();
        assert_eq!(saved_status(&store, "t"), Some(Some("running".into())));
        assert_eq!(store.team_status("t").as_deref(), Some("running"));
        // The entry, not the row, answers: a status the row does not hold proves it.
        store.db.execute("UPDATE architect_team_status SET status='waiting' WHERE session_id='t'", []).unwrap();
        assert_eq!(store.team_status("t").as_deref(), Some("waiting"));
        // Any other write to the snapshot marks the entry stale, and reading parses & repairs it by PK.
        store.db.execute("UPDATE architect_teams SET content='{\"status\":\"completed\"}' WHERE session_id='t'", []).unwrap();
        assert_eq!(saved_status(&store, "t"), Some(Some(TEAM_STATUS_STALE.into())));
        assert_eq!(store.team_status("t").as_deref(), Some("completed"));
        assert_eq!(saved_status(&store, "t"), Some(Some("completed".into())));
        store.db.execute("INSERT INTO architect_teams(session_id,content) VALUES('bad','{broken')", []).unwrap();
        assert_eq!(saved_status(&store, "bad"), Some(Some(TEAM_STATUS_STALE.into())));
        assert_eq!(store.team_status("bad"), None);
        assert_eq!(saved_status(&store, "bad"), Some(None));
        assert_eq!(store.team_status("none"), None);
        store.save_team("t", r#"{"status":"paused"}"#, "paused").unwrap();
        store.db.execute("DELETE FROM architect_teams WHERE session_id='t'", []).unwrap();
        assert_eq!(saved_status(&store, "t"), None, "a deleted team leaves no entry");
        assert_eq!(store.team_status("t"), None);
        assert!(store.db.query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0)).unwrap() == "ok");
    }

    #[test]
    fn a_team_save_makes_sqlite_parse_no_json() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        // Indexes, triggers and the tables themselves are the only work SQLite adds to a save.
        let parsing: Vec<String> = store.db.prepare("SELECT name FROM sqlite_schema WHERE tbl_name IN ('architect_teams','architect_team_status') AND sql LIKE '%json%'").unwrap()
            .query_map([], |row| row.get(0)).unwrap().map(|row| row.unwrap()).collect();
        assert!(parsing.is_empty(), "{parsing:?}");
        assert!(!TEAM_SAVE.contains("json") && !TEAM_STATUS_SAVE.contains("json"));
        let indexed: bool = store.db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='architect_teams_status')", [], |row| row.get(0)).unwrap();
        assert!(!indexed, "the old status index is gone");
    }

    #[test]
    fn a_team_save_writes_the_snapshot_and_status_together() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        store.db.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
        store.save_team("t", r#"{"status":"running"}"#, "running").unwrap();
        store.db.execute_batch("CREATE TEMP TRIGGER reject_status BEFORE INSERT ON main.architect_team_status BEGIN SELECT RAISE(ABORT,'status write failed'); END;").unwrap();
        assert!(store.save_team("t", r#"{"status":"completed"}"#, "completed").unwrap_err().contains("status write failed"));
        let content: String = store.db.query_row("SELECT content FROM architect_teams WHERE session_id='t'", [], |row| row.get(0)).unwrap();
        assert_eq!(content, r#"{"status":"running"}"#, "the snapshot rolled back with its status");
        assert_eq!(saved_status(&store, "t"), Some(Some("running".into())));
        store.db.execute_batch("DROP TRIGGER temp.reject_status;
            CREATE TEMP TRIGGER reject_team BEFORE UPDATE ON main.architect_teams BEGIN SELECT RAISE(ABORT,'team write failed'); END;").unwrap();
        assert!(store.save_team("t", r#"{"status":"completed"}"#, "completed").is_err());
        assert_eq!(store.team_status("t").as_deref(), Some("running"));
        // Inside a caller's transaction the savepoint nests and commits with it.
        store.db.execute_batch("DROP TRIGGER temp.reject_team; BEGIN").unwrap();
        store.save_team("t", r#"{"status":"waiting"}"#, "waiting").unwrap();
        store.db.execute_batch("ROLLBACK").unwrap();
        assert_eq!(store.team_status("t").as_deref(), Some("running"));
        assert_eq!(saved_status(&store, "t"), Some(Some("running".into())));
    }

    #[test]
    fn team_status_survives_older_builds_and_never_bumps_the_schema() {
        let directory = std::env::temp_dir().join(format!("pandacode-team-status-{}", id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("store.sqlite");
        {
            let store = Store::open(&path).unwrap();
            store.db.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
            store.save_team("t", r#"{"status":"running"}"#, "running").unwrap();
            store.save_team("u", r#"{"status":"completed"}"#, "completed").unwrap();
        }
        {
            // 0.3.129 after a rollback: it knows nothing of the table, but the triggers are in the
            // schema, so its write marks the entry stale without parsing JSON.
            let db = Connection::open(&path).unwrap();
            db.execute("UPDATE architect_teams SET content='{\"status\":\"paused\"}' WHERE session_id='t'", []).unwrap();
            assert_eq!(
                db.query_row("SELECT status FROM architect_team_status WHERE session_id='t'", [], |row| row.get::<_, String>(0)).unwrap(),
                TEAM_STATUS_STALE,
            );
        }
        let read_only = Store::open_read_only(&path).unwrap();
        assert_eq!(read_only.team_status("t").as_deref(), Some("paused"), "parses the row for a stale entry on a read-only store");
        drop(read_only);
        {
            // Also verify seamless upgrade of legacy DELETE-based triggers without bumping SCHEMA_VERSION.
            let db = Connection::open(&path).unwrap();
            db.execute_batch(
                "DROP TRIGGER architect_team_status_insert;
                 DROP TRIGGER architect_team_status_update;
                 CREATE TRIGGER architect_team_status_insert AFTER INSERT ON architect_teams
                   BEGIN DELETE FROM architect_team_status WHERE session_id=NEW.session_id; END;
                 CREATE TRIGGER architect_team_status_update AFTER UPDATE ON architect_teams
                   BEGIN DELETE FROM architect_team_status WHERE session_id IN (OLD.session_id,NEW.session_id); END;",
            ).unwrap();
        }
        {
            let upgraded = Store::open(&path).unwrap();
            let trigger_sql: String = upgraded.db.query_row(
                "SELECT sql FROM sqlite_schema WHERE type='trigger' AND name='architect_team_status_update'",
                [],
                |row| row.get(0),
            ).unwrap();
            assert!(trigger_sql.contains("'__stale__'"), "legacy DELETE trigger must upgrade to __stale__: {trigger_sql}");
            assert_eq!(saved_status(&upgraded, "t"), Some(Some("paused".into())));
        }
        {
            // A database whose triggers went missing (an unreleased build of this branch, or a
            // migration that rebuilt the table) holds stale entries; the old index is still there.
            let db = Connection::open(&path).unwrap();
            db.execute_batch("PRAGMA foreign_keys=OFF; DROP TRIGGER architect_team_status_update;
                UPDATE architect_teams SET content='{\"status\":\"ready\"}' WHERE session_id='u';
                INSERT OR REPLACE INTO architect_team_status(session_id,status) VALUES('t','running');
                CREATE INDEX architect_teams_status ON architect_teams(session_id,(CASE WHEN json_valid(content) THEN json_extract(content,'$.status') END));").unwrap();
        }
        let store = Store::open(&path).unwrap();
        let version: i64 = store.db.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        assert_eq!(saved_status(&store, "t"), Some(Some("paused".into())), "rebuilt from the snapshot");
        assert_eq!(saved_status(&store, "u"), Some(Some("ready".into())));
        assert_eq!(store.team_status("u").as_deref(), Some("ready"));
        let schema: (i64, i64) = store.db.query_row("SELECT (SELECT COUNT(*) FROM sqlite_schema WHERE type='trigger' AND name LIKE 'architect_team_status_%'),
            (SELECT COUNT(*) FROM sqlite_schema WHERE name='architect_teams_status')", [], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
        assert_eq!(schema, (3, 0));
        drop(store);
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn a_restart_refreshes_the_status_of_interrupted_teams() {
        let directory = std::env::temp_dir().join(format!("pandacode-team-restart-{}", id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("store.sqlite");
        {
            let store = Store::open(&path).unwrap();
            store.db.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
            store.save_team("t", r#"{"status":"running","workers":[]}"#, "running").unwrap();
        }
        let store = Store::open(&path).unwrap();
        assert_eq!(saved_status(&store, "t"), Some(Some("interrupted".into())));
        assert_eq!(store.team_status("t").as_deref(), Some("interrupted"));
        drop(store);
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn launch_recovery_picks_teams_from_the_side_table() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let plan: Vec<String> = store.db.prepare(&format!("EXPLAIN QUERY PLAN {TEAM_RECOVERY}")).unwrap()
            .query_map([], |row| row.get::<_, String>(3)).unwrap().map(|row| row.unwrap()).collect();
        assert!(plan.iter().any(|step| step.starts_with("SEARCH architect_teams USING INDEX sqlite_autoindex_architect_teams_1")), "{plan:?}");
        assert!(!plan.iter().any(|step| step.starts_with("SCAN architect_teams")), "{plan:?}");
        drop(store);

        const RUNNING: &str = r#"{"status":"running","legacyPromptThroughId":0,"generation":1,"workers":[{"status":"waiting"},{"status":"done"}]}"#;
        const WAITING: &str = r#"{"status":"waiting","legacyPromptThroughId":0,"workers":[]}"#;
        const IDLE: &str = r#"{"status":"idle","legacyPromptThroughId":0,"workers":[{"status":"running"}]}"#;
        const PAUSED: &str = r#"{"status":"paused","legacyPromptThroughId":0}"#;
        let team = |db: &Connection, sid: &str| -> String {
            db.query_row("SELECT content FROM architect_teams WHERE session_id=?1", [sid], |row| row.get(0)).unwrap()
        };
        let assert_recovered = |store: &Store| {
            for (sid, workers) in [("run", r#"["stopped","done"]"#), ("wait", "[]")] {
                let (status, error, workers_now): (String, String, String) = store.db.query_row(
                    "SELECT json_extract(content,'$.status'),json_extract(content,'$.error'),
                        (SELECT json_group_array(json_extract(value,'$.status')) FROM json_each(content,'$.workers'))
                     FROM architect_teams WHERE session_id=?1", [sid], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).unwrap();
                assert_eq!((status.as_str(), workers_now.as_str()), ("interrupted", workers), "{sid}");
                assert!(error.contains("PandaCode restarted"));
                assert_eq!(saved_status(store, sid), Some(Some("interrupted".into())));
            }
            assert_eq!(team(&store.db, "idle"), IDLE, "an idle team is left byte for byte");
            assert_eq!(saved_status(store, "idle"), Some(Some("idle".into())));
            assert_eq!(team(&store.db, "stale"), PAUSED);
        };
        // Each case starts from a database whose snapshots say run, wait and idle, then reopens.
        let cases: [(&str, &str); 4] = [
            ("entries", ""),
            ("table missing", "DROP TABLE architect_team_status;"),
            ("written without entries", "DELETE FROM architect_team_status;"),
            // Triggers missing: entries may be stale both ways, so they are rebuilt first.
            ("stale", "DROP TRIGGER architect_team_status_update;
                UPDATE architect_team_status SET status='idle' WHERE session_id='run';
                UPDATE architect_team_status SET status='running' WHERE session_id IN ('idle','stale');"),
        ];
        for (case, damage) in cases {
            let directory = std::env::temp_dir().join(format!("pandacode-team-recovery-{}", id()));
            std::fs::create_dir_all(&directory).unwrap();
            let path = directory.join("store.sqlite");
            {
                let store = Store::open(&path).unwrap();
                store.db.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
                for (sid, content, status) in [("run", RUNNING, "running"), ("wait", WAITING, "waiting"), ("idle", IDLE, "idle"), ("stale", PAUSED, "paused")] {
                    store.save_team(sid, content, status).unwrap();
                }
                store.db.execute_batch(damage).unwrap();
            }
            let store = Store::open(&path).unwrap();
            assert_recovered(&store);
            let triggers: i64 = store.db.query_row("SELECT COUNT(*) FROM sqlite_schema WHERE type='trigger' AND name LIKE 'architect_team_status_%'", [], |row| row.get(0)).unwrap();
            assert_eq!(triggers, 3, "{case}");
            drop(store);
            // A second open finds nothing left to recover and changes nothing.
            let before: Vec<String> = ["run", "wait", "idle"].iter().map(|sid| team(&Connection::open(&path).unwrap(), sid)).collect();
            let store = Store::open(&path).unwrap();
            let after: Vec<String> = ["run", "wait", "idle"].iter().map(|sid| team(&store.db, sid)).collect();
            assert_eq!(before, after, "{case}");
            drop(store);
            let _ = std::fs::remove_dir_all(directory);
        }
    }

    #[test]
    fn a_corrupt_team_row_never_stops_the_store_opening() {
        let directory = std::env::temp_dir().join(format!("pandacode-corrupt-team-{}", id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("store.sqlite");
        drop(Store::open(&path).unwrap());
        {
            let db = Connection::open(&path).unwrap();
            db.execute_batch("PRAGMA foreign_keys=OFF;
                INSERT INTO architect_teams(session_id,content) VALUES('not-json','{broken'),('bad-worker','{\"status\":\"running\",\"workers\":[\"x\",{\"status\":\"running\"}]}');").unwrap();
        }
        drop(Store::open(&path).unwrap());
        let db = Connection::open(&path).unwrap();
        let broken: String = db.query_row("SELECT content FROM architect_teams WHERE session_id='not-json'", [], |row| row.get(0)).unwrap();
        assert_eq!(broken, "{broken");
        let worker: String = db.query_row("SELECT json_extract(content,'$.workers[0].status') FROM architect_teams WHERE session_id='bad-worker'", [], |row| row.get(0)).unwrap();
        assert_eq!(worker, "stopped");
        let entries: Vec<(String, Option<String>)> = db.prepare("SELECT session_id,status FROM architect_team_status WHERE session_id IN ('not-json','bad-worker') ORDER BY session_id").unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?))).unwrap().map(|row| row.unwrap()).collect();
        assert_eq!(entries, [("bad-worker".into(), Some("interrupted".into())), ("not-json".into(), None)]);
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn board_migration_backfills_history_recovers_runs_and_archives_after_reopen() {
        let directory = std::env::temp_dir().join(format!("pandacode-board-{}", id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("store.sqlite");
        let (empty, answered, running, failed);
        {
            let store = Store::open(&path).unwrap();
            let project = store.add_project(&directory).unwrap();
            let create = || {
                store
                    .create_session(&project.id, "claude", "sonnet", "ask")
                    .unwrap()
            };
            empty = create().id;
            answered = create().id;
            running = create().id;
            failed = create().id;
            store
                .message(&answered, "user", "Original requirements")
                .unwrap();
            store.message(&answered, "assistant", "Done").unwrap();
            store.resume(&answered, "keep-resume").unwrap();
            store.status(&running, "waiting").unwrap();
            store.status(&failed, "error").unwrap();
            store
                .db
                .execute_batch(
                    "ALTER TABLE sessions DROP COLUMN goal_state; ALTER TABLE sessions DROP COLUMN codex_settings; DROP TABLE subagents; DROP INDEX sessions_completed_archive;
                ALTER TABLE sessions DROP COLUMN task_stage;
                ALTER TABLE sessions DROP COLUMN task_description;
                ALTER TABLE sessions DROP COLUMN completed_at;
                PRAGMA user_version=7;",
                )
                .unwrap();
        }
        {
            let store = Store::open(&path).unwrap();
            assert_eq!(store.session(&empty).unwrap().task_stage, "pending");
            let migrated = store.session(&answered).unwrap();
            assert_eq!(migrated.task_stage, "review");
            assert_eq!(migrated.task_description, "Original requirements");
            assert_eq!(migrated.resume_id.as_deref(), Some("keep-resume"));
            assert_eq!(store.messages(&answered, None).unwrap().len(), 2);
            let interrupted = store.session(&running).unwrap();
            assert_eq!(interrupted.status, "interrupted");
            assert_eq!(interrupted.task_stage, "in_progress");
            assert_eq!(store.session(&failed).unwrap().task_stage, "in_progress");
            store.set_task_stage(&answered, "completed").unwrap();
            store
                .db
                .execute(
                    "UPDATE sessions SET completed_at=?2 WHERE id=?1",
                    params![answered, now() - 8 * 24 * 60 * 60 * 1000],
                )
                .unwrap();
        }
        {
            let store = Store::open(&path).unwrap();
            let archived = store.session(&answered).unwrap();
            assert!(!archived.archived);
            assert_eq!(archived.task_stage, "completed");
            assert_eq!(archived.task_description, "Original requirements");
            assert_eq!(store.messages(&answered, None).unwrap().len(), 2);
            assert!(!store.session(&empty).unwrap().archived);
        }
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn context_usage_accepts_only_bounded_current_usage_metadata() {
        use serde_json::json;
        assert_eq!(
            ContextUsage::from_value(&json!({"usedTokens": 64_000, "contextWindow": 200_000})),
            Some(ContextUsage {
                used_tokens: 64_000,
                context_window: Some(200_000)
            })
        );
        assert_eq!(
            ContextUsage::from_value(&json!({"usedTokens": 0, "contextWindow": null})),
            Some(ContextUsage {
                used_tokens: 0,
                context_window: None
            })
        );
        assert!(ContextUsage::from_value(&json!({"usedTokens": 100})).is_some());
        for invalid in [
            json!({"totalTokens": 100}),
            json!({"usedTokens": -1}),
            json!({"usedTokens": 1.5}),
            json!({"usedTokens": "100"}),
            json!({"usedTokens": 1_000_000_001u64}),
            json!({"usedTokens": 100, "contextWindow": 0}),
            json!({"usedTokens": 100, "contextWindow": -1}),
            json!({"usedTokens": 100, "contextWindow": 1_000_000_001u64}),
            json!({"usedTokens": 100, "contextWindow": "200000"}),
        ] {
            assert!(ContextUsage::from_value(&invalid).is_none(), "{invalid}");
        }
        // Even externally corrupted signed values must never become enormous
        // unsigned counts when a saved task is read.
        let (store, session) = empty_session();
        store
            .db
            .execute_batch("PRAGMA ignore_check_constraints=ON;")
            .unwrap();
        for (used, window) in [(-1, 200_000), (100, -1), (100, 0)] {
            store
                .db
                .execute(
                    "UPDATE sessions SET context_used_tokens=?2,context_window=?3 WHERE id=?1",
                    params![session.id, used, window],
                )
                .unwrap();
            assert!(store.session(&session.id).unwrap().context_usage.is_none());
        }
    }

    #[test]
    fn reasoning_and_context_migrate_from_v6_and_persist_without_activity_side_effects() {
        let directory = std::env::temp_dir().join(format!("pandacode-context-{}", id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("store.sqlite");
        let sid;
        {
            let store = Store::open(&path).unwrap();
            let project = store.add_project(&directory).unwrap();
            sid = store
                .create_session(&project.id, "claude", "sonnet", "ask")
                .unwrap()
                .id;
            store
                .message(&sid, "assistant", "Existing response")
                .unwrap();
            store.resume(&sid, "preserved-session").unwrap();
            store
                .db
                .execute_batch(
                    "ALTER TABLE sessions DROP COLUMN goal_state; ALTER TABLE sessions DROP COLUMN codex_settings; DROP TABLE subagents; DROP INDEX sessions_completed_archive;
                ALTER TABLE sessions DROP COLUMN task_stage;
                ALTER TABLE sessions DROP COLUMN task_description;
                ALTER TABLE sessions DROP COLUMN completed_at;
                ALTER TABLE sessions DROP COLUMN reasoning_effort;
                ALTER TABLE sessions DROP COLUMN context_used_tokens;
                ALTER TABLE sessions DROP COLUMN context_window;
                PRAGMA user_version=6;",
                )
                .unwrap();
        }
        let metadata;
        {
            let store = Store::open(&path).unwrap();
            let migrated = store.session(&sid).unwrap();
            assert!(migrated.reasoning_effort.is_none());
            assert!(migrated.context_usage.is_none());
            assert_eq!(store.messages(&sid, None).unwrap().len(), 1);
            store.set_reasoning_effort(&sid, Some("high")).unwrap();
            metadata = store.session(&sid).unwrap();
            store
                .record_context_usage(
                    &sid,
                    &ContextUsage {
                        used_tokens: 90_000,
                        context_window: Some(200_000),
                    },
                )
                .unwrap();
            // Compaction may decrease the latest context; never accumulate it.
            store
                .record_context_usage(
                    &sid,
                    &ContextUsage {
                        used_tokens: 30_000,
                        context_window: None,
                    },
                )
                .unwrap();
            let changed = store.session(&sid).unwrap();
            assert_eq!(
                changed.context_usage.unwrap(),
                ContextUsage {
                    used_tokens: 30_000,
                    context_window: None,
                }
            );
            assert_eq!(changed.last_response_at, metadata.last_response_at);
            assert_eq!(changed.updated_at, metadata.updated_at);
            assert_eq!(changed.title, metadata.title);
            assert_eq!(changed.status, metadata.status);
            assert_eq!(store.messages(&sid, None).unwrap().len(), 1);
        }
        {
            let store = Store::open(&path).unwrap();
            let reopened = store.session(&sid).unwrap();
            assert_eq!(reopened.reasoning_effort.as_deref(), Some("high"));
            assert_eq!(reopened.context_usage.unwrap().used_tokens, 30_000);
            assert_eq!(reopened.last_response_at, metadata.last_response_at);
            assert_eq!(reopened.updated_at, metadata.updated_at);
            assert_eq!(reopened.resume_id.as_deref(), Some("preserved-session"));
            assert_eq!(
                serde_json::to_value(&store.sessions().unwrap()[0]).unwrap()["contextUsage"]
                    ["usedTokens"],
                30_000
            );
            assert_eq!(
                store
                    .db
                    .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
                    .unwrap(),
                SCHEMA_VERSION
            );
        }
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn reasoning_and_context_reset_only_for_changed_model_or_provider() {
        let (store, session) = empty_session();
        let usage = ContextUsage {
            used_tokens: 1234,
            context_window: Some(200_000),
        };
        store
            .set_reasoning_effort(&session.id, Some(" high "))
            .unwrap();
        store.record_context_usage(&session.id, &usage).unwrap();
        let unchanged = store
            .configure(&session.id, "claude", "sonnet", None)
            .unwrap();
        assert_eq!(unchanged.reasoning_effort.as_deref(), Some("high"));
        assert_eq!(unchanged.context_usage.as_ref(), Some(&usage));
        store
            .update(
                &session.id,
                Some("Renamed".into()),
                None,
                Some("sonnet".into()),
                Some("plan".into()),
            )
            .unwrap();
        let renamed = store.session(&session.id).unwrap();
        assert_eq!(renamed.reasoning_effort.as_deref(), Some("high"));
        assert_eq!(renamed.context_usage.as_ref(), Some(&usage));
        let different_model = store
            .configure(&session.id, "claude", "opus", None)
            .unwrap();
        assert!(different_model.reasoning_effort.is_none());
        assert!(different_model.context_usage.is_none());
        store
            .set_reasoning_effort(&session.id, Some("high"))
            .unwrap();
        store.record_context_usage(&session.id, &usage).unwrap();
        store
            .update(&session.id, None, None, Some("sonnet".into()), None)
            .unwrap();
        let updated_model = store.session(&session.id).unwrap();
        assert!(updated_model.reasoning_effort.is_none());
        assert!(updated_model.context_usage.is_none());
        store
            .set_reasoning_effort(&session.id, Some("high"))
            .unwrap();
        store.record_context_usage(&session.id, &usage).unwrap();
        let different_provider = store
            .configure(&session.id, "codex", "sonnet", None)
            .unwrap();
        assert!(different_provider.reasoning_effort.is_none());
        assert!(different_provider.context_usage.is_none());
        assert_eq!(different_provider.mode, "plan");
        store
            .set_reasoning_effort(&session.id, Some("high"))
            .unwrap();
        assert!(store
            .set_reasoning_effort(&session.id, Some("  "))
            .unwrap()
            .reasoning_effort
            .is_none());
        assert!(store
            .set_reasoning_effort(&session.id, Some("invalid effort"))
            .is_err());
        assert!(store.set_reasoning_effort("missing", None).is_err());
    }

    #[test]
    fn reasoning_and_model_changes_are_blocked_while_active_but_context_can_update() {
        let (store, session) = empty_session();
        store
            .set_reasoning_effort(&session.id, Some("high"))
            .unwrap();
        for status in ["running", "waiting"] {
            store.status(&session.id, status).unwrap();
            assert!(store
                .set_reasoning_effort(&session.id, None)
                .unwrap_err()
                .contains("Stop the agent"));
            assert!(store
                .configure(&session.id, "claude", "opus", None)
                .is_err());
            assert!(store
                .update(
                    &session.id,
                    Some("Must not rename".into()),
                    None,
                    Some("opus".into()),
                    None
                )
                .is_err());
            let before = store.session(&session.id).unwrap();
            assert_eq!(before.reasoning_effort.as_deref(), Some("high"));
            assert_eq!(before.model, "sonnet");
            assert_eq!(before.title, "New conversation");
            store
                .record_context_usage(
                    &session.id,
                    &ContextUsage {
                        used_tokens: 100,
                        context_window: None,
                    },
                )
                .unwrap();
            let after = store.session(&session.id).unwrap();
            assert_eq!(after.status, status);
            assert_eq!(after.updated_at, before.updated_at);
        }
        assert!(store
            .record_context_usage(
                &session.id,
                &ContextUsage {
                    used_tokens: u64::MAX,
                    context_window: None
                }
            )
            .is_err());
        assert!(store
            .record_context_usage(
                "missing",
                &ContextUsage {
                    used_tokens: 0,
                    context_window: None
                }
            )
            .is_err());
        store.status(&session.id, "idle").unwrap();
        assert!(store
            .set_reasoning_effort(&session.id, None)
            .unwrap()
            .reasoning_effort
            .is_none());
    }

    #[test]
    fn turn_duration_is_scoped_to_its_user_message_and_never_overwritten() {
        let (store, task) = empty_session();
        let other = store
            .create_session(&task.project_id, "codex", "default", "ask")
            .unwrap();
        let first = store.start_turn_message(&task.id, "First turn").unwrap();
        let unrelated = store.start_turn_message(&other.id, "Other task").unwrap();
        store
            .message(&task.id, "assistant", "First response")
            .unwrap();
        let second = store.start_turn_message(&task.id, "Second turn").unwrap();
        // A provider error or cancellation can leave tool/error activity as the
        // latest row. Completion must still update the captured initiating ID.
        store.message(&task.id, "tool", "Tool activity").unwrap();
        store
            .message(&task.id, "error", "Provider stopped")
            .unwrap();
        let metadata = serde_json::to_value(store.session(&task.id).unwrap()).unwrap();
        store.finish_turn(&task.id, first, 83_456).unwrap();
        store.finish_turn(&task.id, first, 1).unwrap();
        let messages = store.messages(&task.id, None).unwrap();
        assert_eq!(messages.len(), 5);
        assert_eq!(messages[0].id, first);
        assert_eq!(messages[0].turn_duration_ms, Some(83_456));
        assert!(messages[1..]
            .iter()
            .all(|message| message.turn_duration_ms.is_none()));
        assert_eq!(
            serde_json::to_value(&messages[0]).unwrap()["turnDurationMs"],
            83_456
        );
        assert_eq!(
            serde_json::to_value(store.session(&task.id).unwrap()).unwrap(),
            metadata
        );
        assert!(store.finish_turn(&other.id, first, 10).is_err());
        assert!(store.finish_turn(&task.id, unrelated, 10).is_err());
        assert!(store.finish_turn(&task.id, messages[1].id, 10).is_err());
        assert!(store.finish_turn(&task.id, second, -1).is_err());
        assert!(store.messages(&other.id, None).unwrap()[0]
            .turn_duration_ms
            .is_none());
        store.finish_turn(&task.id, second, 0).unwrap();
        assert_eq!(
            store.messages(&task.id, None).unwrap()[2].turn_duration_ms,
            Some(0)
        );
    }

    #[test]
    fn duration_migration_and_restart_preserve_known_time_without_inventing_interrupted_time() {
        let directory = std::env::temp_dir().join(format!("pandacode-turn-time-{}", id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("store.sqlite");
        let task;
        {
            let store = Store::open(&path).unwrap();
            let project = store.add_project(&directory).unwrap();
            task = store
                .create_session(&project.id, "claude", "sonnet", "ask")
                .unwrap();
            store.message(&task.id, "user", "Legacy prompt").unwrap();
            store
                .message(&task.id, "assistant", "Legacy response")
                .unwrap();
            store.resume(&task.id, "preserved-resume-id").unwrap();
            store
                .db
                .execute_batch(
                    "ALTER TABLE sessions DROP COLUMN goal_state; ALTER TABLE sessions DROP COLUMN codex_settings; DROP TABLE subagents; DROP INDEX sessions_completed_archive; ALTER TABLE sessions DROP COLUMN task_stage; ALTER TABLE sessions DROP COLUMN task_description; ALTER TABLE sessions DROP COLUMN completed_at; ALTER TABLE sessions DROP COLUMN reasoning_effort; ALTER TABLE sessions DROP COLUMN context_used_tokens; ALTER TABLE sessions DROP COLUMN context_window; ALTER TABLE messages DROP COLUMN turn_duration_ms; PRAGMA user_version=5;",
                )
                .unwrap();
        }
        let (finished, interrupted);
        {
            let store = Store::open(&path).unwrap();
            assert_eq!(
                store
                    .db
                    .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
                    .unwrap(),
                SCHEMA_VERSION
            );
            assert!(store
                .messages(&task.id, None)
                .unwrap()
                .iter()
                .all(|message| message.turn_duration_ms.is_none()));
            finished = store
                .start_turn_message(&task.id, "Measured prompt")
                .unwrap();
            store.message(&task.id, "error", "Provider failed").unwrap();
            store.finish_turn(&task.id, finished, 65_321).unwrap();
            interrupted = store
                .start_turn_message(&task.id, "Unfinished prompt")
                .unwrap();
            store.status(&task.id, "running").unwrap();
        }
        {
            let store = Store::open(&path).unwrap();
            let messages = store.message_page(&task.id, None).unwrap().messages;
            assert_eq!(messages.len(), 5);
            assert_eq!(
                messages
                    .iter()
                    .find(|message| message.id == finished)
                    .unwrap()
                    .turn_duration_ms,
                Some(65_321)
            );
            assert!(messages
                .iter()
                .find(|message| message.id == interrupted)
                .unwrap()
                .turn_duration_ms
                .is_none());
            assert!(messages[..2]
                .iter()
                .all(|message| message.turn_duration_ms.is_none()));
            assert_eq!(store.session(&task.id).unwrap().status, "interrupted");
            assert_eq!(
                store.session(&task.id).unwrap().resume_id.as_deref(),
                Some("preserved-resume-id")
            );
            assert_eq!(
                serde_json::to_value(messages.last().unwrap()).unwrap()["turnDurationMs"],
                serde_json::Value::Null
            );
        }
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn message_page_only_reports_earlier_history_in_its_own_task() {
        let (store, other) = empty_session();
        store
            .message(&other.id, "user", "Unrelated history")
            .unwrap();
        let task = store
            .create_session(&other.project_id, "claude", "sonnet", "ask")
            .unwrap();
        let empty = store.message_page(&task.id, None).unwrap();
        assert!(empty.messages.is_empty());
        assert!(!empty.has_older);
        store.message(&task.id, "user", "A new task").unwrap();
        store.message(&task.id, "assistant", "A response").unwrap();
        let page = store.message_page(&task.id, None).unwrap();
        assert_eq!(page.messages.len(), 2);
        assert!(page.messages[0].id > 1);
        assert!(!page.has_older);
        let exhausted = store
            .message_page(&task.id, Some(page.messages[0].id))
            .unwrap();
        assert!(exhausted.messages.is_empty());
        assert!(!exhausted.has_older);
        assert_eq!(serde_json::to_value(page).unwrap()["hasOlder"], false);
        assert!(store.message_page("missing", None).is_err());
    }

    #[test]
    fn a_bounded_page_keeps_the_newest_rows_within_its_count_and_bytes() {
        let (store, task) = empty_session();
        let ids: Vec<i64> = (0..120).map(|n| store.insert_message(&task.id, "user", &format!("m{n}")).unwrap()).collect();
        let full = store.message_page(&task.id, None).unwrap();
        assert_eq!(full.messages.len(), PAGE_LIMIT, "get_messages keeps its 100-row page");
        let tail = store.message_page_within(&task.id, None, OPEN_PAGE_LIMIT, OPEN_PAGE_MAX_BYTES).unwrap();
        assert_eq!(tail.messages.len(), OPEN_PAGE_LIMIT);
        assert_eq!(tail.messages.last().unwrap().id, *ids.last().unwrap(), "the newest row ends the page");
        assert_eq!(tail.messages[0].id, ids[ids.len() - OPEN_PAGE_LIMIT]);
        assert!(tail.has_older);
        // Out-of-range counts are clamped, never a page of nothing or of everything.
        assert_eq!(store.messages_within(&task.id, None, 0, PAGE_MAX_BYTES).unwrap().len(), 1);
        assert_eq!(store.messages_within(&task.id, None, 10_000, PAGE_MAX_BYTES).unwrap().len(), PAGE_LIMIT);
        // The byte budget cuts the page; older rows stay reachable through `has_older`.
        let big = "x".repeat(100 * 1024);
        for _ in 0..3 {
            store.message(&task.id, "user", &big).unwrap();
        }
        let tight = store.message_page_within(&task.id, None, OPEN_PAGE_LIMIT, MIN_PAGE_BYTES).unwrap();
        assert_eq!(tight.messages.len(), 1, "only one 100 KiB row fits 160 KiB");
        assert!(tight.has_older);
        let roomy = store.message_page_within(&task.id, None, OPEN_PAGE_LIMIT, OPEN_PAGE_MAX_BYTES).unwrap();
        assert_eq!(roomy.messages.len(), OPEN_PAGE_LIMIT, "three big rows and the small ones that still fit");
        assert!(roomy.messages.iter().map(|m| m.content.len()).sum::<usize>() <= OPEN_PAGE_MAX_BYTES);
    }

    #[test]
    fn a_page_smaller_than_its_newest_row_still_returns_that_row() {
        let (store, task) = empty_session();
        store.message(&task.id, "user", "older").unwrap();
        store.message(&task.id, "user", &"y".repeat(64 * 1024)).unwrap();
        let page = store.message_page_within(&task.id, None, 10, 1).unwrap();
        assert_eq!(page.messages.len(), 1);
        assert!(page.has_older, "the older row is still offered");
    }

    #[test]
    fn message_page_distinguishes_full_and_incomplete_pages_with_interleaved_tasks() {
        let (store, other) = empty_session();
        let task = store
            .create_session(&other.project_id, "claude", "sonnet", "ask")
            .unwrap();
        for i in 0..100 {
            store.message(&other.id, "user", "Other task").unwrap();
            store
                .message(&task.id, "assistant", &format!("message {i}"))
                .unwrap();
        }
        let complete = store.message_page(&task.id, None).unwrap();
        assert_eq!(complete.messages.len(), 100);
        assert_eq!(complete.messages[0].content, "message 0");
        assert!(!complete.has_older);

        store.message(&task.id, "assistant", "message 100").unwrap();
        let recent = store.message_page(&task.id, None).unwrap();
        assert_eq!(recent.messages.len(), 100);
        assert_eq!(recent.messages[0].content, "message 1");
        assert!(recent.has_older);
        assert!(recent
            .messages
            .iter()
            .all(|message| message.session_id == task.id));
        let oldest = store
            .message_page(&task.id, Some(recent.messages[0].id))
            .unwrap();
        assert_eq!(oldest.messages.len(), 1);
        assert_eq!(oldest.messages[0].content, "message 0");
        assert!(!oldest.has_older);
    }

    #[test]
    fn message_pages_preserve_authors_across_off_page_handoffs_and_other_tasks() {
        let (store, task) = empty_session();
        store.message(&task.id, "assistant", "Claude response").unwrap();
        let claude_id = store.db.last_insert_rowid();
        let other = store.create_session(&task.project_id, "grok", "default", "ask").unwrap();
        store.message(&other.id, "assistant", "Another task").unwrap();
        store.configure(&other.id, "mimo", "default", None).unwrap();
        // The next switch is farther away than any message page.
        for _ in 0..110 { store.message(&task.id, "tool", "Completed").unwrap(); }
        store.configure(&task.id, "codex", "default", None).unwrap();
        store.message(&task.id, "assistant", "Codex response").unwrap();
        let codex_id = store.db.last_insert_rowid();
        store.configure(&task.id, "kimi", "default", None).unwrap();
        store.message(&task.id, "assistant", "Kimi response").unwrap();
        let recent = serde_json::to_value(store.message_page(&task.id, None).unwrap()).unwrap();
        let recent = recent["messages"].as_array().unwrap();
        assert_eq!(recent.iter().find(|m| m["id"] == codex_id).unwrap()["authorProvider"], "codex");
        assert_eq!(recent.last().unwrap()["authorProvider"], "kimi");
        let old = serde_json::to_value(store.message_page(&task.id, Some(claude_id + 1)).unwrap()).unwrap();
        assert_eq!(old["messages"].as_array().unwrap().len(), 1);
        assert_eq!(old["messages"][0]["authorProvider"], "claude");
        let unrelated = serde_json::to_value(store.message_page(&other.id, None).unwrap()).unwrap();
        assert_eq!(unrelated["messages"][0]["authorProvider"], "grok");
    }

    #[test]
    fn failed_handoff_notice_rolls_back_context_and_provider_together() {
        let (store, task) = empty_session();
        let task = store.configure(&task.id, "codex", "default", None).unwrap();
        store.message(&task.id, "user", "Keep this conversation").unwrap();
        store.message(&task.id, "assistant", "Saved response").unwrap();
        store.resume(&task.id, "original-native-session").unwrap();
        store.record_goal(&task.id, Some(&crate::goal_state::GoalState {
            thread_id: "original-native-session".into(), objective: "Finish the original work".into(),
            status: "paused".into(), token_budget: Some(10_000), tokens_used: 500,
            time_used_seconds: 20, created_at: 1, updated_at: 2,
        })).unwrap();
        store.db.execute("UPDATE sessions SET codex_settings=?2 WHERE id=?1", params![task.id, r#"{"personality":"friendly"}"#]).unwrap();
        let before = serde_json::to_value(store.session(&task.id).unwrap()).unwrap();
        let history = serde_json::to_value(store.messages(&task.id, None).unwrap()).unwrap();
        store.db.execute_batch("CREATE TRIGGER reject_handoff BEFORE INSERT ON messages WHEN NEW.role='handoff' BEGIN SELECT RAISE(ABORT,'injected notice failure'); END;").unwrap();
        assert!(store.configure(&task.id, "kimi", "default", None).unwrap_err().contains("injected notice failure"));
        let restored = store.session(&task.id).unwrap();
        assert_eq!(serde_json::to_value(&restored).unwrap(), before);
        assert_eq!(serde_json::to_value(store.messages(&task.id, None).unwrap()).unwrap(), history);
        assert!(!crate::context_recovery::pending(&store, &restored).unwrap());
        store.db.execute_batch("DROP TRIGGER reject_handoff;").unwrap();
        let switched = store.configure(&task.id, "kimi", "default", None).unwrap();
        assert!(switched.resume_id.is_none());
        assert!(switched.goal_state.is_none());
        assert!(switched.codex_settings.is_none());
        assert!(crate::context_recovery::pending(&store, &switched).unwrap());
    }

    #[test]
    fn tool_updates_share_one_message_and_preserve_response_activity() {
        let (store, session) = empty_session();
        let started = r#"{"type":"tool_activity","version":1,"id":"call-1","name":"Bash","status":"running","input":"pwd","output":""}"#;
        let completed = r#"{"type":"tool_activity","version":1,"id":"call-1","name":"Bash","status":"completed","input":"pwd","output":"/tmp/project"}"#;
        store
            .tool_message(&session.id, "turn-1:call-1", started)
            .unwrap();
        let first = store.messages(&session.id, None).unwrap().remove(0);
        store
            .tool_message(&session.id, "turn-1:call-1", completed)
            .unwrap();
        let messages = store.messages(&session.id, None).unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].id, first.id);
        assert_eq!(messages[0].created_at, first.created_at);
        assert_eq!(messages[0].content, completed);
        assert_eq!(messages[0].role, "tool");
        assert_eq!(store.session(&session.id).unwrap().last_response_at, None);
        // Some providers reuse call IDs in later turns; the native run prefix isolates them.
        store
            .tool_message(&session.id, "turn-2:call-1", started)
            .unwrap();
        assert_eq!(store.messages(&session.id, None).unwrap().len(), 2);
        assert!(store.tool_message(&session.id, "", completed).is_err());
        assert!(store
            .tool_message(&session.id, "turn-1:huge", &"x".repeat(96 * 1024 + 1))
            .is_err());
    }

    #[test]
    fn tool_details_survive_restart_without_changing_legacy_rows() {
        let dir = std::env::temp_dir().join(format!("pandacode-tools-{}", id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("store.db");
        let sid;
        {
            let store = Store::open(&path).unwrap();
            let project = store.add_project(&dir).unwrap();
            sid = store
                .create_session(&project.id, "claude", "sonnet", "ask")
                .unwrap()
                .id;
            store.message(&sid, "tool", "Read").unwrap();
            store
                .tool_message(&sid, "run:read", "Read\n/tmp/README.md")
                .unwrap();
        }
        {
            let store = Store::open(&path).unwrap();
            store
                .tool_message(&sid, "run:read", "Read\n/tmp/README.md\nFile contents")
                .unwrap();
            let messages = store.messages(&sid, None).unwrap();
            assert_eq!(messages.len(), 2);
            assert_eq!(messages[0].content, "Read");
            assert_eq!(messages[1].content, "Read\n/tmp/README.md\nFile contents");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn unfinished_tools_settle_on_turn_end_and_restart() {
        let dir = std::env::temp_dir().join(format!("pandacode-interrupted-tools-{}", id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("store.db");
        let sid;
        let running = r#"{"type":"tool_activity","version":1,"id":"run:read","name":"Read","status":"running","input":"README.md","output":"partial output"}"#;
        let completed = r#"{"type":"tool_activity","version":1,"id":"run:done","name":"Bash","status":"completed","input":"pwd","output":"/tmp"}"#;
        {
            let store = Store::open(&path).unwrap();
            let project = store.add_project(&dir).unwrap();
            sid = store
                .create_session(&project.id, "claude", "sonnet", "ask")
                .unwrap()
                .id;
            store.status(&sid, "running").unwrap();
            store.tool_message(&sid, "run:read", running).unwrap();
            store.tool_message(&sid, "run:done", completed).unwrap();
            store.message(&sid, "tool", "Read").unwrap();
        }
        {
            let store = Store::open(&path).unwrap();
            assert_eq!(store.session(&sid).unwrap().status, "interrupted");
            let messages = store.messages(&sid, None).unwrap();
            let tool: serde_json::Value = serde_json::from_str(&messages[0].content).unwrap();
            assert_eq!(tool["status"], "failed");
            assert_eq!(tool["input"], "README.md");
            assert!(tool["output"].as_str().unwrap().contains("partial output"));
            assert!(tool["output"].as_str().unwrap().contains("interrupted"));
            assert_eq!(messages[1].content, completed);
            assert_eq!(messages[2].content, "Read");
            store.tool_message(&sid, "run:read", running).unwrap();
            store
                .tool_message(&sid, "run:malformed", "{bad json")
                .unwrap();
            store.finish_tools(&sid).unwrap();
            let messages = store.messages(&sid, None).unwrap();
            let tool: serde_json::Value = serde_json::from_str(&messages[0].content).unwrap();
            assert_eq!(tool["status"], "failed");
            assert!(tool["output"].as_str().unwrap().contains("turn ended"));
            assert_eq!(messages[3].content, "{bad json");
            assert_eq!(store.session(&sid).unwrap().last_response_at, None);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn prompt_activity_backfills_version_18_and_survives_reopen() {
        let dir = std::env::temp_dir().join(format!("pandacode-prompt-{}", id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("prompt.db");
        let sid;
        {
            let store = Store::open(&path).unwrap();
            let project = store.add_project(&std::env::temp_dir()).unwrap();
            sid = store.create_session(&project.id, "codex", "", "full").unwrap().id;
            for (role, content, time) in [("user", "Earlier prompt", 100), ("assistant", "Reply", 200), ("user", "Newest prompt", 300), ("coordination", "Worker status", 400), ("user", " ", 500)] {
                store.db.execute("INSERT INTO messages(session_id,role,content,created_at) VALUES(?1,?2,?3,?4)", params![sid,role,content,time]).unwrap();
            }
            store.db.execute_batch("DROP INDEX sessions_sidebar; DROP TRIGGER messages_record_prompt; ALTER TABLE sessions DROP COLUMN last_prompt_at; PRAGMA user_version=18;").unwrap();
        }
        {
            let store = Store::open(&path).unwrap();
            let task = store.session(&sid).unwrap();
            assert_eq!(task.last_prompt_at, Some(300));
            assert_eq!(task.last_response_at, Some(200));
            assert_eq!(store.sessions().unwrap()[0].last_prompt_at, Some(300));
            store.db.execute("INSERT INTO messages(session_id,role,content,created_at) VALUES(?1,'user','Newest send',600)", [&sid]).unwrap();
        }
        let store = Store::open(&path).unwrap();
        assert_eq!(store.session(&sid).unwrap().last_prompt_at, Some(600));
        assert_eq!(store.db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0)).unwrap(), SCHEMA_VERSION);
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn user_prompt_activity_is_saved_before_any_agent_response() {
        let (store, session) = empty_session();
        let before = now();
        store.begin_task_turn(&session.id, "Start immediately").unwrap();
        let saved = serde_json::to_value(store.session(&session.id).unwrap()).unwrap();
        assert!(saved["lastPromptAt"].as_i64().is_some_and(|time| time >= before));
        assert!(saved["lastResponseAt"].is_null());
        let prompt_at = saved["lastPromptAt"].clone();
        store.finish_task_turn(&session.id, true, false).unwrap();
        store.begin_task_turn_with_kind(&session.id, "Internal worker check", Some(crate::architect::internal_turns::CoordinationKind::WorkerUpdate)).unwrap();
        store.message(&session.id, "tool", "Tool output").unwrap();
        store.update(&session.id, Some("Renamed".into()), None, None, None).unwrap();
        let saved = serde_json::to_value(store.sessions().unwrap().remove(0)).unwrap();
        assert_eq!(saved["lastPromptAt"], prompt_at);
    }

    #[test]
    fn last_response_only_tracks_nonempty_assistant_messages() {
        let (store, session) = empty_session();
        assert_eq!(session.last_response_at, None);
        for role in ["user", "tool", "status", "error"] {
            store.message(&session.id, role, "Activity").unwrap();
        }
        store.message(&session.id, "assistant", "").unwrap();
        assert_eq!(store.session(&session.id).unwrap().last_response_at, None);
        store
            .message(&session.id, "assistant", "A response")
            .unwrap();
        let sent = store
            .messages(&session.id, None)
            .unwrap()
            .last()
            .unwrap()
            .created_at;
        assert_eq!(
            store.session(&session.id).unwrap().last_response_at,
            Some(sent)
        );
        for role in ["user", "tool", "status", "error"] {
            store.message(&session.id, role, "Later activity").unwrap();
        }
        store.message(&session.id, "assistant", "").unwrap();
        assert_eq!(store.sessions().unwrap()[0].last_response_at, Some(sent));
        assert_eq!(
            serde_json::to_value(store.session(&session.id).unwrap()).unwrap()["lastResponseAt"],
            sent
        );
    }

    #[test]
    fn last_response_does_not_move_on_metadata_edits() {
        let (store, session) = empty_session();
        store
            .message(&session.id, "assistant", "A response")
            .unwrap();
        let response = store.session(&session.id).unwrap().last_response_at;
        store
            .db
            .execute(
                "UPDATE sessions SET updated_at=0 WHERE id=?1",
                [&session.id],
            )
            .unwrap();
        store
            .update(
                &session.id,
                Some("Renamed".into()),
                Some(true),
                Some("opus".into()),
                Some("ask".into()),
            )
            .unwrap();
        store
            .configure(&session.id, "claude", "haiku", None)
            .unwrap();
        store.resume(&session.id, "remote-session").unwrap();
        store.status(&session.id, "idle").unwrap();
        let updated = store.session(&session.id).unwrap();
        assert!(updated.updated_at > 0);
        assert_eq!(updated.last_response_at, response);
    }

    /// The regression behind "no such column: worktree_branch": a database already at
    /// version 17 must still receive the branch migration, with its threads intact.
    #[test]
    fn version_17_database_migrates_to_the_current_schema_and_keeps_threads() {
        let dir = std::env::temp_dir().join(format!("pandacode-previous-{}", id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("previous.db");
        let (project_id, task_id) = {
            let store = Store::open(&path).unwrap();
            let project = store.add_project(&std::env::temp_dir()).unwrap();
            let task = store
                .create_session(&project.id, "claude", "sonnet", "full")
                .unwrap();
            store.message(&task.id, "user", "Keep this thread").unwrap();
            store.message(&task.id, "assistant", "It stays").unwrap();
            // Rebuild exactly what the previous release shipped: no branch column, no links.
            store
                .db
                .execute_batch("ALTER TABLE sessions DROP COLUMN worktree_branch; DROP TABLE task_links; PRAGMA user_version=17;")
                .unwrap();
            (project.id, task.id)
        };
        let reopened = Store::open(&path).unwrap();
        assert_eq!(
            reopened
                .db
                .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
                .unwrap(),
            SCHEMA_VERSION
        );
        let listed = reopened.sessions().unwrap();
        assert_eq!(listed.len(), 1);
        let task = reopened.session(&task_id).unwrap();
        assert_eq!(task.project_id, project_id);
        assert_eq!(task.worktree_branch, None);
        assert!(task.issue.is_none() && task.pull_request.is_none());
        assert_eq!(reopened.messages(&task_id, None).unwrap().len(), 2);
        // Opening a current database again is a no-op.
        drop(reopened);
        Store::open(&path).unwrap().session(&task_id).unwrap();
    }

    /// Diagnostic: open a copy of a real database and list its tasks with the current
    /// code. `PANDACODE_DB_PATH=/copy/of/kingcode.sqlite3 cargo test -- --ignored --nocapture opens_the_database`
    #[test]
    #[ignore]
    fn opens_the_database_at_pandacode_db_path() {
        let path = PathBuf::from(std::env::var("PANDACODE_DB_PATH").expect("set PANDACODE_DB_PATH to a copy of the database"));
        let store = Store::open(&path).unwrap();
        let version: i64 = store.db.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap();
        let sessions = store.sessions().unwrap();
        let messages: i64 = store.db.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0)).unwrap();
        println!("user_version={version} projects={} sessions={} (worktrees={}, linked={}) messages={messages}", store.projects().unwrap().len(), sessions.len(), sessions.iter().filter(|s| s.worktree_path.is_some()).count(), sessions.iter().filter(|s| s.issue.is_some() || s.pull_request.is_some()).count());
        for session in sessions.iter().take(5) {
            println!("  {} · {} · {}", session.title, session.provider, if session.archived { "archived" } else { &session.status });
            store.session(&session.id).unwrap();
        }
        // Optionally write the exact IPC payloads so the browser preview can render them.
        if let Ok(dir) = std::env::var("PANDACODE_DUMP_DIR") {
            let dir = PathBuf::from(dir);
            std::fs::write(dir.join("projects.json"), serde_json::to_vec(&store.projects().unwrap()).unwrap()).unwrap();
            std::fs::write(dir.join("sessions.json"), serde_json::to_vec(&sessions).unwrap()).unwrap();
        }
        assert_eq!(version, SCHEMA_VERSION);
    }

    #[test]
    fn schema_version_constant_matches_the_newest_migration_step() {
        let source = include_str!("storage.rs");
        let newest = source
            .match_indices("PRAGMA user_version=")
            .filter_map(|(index, marker)| source[index + marker.len()..].split(|c: char| !c.is_ascii_digit()).next()?.parse::<i64>().ok())
            .max()
            .unwrap();
        assert_eq!(newest, SCHEMA_VERSION, "bump SCHEMA_VERSION with every new migration step");
    }

    #[test]
    fn migration_30_creates_message_attachments_index() {
        let (store, _) = empty_session();
        let version: i64 = store.db.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let table: bool = store.db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='message_attachments')", [], |row| row.get(0)).unwrap();
        let index: bool = store.db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='index' AND name='message_attachments_session_id')", [], |row| row.get(0)).unwrap();
        assert!(table && index);
    }

    #[test]
    fn last_response_backfills_old_schema_and_survives_reopen() {
        let dir = std::env::temp_dir().join(format!("pandacode-migration-{}", id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("legacy.db");
        {
            let legacy = Connection::open(&path).unwrap();
            legacy.execute_batch("CREATE TABLE projects(id TEXT PRIMARY KEY,name TEXT NOT NULL,path TEXT NOT NULL UNIQUE);
                CREATE TABLE sessions(id TEXT PRIMARY KEY,project_id TEXT NOT NULL,title TEXT NOT NULL,provider TEXT NOT NULL,model TEXT NOT NULL,mode TEXT NOT NULL,status TEXT NOT NULL,created_at INTEGER NOT NULL,updated_at INTEGER NOT NULL,archived INTEGER NOT NULL DEFAULT 0,resume_id TEXT);
                CREATE TABLE messages(id INTEGER PRIMARY KEY AUTOINCREMENT,session_id TEXT NOT NULL,role TEXT NOT NULL,content TEXT NOT NULL,created_at INTEGER NOT NULL);
                PRAGMA user_version=1;
                INSERT INTO projects VALUES ('project','Project','/tmp');
                INSERT INTO sessions VALUES ('answered','project','Old task','claude','sonnet','ask','idle',1000,999999,0,NULL);
                INSERT INTO sessions VALUES ('unanswered','project','Empty task','codex','default','ask','idle',1000,999999,0,NULL);
                INSERT INTO messages(session_id,role,content,created_at) VALUES
                  ('answered','assistant','Latest response',6000),
                  ('answered','assistant','Older response inserted later',5000),
                  ('answered','assistant','',10000),
                  ('unanswered','assistant','',10000),
                  ('unanswered','user','A prompt',11000);").unwrap();
            for _ in 0..100 {
                legacy.execute("INSERT INTO messages(session_id,role,content,created_at) VALUES ('answered','tool','Later activity',12000)", []).unwrap();
            }
        }
        {
            let store = Store::open(&path).unwrap();
            assert!(store
                .messages("answered", None)
                .unwrap()
                .iter()
                .all(|m| m.role == "tool"));
            assert_eq!(
                store.session("answered").unwrap().last_response_at,
                Some(6000)
            );
            assert_eq!(store.session("unanswered").unwrap().last_response_at, None);
            assert_eq!(
                store
                    .db
                    .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
                    .unwrap(),
                SCHEMA_VERSION
            );
            store.db.execute("INSERT INTO messages(session_id,role,content,created_at) VALUES ('answered','assistant','New response',15000)", []).unwrap();
            store.db.execute("INSERT INTO messages(session_id,role,content,created_at) VALUES ('answered','assistant','Older imported response',14000)", []).unwrap();
            assert_eq!(
                store.session("answered").unwrap().last_response_at,
                Some(15000)
            );
            // A reopened current schema must retain the recorded activity even if
            // old transcript rows have been pruned, rather than rerun a backfill.
            store
                .db
                .execute("DELETE FROM messages WHERE session_id='answered'", [])
                .unwrap();
        }
        {
            let reopened = Store::open(&path).unwrap();
            assert_eq!(
                reopened.session("answered").unwrap().last_response_at,
                Some(15000)
            );
            assert_eq!(
                reopened.session("unanswered").unwrap().last_response_at,
                None
            );
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn configure_empty_task_can_switch_provider_and_preserves_permissions() {
        let (store, session) = empty_session();
        store
            .update(
                &session.id,
                Some("Saved title".into()),
                Some(true),
                None,
                None,
            )
            .unwrap();
        store
            .db
            .execute(
                "UPDATE sessions SET updated_at=0 WHERE id=?1",
                [&session.id],
            )
            .unwrap();
        let before = store.session(&session.id).unwrap();
        let updated = store
            .configure(&session.id, "codex", "gpt-5.6-sol", None)
            .unwrap();
        assert_eq!(updated.provider, "codex");
        assert_eq!(updated.model, "gpt-5.6-sol");
        assert_eq!(updated.mode, before.mode);
        assert_eq!(updated.resume_id, None);
        assert_eq!(updated.id, before.id);
        assert_eq!(updated.project_id, before.project_id);
        assert_eq!(updated.title, before.title);
        assert_eq!(updated.archived, before.archived);
        assert_eq!(updated.status, before.status);
        assert_eq!(updated.created_at, before.created_at);
        assert!(updated.updated_at > before.updated_at);
    }

    #[test]
    fn configure_empty_task_project_switch_preserves_identity_and_survives_reopen() {
        let dir = std::env::temp_dir().join(format!("pandacode-project-switch-{}", id()));
        std::fs::create_dir_all(dir.join("destination")).unwrap();
        let path = dir.join("store.db");
        let expected;
        {
            let store = Store::open(&path).unwrap();
            let source = store.add_project(&dir).unwrap();
            let destination = store.add_project(&dir.join("destination")).unwrap();
            let task = store
                .create_session(&source.id, "claude", "sonnet", "auto")
                .unwrap();
            store
                .update(&task.id, Some("Draft task".into()), None, None, None)
                .unwrap();
            store
                .db
                .execute("UPDATE sessions SET updated_at=0 WHERE id=?1", [&task.id])
                .unwrap();
            let before = store.session(&task.id).unwrap();
            let moved = store
                .configure(&task.id, "claude", "sonnet", Some(&destination.id))
                .unwrap();
            assert_eq!(moved.project_id, destination.id);
            assert!(moved.updated_at > before.updated_at);
            let mut prior = serde_json::to_value(before).unwrap();
            prior["projectId"] = destination.id.into();
            prior["updatedAt"] = moved.updated_at.into();
            expected = serde_json::to_value(&moved).unwrap();
            assert_eq!(
                expected, prior,
                "Only project and modification time should change"
            );
            assert!(store.messages(&task.id, None).unwrap().is_empty());
        }
        {
            let store = Store::open(&path).unwrap();
            assert_eq!(
                serde_json::to_value(store.sessions().unwrap().remove(0)).unwrap(),
                expected
            );
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn configure_project_change_rejects_any_history_and_resume_atomically() {
        for role in ["user", "assistant", "tool", "status", "error", "resume"] {
            let (store, task) = empty_session();
            let destination = store.add_project(Path::new("/")).unwrap();
            if role == "resume" {
                store.resume(&task.id, "remote-task").unwrap();
            } else {
                store.message(&task.id, role, "Saved activity").unwrap();
            }
            let before = serde_json::to_value(store.session(&task.id).unwrap()).unwrap();
            assert!(
                store
                    .configure(&task.id, "claude", "opus", Some(&destination.id))
                    .is_err(),
                "History kind {role} must prevent moving"
            );
            assert_eq!(
                serde_json::to_value(store.session(&task.id).unwrap()).unwrap(),
                before
            );
            let same = store
                .configure(&task.id, "claude", "opus", Some(&task.project_id))
                .unwrap();
            assert_eq!(same.project_id, task.project_id);
            assert_eq!(
                same.model, "opus",
                "Existing tasks can still change models within their project"
            );
        }
    }

    #[test]
    fn configure_project_change_checks_history_outside_current_page() {
        let (store, task) = empty_session();
        let destination = store.add_project(Path::new("/")).unwrap();
        store.message(&task.id, "user", "Original prompt").unwrap();
        for _ in 0..100 {
            store.message(&task.id, "tool", "Tool completed").unwrap();
        }
        assert!(store
            .messages(&task.id, None)
            .unwrap()
            .iter()
            .all(|m| m.role == "tool"));
        let before = serde_json::to_value(store.session(&task.id).unwrap()).unwrap();
        assert!(store
            .configure(&task.id, "claude", "opus", Some(&destination.id))
            .is_err());
        assert_eq!(
            serde_json::to_value(store.session(&task.id).unwrap()).unwrap(),
            before
        );
    }

    #[test]
    fn configure_project_change_rejects_active_task_without_messages() {
        for status in ["running", "waiting"] {
            let (store, task) = empty_session();
            let destination = store.add_project(Path::new("/")).unwrap();
            store.status(&task.id, status).unwrap();
            let before = serde_json::to_value(store.session(&task.id).unwrap()).unwrap();
            assert!(store
                .configure(&task.id, "claude", "opus", Some(&destination.id))
                .is_err());
            assert_eq!(
                serde_json::to_value(store.session(&task.id).unwrap()).unwrap(),
                before
            );
        }
    }

    #[test]
    fn configure_invalid_project_cannot_partially_change_harness_or_model() {
        let (store, task) = empty_session();
        let before = serde_json::to_value(store.session(&task.id).unwrap()).unwrap();
        for project in ["missing", ""] {
            assert!(store
                .configure(&task.id, "codex", "default", Some(project))
                .is_err());
            assert_eq!(
                serde_json::to_value(store.session(&task.id).unwrap()).unwrap(),
                before
            );
        }
        let destination = store.add_project(Path::new("/")).unwrap();
        assert!(store
            .configure(&task.id, "unknown", "default", Some(&destination.id))
            .is_err());
        assert!(store
            .configure(&task.id, "codex", &"x".repeat(201), Some(&destination.id))
            .is_err());
        assert_eq!(
            serde_json::to_value(store.session(&task.id).unwrap()).unwrap(),
            before
        );
    }

    #[test]
    fn configure_provider_change_preserves_history_outside_current_page() {
        let (store, session) = empty_session();
        store.message(&session.id, "user", "Original prompt").unwrap();
        store.message(&session.id, "assistant", "Keep the exact code").unwrap();
        store.resume(&session.id, "old-native-id").unwrap();
        for _ in 0..100 { store.message(&session.id, "tool", "Tool completed").unwrap(); }
        let updated = store.configure(&session.id, "kimi", "default", None).unwrap();
        assert_eq!(updated.provider, "kimi");
        assert_eq!(updated.project_id, session.project_id);
        assert!(updated.resume_id.is_none());
        assert!(crate::context_recovery::pending(&store, &updated).unwrap());
        let (prompt, through) = crate::context_recovery::prepare(&store, &updated, "Continue").unwrap();
        assert!(through.is_some());
        assert!(prompt.contains("Original prompt"));
        assert!(prompt.contains("Keep the exact code"));
        assert!(!prompt.contains("Tool completed"));
        assert_eq!(store.messages(&session.id, None).unwrap().last().unwrap().role, "handoff");
        store.resume(&session.id, "new-native-id").unwrap();
        assert!(crate::context_recovery::pending(&store, &store.session(&session.id).unwrap()).unwrap());
    }

    #[test]
    fn configure_provider_change_clears_resume_without_inventing_missing_history() {
        let (store, session) = empty_session();
        store.resume(&session.id, "provider-session-1").unwrap();
        let updated = store.configure(&session.id, "codex", "default", None).unwrap();
        assert!(updated.resume_id.is_none());
        assert_eq!(store.messages(&session.id, None).unwrap()[0].role, "handoff");
        assert!(!crate::context_recovery::pending(&store, &updated).unwrap());
    }

    #[test]
    fn configure_same_provider_can_change_model_with_history_and_resume() {
        let (store, session) = empty_session();
        store.resume(&session.id, "provider-session-1").unwrap();
        store
            .message(&session.id, "user", "Original prompt")
            .unwrap();
        let updated = store
            .configure(&session.id, "claude", "opus", None)
            .unwrap();
        assert_eq!(updated.model, "opus");
        assert_eq!(updated.mode, "auto");
        assert_eq!(updated.resume_id.as_deref(), Some("provider-session-1"));
        assert_eq!(
            store.messages(&session.id, None).unwrap()[0].content,
            "Original prompt"
        );
    }

    #[test]
    fn configure_rejects_invalid_provider_model_and_missing_task_atomically() {
        let (store, session) = empty_session();
        let before = serde_json::to_value(store.session(&session.id).unwrap()).unwrap();
        assert!(store
            .configure(&session.id, "shell", "default", None)
            .is_err());
        assert!(store
            .configure(&session.id, "codex", &"x".repeat(201), None)
            .is_err());
        assert!(store
            .configure("missing", "claude", "sonnet", None)
            .is_err());
        assert_eq!(
            serde_json::to_value(store.session(&session.id).unwrap()).unwrap(),
            before
        );
        assert!(store
            .configure(&session.id, "claude", &"x".repeat(200), None)
            .is_ok());
    }

    #[test]
    fn assistant_preview_limits_preserve_exact_fit_and_embedded_nul() {
        let (store, task) = empty_session();
        let exact = [
            "a".repeat(128 * 1024),
            "🌿".repeat(32 * 1024),
            "Before\0after".into(),
            String::new(),
        ];
        for content in &exact {
            store.message(&task.id, "assistant", content).unwrap();
        }
        let page = store.message_page(&task.id, None).unwrap();
        assert!(!page.has_older);
        for (message, original) in page.messages.iter().zip(&exact) {
            assert_eq!(&message.content, original);
        }
        store
            .message(&task.id, "assistant", &"a".repeat(128 * 1024 + 1))
            .unwrap();
        let page = store.message_page(&task.id, None).unwrap();
        assert_eq!(page.messages.last().unwrap().content.len(), 128 * 1024);
        assert!(page
            .messages
            .last()
            .unwrap()
            .content
            .contains("Message preview truncated"));
    }

    #[test]
    fn assistant_previews_bound_allocation_without_mutating_history() {
        let (store, task) = empty_session();
        for index in 0..101 {
            store
                .message(&task.id, "assistant", &format!("Earlier {index}"))
                .unwrap();
        }
        let originals = [
            "a".repeat(8 * 1024 * 1024),
            format!("🌿\0b{}", "🌿".repeat(2 * 1024 * 1024)),
        ];
        for content in &originals {
            store.message(&task.id, "assistant", content).unwrap();
        }
        let kind = crate::architect::internal_turns::CoordinationKind::WorkerReview;
        let coordination =
            crate::architect::internal_turns::encode(kind, &"\0".repeat(48 * 1024)).unwrap();
        assert!(coordination.len() > 128 * 1024);
        store
            .message(&task.id, "coordination", &coordination)
            .unwrap();
        let page = store.message_page(&task.id, None).unwrap();
        assert!(page.has_older);
        assert_eq!(page.messages.len(), 100);
        let marker = "\n\n[Message preview truncated at 128 KiB. The provider retains the complete conversation.]";
        for (message, original) in page
            .messages
            .iter()
            .rev()
            .skip(1)
            .take(2)
            .zip(originals.iter().rev())
        {
            assert_eq!(message.role, "assistant");
            assert!(message.content.len() <= 128 * 1024);
            assert!(message.content.ends_with(marker));
            assert!(original.starts_with(message.content.strip_suffix(marker).unwrap()));
            // The preview must not retain the full saved response allocation,
            // even with Unicode or embedded NUL in the stored reply.
            assert!(
                message.content.capacity() <= 2 * (128 * 1024 + 4),
                "retained {} bytes",
                message.content.capacity()
            );
            let saved: String = store
                .db
                .query_row(
                    "SELECT content FROM messages WHERE id=?1",
                    [message.id],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(&saved, original);
        }
        let internal = page.messages.last().unwrap();
        assert_eq!(internal.coordination_kind, Some(kind));
        assert_eq!(internal.content, "Reviewing worker results");
        let oldest = page.messages.first().unwrap().id;
        let earlier = store.message_page(&task.id, Some(oldest)).unwrap();
        assert!(!earlier.has_older);
        assert_eq!(earlier.messages.len(), 4);
        assert_eq!(earlier.messages.last().unwrap().id + 1, oldest);
    }

    #[test]
    fn transcript_pages_have_a_byte_budget_and_do_not_skip_history() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let p = store.add_project(&std::env::temp_dir()).unwrap();
        let s = store
            .create_session(&p.id, "claude", "default", "ask")
            .unwrap();
        for _ in 0..30 {
            store
                .message(&s.id, "assistant", &"é".repeat(100_000))
                .unwrap();
        }
        let page = store.message_page(&s.id, None).unwrap();
        assert!(page.has_older);
        let recent = page.messages;
        assert!(recent.iter().map(|m| m.content.len()).sum::<usize>() <= 2 * 1024 * 1024);
        assert!(recent.iter().all(|m| m.content.len() <= 128 * 1024));
        assert!(recent.len() < 30);
        let older = store.message_page(&s.id, Some(recent[0].id)).unwrap();
        assert_eq!(older.messages.last().unwrap().id + 1, recent[0].id);
        assert_eq!(older.messages.len() + recent.len(), 30);
        assert!(!older.has_older);
    }
    #[test]
    fn persists_resume_and_pages_messages_across_restart() {
        let dir = std::env::temp_dir().join(format!("pandacode-db-{}", id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test.db");
        let sid;
        {
            let store = Store::open(&path).unwrap();
            let p = store.add_project(&dir).unwrap();
            assert_eq!(store.add_project(&dir).unwrap().id, p.id);
            let s = store.create_session(&p.id, "codex", "", "ask").unwrap();
            sid = s.id;
            store.resume(&sid, "provider-session-1").unwrap();
            store.status(&sid, "running").unwrap();
            for i in 0..125 {
                store
                    .message(&sid, "assistant", &format!("message {i}"))
                    .unwrap();
            }
        }
        {
            let store = Store::open(&path).unwrap();
            let s = store.session(&sid).unwrap();
            assert_eq!(s.status, "interrupted");
            assert_eq!(s.resume_id.as_deref(), Some("provider-session-1"));
            let page = store.messages(&sid, None).unwrap();
            assert_eq!(page.len(), 100);
            assert_eq!(page[0].content, "message 25");
            let older = store.messages(&sid, Some(page[0].id)).unwrap();
            assert_eq!(older.len(), 25);
            assert_eq!(older[24].content, "message 24");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn rejects_unknown_providers_and_permission_modes() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let p = store.add_project(&std::env::temp_dir()).unwrap();
        assert!(store.create_session(&p.id, "shell", "", "ask").is_err());
        assert!(store
            .create_session(&p.id, "codex", "", "dangerously-bypass")
            .is_err());
        assert!(store.messages("missing", None).is_err());
    }

    #[test]
    fn all_approval_behaviors_persist_across_restart_and_harness_changes() {
        let dir = std::env::temp_dir().join(format!("pandacode-modes-{}", id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test.db");
        let mut sessions = Vec::new();
        {
            let store = Store::open(&path).unwrap();
            let project = store.add_project(&dir).unwrap();
            for provider in [
                "claude",
                "codex",
                "kimi",
                "glm",
                "opencode",
                "antigravity",
                "grok",
                "mimo",
                "alibaba",
                "pi",
                "deepseek",
                "commandcode",
                "cline",
                "kilo",
                "omp",
                "github-copilot",
                "muse",
                "devin",
                "zcode",
                "hermes",
                "cursor",
            ] {
                for mode in ["ask", "auto", "plan", "full"] {
                    let session = store
                        .create_session(&project.id, provider, "default", mode)
                        .unwrap();
                    sessions.push((session.id, provider, mode));
                }
            }
        }
        {
            let store = Store::open(&path).unwrap();
            for (sid, provider, mode) in sessions {
                assert_eq!(store.session(&sid).unwrap().mode, mode);
                assert_eq!(
                    store
                        .configure(&sid, provider, "other-model", None)
                        .unwrap()
                        .mode,
                    mode
                );
                let next_provider = if provider == "codex" {
                    "claude"
                } else {
                    "codex"
                };
                assert_eq!(
                    store
                        .configure(&sid, next_provider, "default", None)
                        .unwrap()
                        .mode,
                    mode
                );
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn approval_behavior_cannot_change_during_a_running_turn() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let project = store.add_project(&std::env::temp_dir()).unwrap();
        let session = store
            .create_session(&project.id, "codex", "default", "ask")
            .unwrap();
        for status in ["running", "waiting"] {
            store.status(&session.id, status).unwrap();
            assert!(store
                .update(
                    &session.id,
                    Some("New title".into()),
                    None,
                    None,
                    Some("full".into())
                )
                .unwrap_err()
                .contains("Stop the agent"));
            let unchanged = store.session(&session.id).unwrap();
            assert_eq!(unchanged.mode, "ask");
            assert_eq!(unchanged.title, "New conversation");
            store
                .update(&session.id, Some("Renamed task".into()), None, None, None)
                .unwrap();
            store
                .update(
                    &session.id,
                    Some("New conversation".into()),
                    None,
                    None,
                    None,
                )
                .unwrap();
        }
        store.status(&session.id, "idle").unwrap();
        store
            .update(&session.id, None, None, None, Some("plan".into()))
            .unwrap();
        assert_eq!(store.session(&session.id).unwrap().mode, "plan");
        assert!(store
            .update(&session.id, None, None, None, Some("invalid".into()))
            .is_err());
        assert_eq!(store.session(&session.id).unwrap().mode, "plan");
    }
}
