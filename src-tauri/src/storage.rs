use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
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

// Links stored under the legacy '' repo key belong to whichever folder is
// primary, so moving the primary is refused while any of them exist.
const PRIMARY_LINKS_REFUSAL: &str =
    "This project has tasks with linked GitHub items. Settle them before changing the primary folder.";


#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    /// The folder name; never changed by a display name.
    pub name: String,
    pub path: String,
    /// A custom name shown only in the app, keyed by project id. `None` uses `name`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// When the project was added, as an increasing number (its rowid): the sidebar's Added sort.
    pub added_order: i64,
}
/// The longest custom project name accepted by `rename_project`; keep it equal to
/// `MAX_PROJECT_DISPLAY_NAME` in src/project-title.ts.
pub const MAX_PROJECT_DISPLAY_NAME: usize = 80;

/// Trims a typed project name. Empty or whitespace-only clears it; control characters and
/// names longer than [`MAX_PROJECT_DISPLAY_NAME`] code points are refused.
pub(crate) fn normalize_project_display_name(name: &str) -> Result<Option<String>> {
    let name = name.trim();
    if name.is_empty() {
        return Ok(None);
    }
    if name.chars().any(char::is_control) {
        return Err("A project name cannot contain control characters.".into());
    }
    if name.chars().count() > MAX_PROJECT_DISPLAY_NAME {
        return Err(format!("A project name can be at most {MAX_PROJECT_DISPLAY_NAME} characters."));
    }
    Ok(Some(name.to_owned()))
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
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unreadable_fields: Vec<&'static str>,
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
/// One folder of a multi-folder project; `projects.path` always equals the primary row's path.
#[derive(Clone, Debug, PartialEq)]
pub struct Folder {
    pub path: String,
    pub position: i64,
    pub is_primary: bool,
}
/// A task's working folder: the project folder itself, or a checkout recorded for it.
#[derive(Clone, Debug, PartialEq)]
pub struct RepoFolder {
    pub path: PathBuf,
    pub label: String,
    pub is_primary: bool,
    pub worktree: Option<PathBuf>,
    pub branch: Option<String>,
}
/// Folder display names: the basename, parent-qualified only where basenames
/// collide, with as many parent levels as the collision needs (`/a/john/x` and
/// `/b/john/x` stay `john/x`; a shared parent grows another level).
pub fn folder_labels(paths: &[PathBuf]) -> Vec<String> {
    let base = |p: &Path| {
        p.file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| p.to_string_lossy().to_string())
    };
    // The last `levels` components joined with '/', fewer when the path is shorter.
    let qualified = |p: &Path, levels: usize| -> String {
        let mut parts = vec![base(p)];
        let mut parent = p.parent();
        while parts.len() < levels {
            match parent {
                Some(ancestor) if !ancestor.as_os_str().is_empty() => {
                    parts.push(base(ancestor));
                    parent = ancestor.parent();
                }
                _ => break,
            }
        }
        parts.reverse();
        parts.join("/")
    };
    let basenames: Vec<String> = paths.iter().map(|p| base(p)).collect();
    let mut counts: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for name in &basenames {
        *counts.entry(name.as_str()).or_insert(0) += 1;
    }
    paths
        .iter()
        .enumerate()
        .map(|(index, p)| {
            if counts[basenames[index].as_str()] <= 1 {
                return basenames[index].clone();
            }
            // Grow parent levels until this spelling differs from every other
            // colliding path's; the common case settles at one level.
            let mut levels = 1;
            loop {
                let label = qualified(p, levels + 1);
                if paths.iter().enumerate().all(|(other, q)| {
                    other == index
                        || counts[basenames[other].as_str()] <= 1
                        || basenames[other] != basenames[index]
                        || qualified(q, levels + 1) != label
                }) {
                    return label;
                }
                levels += 1;
                if levels + 1 > p.components().count() {
                    return label;
                }
            }
        })
        .collect()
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

/// A saved error row's `turn_failure` envelope (version 1, lib.rs `turn_failure_content`):
/// a classified failure's text with its class and sign-in command. `None` for a plain row.
pub(crate) fn turn_failure_envelope(content: &str) -> Option<serde_json::Value> {
    if !content.trim_start().starts_with('{') {
        return None;
    }
    serde_json::from_str::<serde_json::Value>(content)
        .ok()
        .filter(|value| value["type"] == "turn_failure" && value["version"] == 1 && value["text"].is_string())
}

/// A saved error row as text for readers outside the desktop thread (Connect, Jev, bot
/// failover): a classified failure's envelope unwraps to its text; a plain row is its text.
pub(crate) fn error_text(content: &str) -> std::borrow::Cow<'_, str> {
    match turn_failure_envelope(content) {
        Some(envelope) => std::borrow::Cow::Owned(envelope["text"].as_str().unwrap_or_default().to_owned()),
        None => std::borrow::Cow::Borrowed(content),
    }
}

/// The last turn of a task that failed (`last_failed_turn`, for `retry_last_turn`): its saved
/// prompt row and text, the error row that failed it, and the failure class that row carries.
#[derive(Clone, Debug, PartialEq)]
pub struct LastFailedTurn {
    /// The saved user row of the failed turn.
    pub message_id: i64,
    /// What that row says (what a fresh-session retry sends again).
    pub text: String,
    /// The error row that failed the turn.
    pub error_id: i64,
    /// The failure class saved on the row ("auth" | "transient"); `None` is an unclassified
    /// error, which offers a plain Retry.
    pub failure: Option<String>,
    /// For an auth failure, the harness's sign-in command.
    pub login_command: Option<String>,
}

pub struct Store {
    pub db: Connection,
    pub path: PathBuf,
    pub(crate) bot_startup_recovery: std::cell::OnceCell<Result<()>>,
    /// Tasks this open marked `restart_interrupted` (running or waiting when the previous
    /// process ended, and not stopped by the user). The crash notice reads it.
    pub restart_interrupted: usize,
    /// The v38 trackers this open may use, disabled on all newer schemas. A runtime loss of
    /// `architect_team_meta` is tracked separately in `team_trackers_disabled`.
    trackers_usable: bool,
    /// Set at runtime when this process finds `architect_team_meta` gone (another build's repair
    /// on the same data folder): team reads fall back to the snapshots until the next open.
    team_trackers_disabled: AtomicBool,
    model_audit_usable: bool,
    strata_cursor: Arc<AtomicUsize>,
}
type Result<T> = std::result::Result<T, String>;
/// The WAL size limit (64 MiB) after a reset, set by `Store::open`.
macro_rules! journal_size_limit_pragma {
    () => {
        "PRAGMA journal_size_limit=67108864;"
    };
}
/// `Store::open`'s prepared-statement cache: room for every `prepare_cached` statement.
const STMT_CACHE_CAPACITY: usize = 256;
/// `Store::open_read_only`'s page cache (4 MiB) and in-memory temp storage.
const READ_ONLY_PRAGMAS: &str = "PRAGMA cache_size=-4096; PRAGMA temp_store=MEMORY;";
mod display;
pub(crate) use display::{ListedProject, ProjectList};
pub use display::RemoteDevice;
mod helpers;
mod messages;
pub(crate) use messages::ListedMessagePage;
pub(crate) mod model_audit;
mod pandaos_lock;
mod project_icons;
mod queued_unattended;
mod schema_v38;
mod sessions;
mod sql;
// Opt-in sidecar API. v37 continues to own all historical payloads.
pub(crate) mod strata_guardian;
mod subagents;
pub(crate) use subagents::ListedChildRow;
use helpers::{recover_after_restart, set_steady_storage_pragmas, tracked_recovery};
pub(crate) use helpers::with_migration_pragmas;
pub(crate) use sql::active_goal_pred;
pub(crate) use helpers::{
    resolve_workspace_root, run_savepoint, serialize_subagent, ImmediateTxError, RollbackGuard,
};
use schema_v38::{log_slow_upgrade, repair_v38_objects, upgrade_v38};
use sql::{BASE_SCHEMA, LEGACY_PROMPT_CUTOFF_SCAN_SQL, LEGACY_PROMPT_CUTOFF_SQL, SIDEBAR_ORDER};
// `storage_bench` (test-only) reads these.
#[cfg(test)]
pub(crate) use schema_v38::{
    V38_BOT_INDEXES, V38_SCHEMA_INDEXES, V38_TRACKER_INDEXES, V38_TRACKER_TABLES,
    V38_TRACKER_TRIGGERS,
};
/// The newest `PRAGMA user_version`. Hot-query indexes, trackers and the multi-folder
/// tables are additive at version 37 so releases through v0.3.194 can still open the database.
pub const SCHEMA_VERSION: i64 = 37;
/// Most error rows one dismiss call may remove; the same limit as `DISMISS_BATCH` in src/thread-errors.ts (keep the two equal).
pub const MAX_DISMISS_ERROR_IDS: usize = 500;
/// The error every lookup of a task that has no row returns.
pub(crate) const SESSION_NOT_FOUND: &str = "Conversation not found.";
pub(crate) const LOCAL_ON_CLOUD_ERROR: &str =
    "Local models run on this computer and cannot be used on a cloud task.";

const DOCK_CANDIDATE_FILTER: &str = "WHERE draft IS NOT 1
    AND NOT EXISTS (SELECT 1 FROM architect_workers WHERE session_id=sessions.id)
    AND id IN (
        SELECT id FROM sessions WHERE status IN ('running','waiting')
        UNION ALL
        SELECT session_id FROM architect_team_meta WHERE status IN ('running','waiting')
        UNION ALL
        SELECT value FROM json_each(?1)
    )";

const DOCK_CANDIDATE_FALLBACK_FILTER: &str = "WHERE draft IS NOT 1
    AND NOT EXISTS (SELECT 1 FROM architect_workers WHERE session_id=sessions.id)
    AND id IN (
        SELECT id FROM sessions WHERE status IN ('running','waiting')
        UNION ALL
        SELECT session_id FROM architect_teams WHERE json_valid(content) AND json_extract(content,'$.status') IN ('running','waiting')
        UNION ALL
        SELECT value FROM json_each(?1)
    )";

/// The connection-local guard covers direct provider updates from team and
/// session code. Install it when the store contains its first task.
pub(crate) fn protect_cloud_provider_updates(db: &Connection) -> Result<()> {
    db.execute_batch(&format!(
        "CREATE TEMP TRIGGER IF NOT EXISTS local_provider_requires_local_task
           BEFORE UPDATE OF provider, cloud ON main.sessions
           WHEN NEW.provider = 'local' AND NEW.cloud IS NOT NULL
           BEGIN SELECT RAISE(ABORT, '{LOCAL_ON_CLOUD_ERROR}'); END;"
    )).map_err(|error| error.to_string())
}
/// The `architect_teams` triggers that hard-reference `architect_team_meta`. A repair run by
/// another PandaCode build on the same data folder can drop the table and leave these behind;
/// `architect::write_snapshot` drops them so team saves keep working until the next open.
pub(crate) const TEAM_META_TRIGGERS: [&str; 3] = [
    "architect_team_meta_insert",
    "architect_team_meta_update_clear",
    "architect_team_meta_update_sync",
];

/// Stored paths canonicalized per launch lookup at most (`launch_project_at`).
const LAUNCH_CANDIDATES: usize = 64;

/// Whether `column` holds the launch folder (?1, ?2) or a path ending in one of its names (?3..?6).
fn launch_path_match(column: &str) -> String {
    format!("({column} IN (?1,?2) OR substr({column},-length(?3))=?3 OR substr({column},-length(?4))=?4 OR substr({column},-length(?5))=?5 OR substr({column},-length(?6))=?6)")
}

/// `launch_project_at`'s task-worktree candidates: walks only the `sessions_worktree` partial
/// index (tasks with a worktree), never every task.
fn launch_worktrees_sql() -> String {
    format!("SELECT DISTINCT p.id,p.path,s.worktree_path FROM sessions s JOIN projects p ON p.id=s.project_id WHERE s.worktree_path IS NOT NULL AND {} ORDER BY s.worktree_path IN (?1,?2) DESC,p.id LIMIT {LAUNCH_CANDIDATES}", launch_path_match("s.worktree_path"))
}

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

/// Verify one stripe per idle tick. Never create the directory or hold its
/// writer lock between ticks.
pub(crate) fn scrub_strata_sidecar_at(dir: &Path, cursor: &AtomicUsize) {
    let result = strata_guardian::Strata::open_existing(dir)
        .and_then(|mut sidecar| sidecar.scrub_next(cursor));
    match result {
        Ok(Some(repair)) => eprintln!(
            "Strata repaired {:?} ({}) damaged copy: {:?}", repair.path, repair.cause, repair.damaged
        ),
        Err(e) if !matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::WouldBlock) =>
            eprintln!("Strata idle scrub failed: {e}"),
        _ => {}
    }
}

impl Store {
    /// Launch lookups must never migrate or repair the database behind the live Store.
    pub(crate) fn open_read_only(path: &Path) -> Result<Self> {
        let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| e.to_string())?;
        db.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|e| e.to_string())?;
        db.execute_batch(READ_ONLY_PRAGMAS).map_err(|e| e.to_string())?;
        schema_v38::register_recovery_utf8(&db).map_err(|e| e.to_string())?;
        let version: i64 = db
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if version < SCHEMA_VERSION {
            return Err(format!("Database schema {version} is older than {SCHEMA_VERSION}; open PandaCode to migrate it."));
        }
        Ok(Self {
            db,
            path: path.into(),
            bot_startup_recovery: Default::default(),
            restart_interrupted: 0,
            trackers_usable: false,
            team_trackers_disabled: AtomicBool::new(false),
            model_audit_usable: false,
            strata_cursor: Default::default(),
        })
    }

    /// Whether `architect_team_meta` (else `architect_teams`) answers team status queries.
    pub(crate) fn team_meta_usable(&self) -> bool {
        self.trackers_usable && !self.team_trackers_disabled.load(Ordering::Relaxed)
    }

    /// Stops this process from reading or writing `architect_team_meta`: another build's repair
    /// dropped the table, and `repair_v38_objects` rebuilds it at the next open.
    pub(crate) fn disable_team_trackers(&self) {
        self.team_trackers_disabled.store(true, Ordering::Relaxed);
    }

    /// Writes a team snapshot into `architect_teams`; `architect_team_meta` triggers sync its status.
    #[cfg(test)]
    pub(crate) fn save_team(&self, sid: &str, content: &str, _status: &str) -> Result<()> {
        self.db
            .prepare_cached("INSERT INTO architect_teams(session_id,content) VALUES(?1,?2) ON CONFLICT(session_id) DO UPDATE SET content=excluded.content")
            .and_then(|mut query| query.execute(params![sid, content]))
            .map(|_| ())
            .map_err(|e| e.to_string())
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
        let matches = launch_path_match;
        let params = rusqlite::params![exact, resolved, a, b, c, d];
        let mut stmt = self.db.prepare(&launch_worktrees_sql()).map_err(|e| e.to_string())?;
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

    /// Best-effort idle maintenance. Never wait for a writer, enter a caller's
    /// transaction, or analyze a newer schema installed by another build.
    pub fn optimize_planner_stats(&self) {
        if !self.trackers_usable || !self.db.is_autocommit() {
            return;
        }
        let setting = |name| self.db.pragma_query_value(None, name, |row| row.get::<_, i64>(0));
        let (Ok(timeout), Ok(limit)) = (setting("busy_timeout"), setting("analysis_limit")) else {
            return;
        };
        if self.db.busy_timeout(std::time::Duration::ZERO).is_err() {
            return;
        }
        let _ = self.in_transaction_immediate(|| {
            if setting("user_version").map_err(|e| e.to_string())? == SCHEMA_VERSION {
                self.db.execute_batch("PRAGMA analysis_limit=400; PRAGMA optimize;")
                    .map_err(|e| e.to_string())?;
            }
            Ok(())
        });
        let _ = self.db.execute_batch(&format!("PRAGMA analysis_limit={limit}; PRAGMA busy_timeout={timeout};"));
    }

    /// Capture only the target. Filesystem IO must wait until both the store
    /// and agent registry locks have been released.
    pub(crate) fn strata_sidecar_target(&self) -> Option<(PathBuf, Arc<AtomicUsize>)> {
        if !self.trackers_usable || !self.db.is_autocommit() || self.db.path().is_none_or(str::is_empty) {
            return None;
        }
        Some((self.path.with_added_extension("strata"), self.strata_cursor.clone()))
    }

    /// Checkpoints available WAL frames and releases unpinned pager pages, keeping cached statements.
    pub(crate) fn release_memory(&self) -> rusqlite::Result<()> {
        use rusqlite::ErrorCode::{DatabaseBusy, DatabaseLocked};

        self.optimize_planner_stats();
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
        Self::open_with_before_recovery(path, || {})
    }

    fn open_with_before_recovery(path: &Path, before_recovery: impl FnOnce()) -> Result<Self> {
        let mut db = Connection::open(path).map_err(|e| e.to_string())?;
        schema_v38::register_recovery_utf8(&db).map_err(|e| e.to_string())?;
        db.set_prepared_statement_cache_capacity(STMT_CACHE_CAPACITY);
        db.execute_batch(concat!("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON; PRAGMA synchronous=NORMAL; PRAGMA mmap_size=0; ", journal_size_limit_pragma!())).map_err(|e| e.to_string())?;
        set_steady_storage_pragmas(&db)?;
        let mut version = db.pragma_query_value(None, "user_version", |row| row.get(0)).map_err(|e| e.to_string())?;
        if version < SCHEMA_VERSION {
            version = Self::migrate(&db)?;
        }
        // A core repair error must stop this open before recovery can use stale trackers.
        repair_v38_objects(&mut db, version)?;
        pandaos_lock::ensure_install_lock_columns(&mut db, path)?;
        queued_unattended::ensure_column(&mut db)?;
        // The schedule agent pin (#496) is additive like the version 38 objects:
        // `user_version` stays at 37, and every read-write open adds the columns an
        // older database lacks.
        if version <= SCHEMA_VERSION {
            crate::schedules::ensure_agent_columns(&mut db)?;
        }
        before_recovery();
        let (restart_interrupted, recovery_version, model_audit_usable) = recover_after_restart(&mut db)?;
        let has_sessions: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions)", [], |row| row.get(0),
        ).map_err(|error| error.to_string())?;
        // A newer schema opens without DDL, temp objects included; writes install the guard later.
        if has_sessions && recovery_version <= SCHEMA_VERSION {
            protect_cloud_provider_updates(&db)?;
        }
        let store = Self {
            db,
            path: path.to_path_buf(),
            bot_startup_recovery: Default::default(),
            restart_interrupted,
            trackers_usable: recovery_version <= SCHEMA_VERSION,
            team_trackers_disabled: AtomicBool::new(false),
            model_audit_usable,
            strata_cursor: Default::default(),
        };
        tracked_recovery(&store.db, recovery_version, "team library", |_| crate::architect::profiles::initialize(&store))?;
        tracked_recovery(&store.db, recovery_version, "archived tasks", |_| store.settle_archived())?;
        Ok(store)
    }

    fn migrate(db: &Connection) -> Result<i64> {
        // One transactional backfill, using the existing session/message
        // index. Listing tasks subsequently reads only session metadata.
        with_migration_pragmas(db, true, || {
            let migration = rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)
                .map_err(|e| e.to_string())?;
            // Another app instance may have migrated while this one waited.
            let version: i64 = migration
                .pragma_query_value(None, "user_version", |row| row.get(0))
                .map_err(|e| e.to_string())?;
            if version < SCHEMA_VERSION {
                migration.execute_batch(BASE_SCHEMA).map_err(|e| e.to_string())?;
            }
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
                  PRAGMA user_version=36;").map_err(|e|e.to_string())?;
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
            let upgrade_started = (version < SCHEMA_VERSION).then(std::time::Instant::now);
            if upgrade_started.is_some() {
                upgrade_v38(&migration)?;
            }
            migration.commit().map_err(|e| e.to_string())?;
            if let Some(started) = upgrade_started {
                log_slow_upgrade(started);
            }
            Ok(version.max(SCHEMA_VERSION))
        })
    }

    /// Stamps teams still eligible for legacy coordination prompt classification.
    fn record_legacy_prompt_cutoff(db: &Connection, team_meta: bool) -> Result<()> {
        let sql = if team_meta { LEGACY_PROMPT_CUTOFF_SQL } else { LEGACY_PROMPT_CUTOFF_SCAN_SQL };
        db.execute_batch(sql).map_err(|e| e.to_string())
    }

    fn backfill_legacy_prompt_activity(db: &Connection) -> Result<()> {
        db.execute_batch(LEGACY_PROMPT_CUTOFF_SCAN_SQL).map_err(|e| e.to_string())?;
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
    pub(crate) fn add_canonical_project(&self, path: &Path) -> Result<Project> {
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
                "SELECT id,name,path,display_name,rowid FROM projects WHERE path=?1",
                [path_str],
                |r| {
                    Ok(Project {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        path: r.get(2)?,
                        display_name: r.get(3)?,
                        added_order: r.get(4)?,
                    })
                },
            )
            .map_err(|e| e.to_string())
    }

    pub(crate) fn prepare_project_relink(path: &Path) -> Result<(PathBuf, PathBuf)> {
        if !path.is_absolute() {
            return Err("Choose an absolute folder path.".into());
        }
        let path = path
            .canonicalize()
            .map_err(|e| format!("Cannot open folder: {e}"))?;
        if !path.is_dir() {
            return Err("Choose a folder.".into());
        }
        let chats = crate::chats::root();
        let chats = chats.canonicalize().unwrap_or(chats);
        Ok((path, chats))
    }

    pub(crate) fn relink_canonical_project(
        &self,
        project_id: &str,
        path: &Path,
        chats: &Path,
    ) -> Result<Project> {
        let project = self.project(project_id)?;
        // Chat folders are PandaCode-managed and cannot be relinked.
        if Path::new(&project.path).parent() == Some(chats) || path.starts_with(chats) {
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
    /// Narrow candidate query for the Running agents dock: only sessions whose SQLite status is
    /// running/waiting, whose architect team is active, or whose id is in `running_ids`.
    /// Preserves sidebar ordering without loading idle rows or `task_links`.
    pub(crate) fn dock_candidate_sessions(&self, running_ids: &[&str]) -> Result<Vec<Session>> {
        let running_json = serde_json::to_string(running_ids).map_err(|e| e.to_string())?;
        let filter = if self.team_meta_usable() {
            DOCK_CANDIDATE_FILTER
        } else {
            DOCK_CANDIDATE_FALLBACK_FILTER
        };
        let mut stmt = self.db.prepare_cached(&format!(
            "SELECT id,project_id,title,provider,model,mode,status,created_at,updated_at,archived,resume_id,last_response_at,worktree_path,reasoning_effort,context_used_tokens,context_window,task_stage,CASE WHEN typeof(task_description)='text' THEN substr(task_description,1,512) ELSE task_description END,completed_at,goal_state,codex_settings,worktree_branch,last_prompt_at,pinned,sidebar_order,draft,limited_at,limited_until,resume_at_reset,remote_device,cloud \
             FROM sessions {filter} \
             ORDER BY {SIDEBAR_ORDER} LIMIT 500"
        )).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([running_json], display::session)
            .map_err(|e| e.to_string())?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())
    }

    pub(crate) fn session_preview(&self, sid: &str) -> Result<Session> {
        let mut session = self
            .db
            .prepare_cached(
                "SELECT id,project_id,title,provider,model,mode,status,created_at,updated_at,archived,resume_id,last_response_at,worktree_path,reasoning_effort,context_used_tokens,context_window,task_stage,CASE WHEN typeof(task_description)='text' THEN substr(task_description,1,512) ELSE task_description END,completed_at,goal_state,codex_settings,worktree_branch,last_prompt_at,pinned,sidebar_order,draft,limited_at,limited_until,resume_at_reset,remote_device,cloud FROM sessions WHERE id=?1",
            )
            .and_then(|mut statement| statement.query_row([sid], display::session))
            .optional()
            .map_err(|e| e.to_string())?
            .ok_or_else(|| String::from(SESSION_NOT_FOUND))?;
        self.attach_links(std::slice::from_mut(&mut session))?;
        Ok(session)
    }

    pub fn discard_empty_drafts_before(&self, cutoff: i64) -> Result<usize> {
        self.db.execute("DELETE FROM sessions WHERE draft=1 AND created_at<?1 AND NOT EXISTS(SELECT 1 FROM messages WHERE session_id=sessions.id) AND id NOT IN (SELECT session_id FROM architect_workers) AND id NOT IN (SELECT parent_session_id FROM architect_workers)", [cutoff]).map_err(|e| e.to_string())
    }

    /// All published Full-access tasks that run on this computer, including workers hidden
    /// from the sidebar and archived tasks (they can be unarchived and resumed). Cloud
    /// tasks are left out: their agent runs on the cloud machine, which after its first
    /// upload receives only commits from the local mirror worktree, never uncommitted files
    /// such as a new comment pin.
    pub(crate) fn full_mode_sessions(&self) -> Result<Vec<(String, String, Option<String>)>> {
        let mut statement = self
            .db
            .prepare("SELECT id, project_id, worktree_path FROM sessions WHERE mode = 'full' AND draft = 0 AND cloud IS NULL")
            .map_err(|e| e.to_string())?;
        let rows = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .map_err(|e| e.to_string())?;
        rows.collect::<rusqlite::Result<_>>()
            .map_err(|e| e.to_string())
    }

    pub(crate) fn attach_canonical_worktree(
        &self,
        sid: &str,
        path: &Path,
        branch: &str,
    ) -> Result<Session> {
        crate::terminal::refuse_live_harness(sid)?;
        let transaction = self.db.unchecked_transaction().map_err(|e| e.to_string())?;
        let changed = transaction.execute(
            "UPDATE sessions SET worktree_path=?2,worktree_branch=?3,updated_at=?4 WHERE id=?1 AND worktree_path IS NULL AND resume_id IS NULL AND status NOT IN ('running','waiting') AND NOT EXISTS (SELECT 1 FROM messages WHERE session_id=?1)",
            params![sid, path.to_string_lossy(), branch, now()],
        ).map_err(|e| e.to_string())?;
        if changed == 0 {
            return Err("This conversation already started. Create a new task in a worktree instead.".into());
        }
        // The project's primary folder is pinned (a session_repos row for the
        // checkout) in the same transaction, so a later primary change cannot
        // relabel the attached task.
        let project_id: String = transaction
            .query_row("SELECT project_id FROM sessions WHERE id=?1", [sid], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if let Some(primary) = self
            .project_folders(&project_id)?
            .into_iter()
            .find(|folder| folder.is_primary)
        {
            self.set_session_repo(sid, Path::new(&primary.path), Some(path), Some(branch))?;
        }
        transaction.commit().map_err(|e| e.to_string())?;
        self.session(sid)
    }

    #[cfg(test)]
    pub(crate) fn set_cloud_json_for_test(&self, session_id: &str, json: &str) {
        self.db
            .execute(
                "UPDATE sessions SET cloud=?2 WHERE id=?1",
                rusqlite::params![session_id, json],
            )
            .unwrap();
    }

    pub(crate) fn resolve_workspace_paths(
        (project_path, worktree): (PathBuf, Option<PathBuf>),
    ) -> Result<PathBuf> {
        resolve_workspace_root(project_path, worktree)
    }

    pub(crate) fn create_canonical_worktree_session(
        &self,
        source: &Session,
        path: &Path,
        branch: Option<&str>,
    ) -> Result<Session> {
        self.project(&source.project_id)?;
        protect_cloud_provider_updates(&self.db)?;
        let sid = id();
        let t = now();
        self.db.execute("INSERT INTO sessions(id,project_id,title,provider,model,mode,status,created_at,updated_at,worktree_path,reasoning_effort,worktree_branch,title_origin)
            VALUES (?1,?2,'New conversation',?3,?4,?8,'idle',?5,?5,?6,?7,?9,'auto')",
            params![sid,source.project_id,source.provider,source.model,t,path.to_string_lossy(),source.reasoning_effort,source.mode,branch])
            .map_err(|e| e.to_string())?;
        self.session(&sid)
    }
}

/// `missing_sessions` input limits (the `sessions_missing` IPC).
pub const MAX_MISSING_IDS: usize = 2000;
pub const MAX_MISSING_ID_CHARS: usize = 128;

#[cfg(test)]
#[path = "storage_sidebar_tests.rs"]
mod sidebar_tests;

#[cfg(test)]
mod tests_damaged_reads;
#[cfg(test)]
mod tests_messages;
#[cfg(test)]
mod tests_project_icons;
#[cfg(test)]
mod tests_migrations;
#[cfg(test)]
mod tests_sessions;
#[cfg(test)]
mod tests_subagents;
#[cfg(test)]
mod tests_upgrade_safety;

#[cfg(test)]
mod ademark_tests {
    use super::*;

    #[test]
    fn release_optimizes_used_indexes_only_on_supported_writable_schema() {
        let directory = std::env::temp_dir().join(format!("pandacode-stats-{}", id()));
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("store.sqlite");
        let store = Store::open(&path).unwrap();
        store.db.execute_batch(
            "PRAGMA busy_timeout=123; PRAGMA analysis_limit=77;
             CREATE TABLE planner_probe(value INTEGER);
             CREATE INDEX planner_index ON planner_probe(value);
             INSERT INTO planner_probe VALUES(1),(2),(3);
             SELECT * FROM planner_probe WHERE value=2;"
        ).unwrap();
        let reader = Store::open_read_only(&path).unwrap();
        reader.optimize_planner_stats();
        drop(reader);
        store.db.pragma_update(None, "user_version", SCHEMA_VERSION + 1).unwrap();
        store.optimize_planner_stats();
        let pragma = |name| store.db.pragma_query_value(None, name, |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(pragma("user_version"), SCHEMA_VERSION + 1);
        let stats = || store.db.query_row("SELECT COUNT(*) FROM sqlite_stat1 WHERE idx='planner_index'", [], |r| r.get::<_, i64>(0));
        assert_eq!(stats().unwrap_or(0), 0);
        store.db.pragma_update(None, "user_version", SCHEMA_VERSION).unwrap();
        store.release_memory().unwrap();
        assert_eq!(stats().unwrap(), 1);
        assert_eq!(pragma("user_version"), SCHEMA_VERSION);
        assert_eq!(pragma("analysis_limit"), 77);
        assert_eq!(pragma("busy_timeout"), 123);
        drop(store);
        std::fs::remove_dir_all(directory).unwrap();
    }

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
        let cache_before: i64 = store
            .db
            .pragma_query_value(None, "cache_size", |row| row.get(0))
            .unwrap();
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
        let cache_after: i64 = store
            .db
            .pragma_query_value(None, "cache_size", |row| row.get(0))
            .unwrap();
        assert_eq!(cache_after, cache_before);
        drop(store);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn dock_candidates_use_active_indexes_and_preserve_sidebar_order() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let project = store.add_project(&std::env::temp_dir()).unwrap();
        let task = store.create_session(&project.id, "claude", "sonnet", "auto").unwrap();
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
            r#"INSERT INTO architect_teams(session_id,content) VALUES('idle-4','{"status":"running"}')"#,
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
        assert!(plan.iter().any(|step| step.contains("architect_team_meta_status")), "{plan:?}");
        assert!(plan.iter().any(|step| step.contains("SEARCH sessions") && step.contains("(id=?)")), "{plan:?}");
        assert!(!plan.iter().any(|step| step.starts_with("SCAN sessions")), "{plan:?}");
    }
}

#[cfg(test)]
#[path = "storage_folder_tests.rs"]
mod folder_tests;

#[cfg(test)]
#[path = "storage_identity_tests.rs"]
mod identity_tests;
