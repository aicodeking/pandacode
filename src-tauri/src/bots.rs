//! Bots: named, always-on agents that live in PandaCode and can be reached from the
//! desktop app, a local web page and chat channels (docs/bots.md). Each bot owns a
//! workspace project; each conversation with it is an ordinary PandaCode task, so
//! harness runs, approvals, the queue and history work unchanged.

mod brief;
pub(crate) mod channels;
pub(crate) mod failover;
pub(crate) mod gateway;
pub(crate) mod guard;
pub(crate) mod schedule;
pub(crate) mod shared_channels;
mod secrets;
#[cfg(test)]
mod tests;
pub(crate) mod tools;

use crate::{storage::Store, AppState, Result};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;
use tauri::{Emitter, Manager, State};

macro_rules! bots_table {
    () => { "
CREATE TABLE IF NOT EXISTS bots(
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  role TEXT NOT NULL DEFAULT '',
  instructions TEXT NOT NULL DEFAULT '',
  goals TEXT NOT NULL DEFAULT '',
  soul TEXT NOT NULL DEFAULT '',
  avatar TEXT NOT NULL DEFAULT '',
  project_id TEXT NOT NULL REFERENCES projects(id),
  provider TEXT NOT NULL,
  model TEXT NOT NULL,
  mode TEXT NOT NULL,
  heartbeat_minutes INTEGER NOT NULL DEFAULT 0 CHECK(heartbeat_minutes >= 0),
  next_heartbeat_at INTEGER,
  paused INTEGER NOT NULL DEFAULT 0 CHECK(paused IN (0,1)),
  memory_version INTEGER NOT NULL DEFAULT 0,
  notify_channel_id TEXT,
  notify_thread TEXT,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  color TEXT NOT NULL DEFAULT '',
  reasoning_effort TEXT NOT NULL DEFAULT '',
  backup_models TEXT NOT NULL DEFAULT '[]' CHECK(json_valid(backup_models)),
  fallback_mode TEXT NOT NULL DEFAULT 'ask',
  notify INTEGER NOT NULL DEFAULT 1 CHECK(notify IN (0,1)),
  while_working TEXT NOT NULL DEFAULT 'queue',
  show_plan INTEGER NOT NULL DEFAULT 0 CHECK(show_plan IN (0,1)),
  skills TEXT NOT NULL DEFAULT '[]' CHECK(json_valid(skills)),
  mcp TEXT NOT NULL DEFAULT '[]' CHECK(json_valid(mcp)));"
    };
}

macro_rules! bot_tasks_table {
    () => { "
CREATE TABLE IF NOT EXISTS bot_tasks(
  session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
  bot_id TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
  brief_version INTEGER NOT NULL DEFAULT -1);"
    };
}

macro_rules! schema_tables {
    () => {
        concat!(bots_table!(), "
CREATE TABLE IF NOT EXISTS bot_memories(
  id TEXT PRIMARY KEY,
  bot_id TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
  content TEXT NOT NULL,
  source TEXT NOT NULL CHECK(source IN ('user','bot')),
  created_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS bot_threads(
  bot_id TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
  channel_id TEXT NOT NULL,
  external_id TEXT NOT NULL,
  session_id TEXT NOT NULL UNIQUE REFERENCES sessions(id) ON DELETE CASCADE,
  brief_version INTEGER NOT NULL DEFAULT -1,
  updated_at INTEGER NOT NULL,
  PRIMARY KEY(bot_id,channel_id,external_id));
CREATE TABLE IF NOT EXISTS bot_detached_threads(
  session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
  bot_id TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS bot_activity(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  bot_id TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
  kind TEXT NOT NULL,
  summary TEXT NOT NULL,
  detail TEXT NOT NULL DEFAULT '{}' CHECK(json_valid(detail)),
  at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS bot_schedules(
  id TEXT PRIMARY KEY,
  bot_id TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
  title TEXT NOT NULL,
  prompt TEXT NOT NULL,
  kind TEXT NOT NULL CHECK(kind IN ('once','interval','daily','weekdays')),
  interval_minutes INTEGER,
  time_of_day TEXT,
  next_run_at INTEGER,
  last_run_at INTEGER,
  enabled INTEGER NOT NULL DEFAULT 1 CHECK(enabled IN (0,1)),
  created_by TEXT NOT NULL CHECK(created_by IN ('user','bot')),
  created_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS bot_channels(
  id TEXT PRIMARY KEY,
  bot_id TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
  kind TEXT NOT NULL CHECK(kind IN ('web','telegram','slack','discord','whatsapp','bridge')),
  label TEXT NOT NULL DEFAULT '',
  config TEXT NOT NULL DEFAULT '{}' CHECK(json_valid(config)),
  enabled INTEGER NOT NULL DEFAULT 1 CHECK(enabled IN (0,1)),
  status TEXT NOT NULL DEFAULT '',
  secret_names TEXT NOT NULL DEFAULT '[]' CHECK(json_valid(secret_names)),
  web_token TEXT,
  created_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS bot_pairings(
  channel_id TEXT NOT NULL REFERENCES bot_channels(id) ON DELETE CASCADE,
  sender_id TEXT NOT NULL,
  sender_name TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL CHECK(status IN ('pending','approved','blocked')),
  code TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  PRIMARY KEY(channel_id,sender_id));", bot_tasks_table!(), "
CREATE TABLE IF NOT EXISTS bot_rules(
  id TEXT PRIMARY KEY,
  bot_id TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
  pattern TEXT NOT NULL,
  decision TEXT NOT NULL CHECK(decision IN ('allow','ask','deny')),
  created_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS bot_shared_channels(
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  lead_bot_id TEXT REFERENCES bots(id) ON DELETE SET NULL,
  archived INTEGER NOT NULL DEFAULT 0 CHECK(archived IN (0,1)),
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS bot_shared_channel_members(
  channel_id TEXT NOT NULL REFERENCES bot_shared_channels(id) ON DELETE CASCADE,
  bot_id TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
  position INTEGER NOT NULL,
  PRIMARY KEY(channel_id,bot_id),
  UNIQUE(channel_id,position));
CREATE TABLE IF NOT EXISTS bot_shared_channel_messages(
  id TEXT PRIMARY KEY,
  channel_id TEXT NOT NULL REFERENCES bot_shared_channels(id) ON DELETE CASCADE,
  kind TEXT NOT NULL CHECK(kind IN ('user','reply')),
  author_bot_id TEXT REFERENCES bots(id) ON DELETE SET NULL,
  text TEXT NOT NULL,
  status TEXT CHECK(status IN ('queued','in_progress','completed','failed','stopped')),
  created_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS bot_shared_channel_deliveries(
  id TEXT PRIMARY KEY,
  channel_id TEXT NOT NULL REFERENCES bot_shared_channels(id) ON DELETE CASCADE,
  message_id TEXT NOT NULL REFERENCES bot_shared_channel_messages(id) ON DELETE CASCADE,
  bot_id TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
  session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  status TEXT NOT NULL CHECK(status IN ('queued','in_progress','completed','failed','stopped')),
  depth INTEGER NOT NULL DEFAULT 0 CHECK(depth BETWEEN 0 AND 3),
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS bot_messages(
  id TEXT PRIMARY KEY,
  source_bot_id TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
  target_bot_id TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
  source_session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  target_session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  source_channel_id TEXT NOT NULL,
  source_external_id TEXT NOT NULL,
  text TEXT NOT NULL,
  status TEXT NOT NULL CHECK(status IN ('queued','in_progress','completed','failed','stopped')),
  result TEXT,
  depth INTEGER NOT NULL CHECK(depth BETWEEN 1 AND 3),
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  CHECK(source_bot_id<>target_bot_id));
CREATE TABLE IF NOT EXISTS bot_bridge_events(
  channel_id TEXT NOT NULL REFERENCES bot_channels(id) ON DELETE CASCADE,
  event_id TEXT NOT NULL,
  accepted_at INTEGER NOT NULL,
  PRIMARY KEY(channel_id,event_id));
CREATE TABLE IF NOT EXISTS bot_bridge_replies(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  channel_id TEXT NOT NULL REFERENCES bot_channels(id) ON DELETE CASCADE,
  thread TEXT NOT NULL,
  text TEXT NOT NULL,
  created_at INTEGER NOT NULL);
")
    };
}

macro_rules! schema_indexes {
    () => { "
CREATE INDEX IF NOT EXISTS bot_memories_bot ON bot_memories(bot_id,created_at);
CREATE INDEX IF NOT EXISTS bot_activity_bot ON bot_activity(bot_id,id);
CREATE INDEX IF NOT EXISTS bot_schedules_due ON bot_schedules(enabled,next_run_at);
CREATE INDEX IF NOT EXISTS bot_shared_channel_messages_channel ON bot_shared_channel_messages(channel_id,created_at,id);
CREATE INDEX IF NOT EXISTS bot_shared_channel_deliveries_session ON bot_shared_channel_deliveries(session_id,status,created_at,id);
CREATE INDEX IF NOT EXISTS bot_messages_target ON bot_messages(target_session_id,status,created_at,id);
CREATE INDEX IF NOT EXISTS bot_messages_source ON bot_messages(source_session_id,created_at,id);
CREATE INDEX IF NOT EXISTS bot_bridge_events_accepted ON bot_bridge_events(accepted_at);
CREATE INDEX IF NOT EXISTS bot_bridge_replies_pending ON bot_bridge_replies(channel_id,id);
"
    };
}

const SCHEMA_TABLES: &str = schema_tables!();
const SCHEMA_INDEXES: &str = schema_indexes!();
pub(crate) const SCHEMA: &str = concat!(schema_tables!(), schema_indexes!());

/// Profile columns added after the bots table first shipped (schema 25). Fresh databases get
/// them from `SCHEMA`; `upgrade` adds whichever are missing, so it is safe to run every start.
const ADDED_COLUMNS: [(&str, &str); 7] = [
    ("color", "TEXT NOT NULL DEFAULT ''"),
    ("reasoning_effort", "TEXT NOT NULL DEFAULT ''"),
    ("backup_models", "TEXT NOT NULL DEFAULT '[]' CHECK(json_valid(backup_models))"),
    ("fallback_mode", "TEXT NOT NULL DEFAULT 'ask'"),
    ("notify", "INTEGER NOT NULL DEFAULT 1 CHECK(notify IN (0,1))"),
    ("while_working", "TEXT NOT NULL DEFAULT 'queue'"),
    ("show_plan", "INTEGER NOT NULL DEFAULT 0 CHECK(show_plan IN (0,1))"),
];

/// Indexes for the bot queries that read past a handful of rows (shared-channel deliveries,
/// model-switch history, a project's bots). Run by `upgrade` once every bot table and column
/// exists. Storage setup and bot startup install them. The small per-bot
/// tables (channels, tasks, rules, schedules, members, bot messages) stay unindexed by `bot_id`:
/// each holds a few rows per bot, and an index would only add writes.
/// `bots_project` is `PROJECT_INDEX`, created only when `bots.project_id` exists.
pub(crate) const INDEXES: &str = "
CREATE INDEX IF NOT EXISTS bot_shared_channel_deliveries_message ON bot_shared_channel_deliveries(message_id,created_at,id);
CREATE INDEX IF NOT EXISTS bot_shared_channel_deliveries_channel ON bot_shared_channel_deliveries(channel_id,created_at,id);
CREATE INDEX IF NOT EXISTS bot_shared_channel_deliveries_bot_status ON bot_shared_channel_deliveries(bot_id,status);
CREATE INDEX IF NOT EXISTS bot_activity_model_switch ON bot_activity(id DESC) WHERE kind='model-switch';";
/// A project's bots (its foreign-key check when a project is deleted, and lookups by project).
/// `bots.project_id` is in the original table, but `upgrade` never adds it, so a table lacking
/// it is left unindexed rather than failing.
pub(crate) const PROJECT_INDEX: &str = "CREATE INDEX IF NOT EXISTS bots_project ON bots(project_id);";

fn has_bot_column(db: &rusqlite::Connection, name: &str) -> Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('bots') WHERE name=?1 COLLATE NOCASE)",
        [name],
        |r| r.get(0),
    )
    .map_err(|e| e.to_string())
}

/// Whether `bot_channels.kind` still carries the original five-value CHECK.
fn kind_is_checked(db: &rusqlite::Connection) -> Result<bool> {
    let sql: String = db
        .query_row("SELECT sql FROM sqlite_master WHERE type='table' AND name='bot_channels'", [], |r| r.get(0))
        .optional()
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    Ok(sql.contains("CHECK(kind IN"))
}

/// Rebuilds `bot_channels` with its current definition so `CHECK(kind IN ...)` no longer
/// refuses a kind the registry knows about. Each new kind used to need another migration;
/// relaxing the constraint once means the app decides which kinds exist.
///
/// The rebuild takes the live DDL from `sqlite_master` and swaps only the constraint, so a
/// column added to the table later is carried over instead of being silently dropped by a
/// hand-written column list. Rows are copied in a transaction, and the tables that reference
/// `bot_channels` keep their rows because foreign keys are off for the swap.
fn relax_channel_kind(db: &rusqlite::Connection) -> Result<()> {
    if !kind_is_checked(db)? {
        return Ok(());
    }
    let sql: String = db.query_row("SELECT sql FROM sqlite_master WHERE type='table' AND name='bot_channels'", [], |r| r.get(0)).map_err(|e| e.to_string())?;
    let relaxed = sql.replace(
        "CHECK(kind IN ('web','telegram','slack','discord','whatsapp'))",
        "CHECK(kind IN ('web','telegram','slack','discord','whatsapp','bridge'))",
    );
    if relaxed == sql {
        // The constraint is spelled differently than expected: leave it alone rather than
        // rebuilding into a definition this code cannot reason about.
        return Ok(());
    }
    let swapped = relaxed.replacen("CREATE TABLE bot_channels", "CREATE TABLE bot_channels_relaxed", 1);
    if swapped == relaxed {
        return Ok(());
    }
    // Foreign keys off for the rebuild, restored whatever happens. `DROP TABLE` under
    // `foreign_keys=ON` from inside a transaction would also run its implicit delete
    // actions, and the child rows (pairings, bridge events and replies) must survive.
    let restore = |db: &rusqlite::Connection| {
        let _ = db.execute_batch("PRAGMA foreign_keys=ON;");
    };
    db.execute_batch("PRAGMA foreign_keys=OFF;").map_err(|e| e.to_string())?;
    let copy = |db: &rusqlite::Connection| -> Result<()> {
        let tx = db.unchecked_transaction().map_err(|e| e.to_string())?;
        tx.execute_batch(&format!(
            "{swapped};
             INSERT INTO bot_channels_relaxed SELECT * FROM bot_channels;
             DROP TABLE bot_channels;
             ALTER TABLE bot_channels_relaxed RENAME TO bot_channels;"
        ))
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())
    };
    let outcome = copy(db);
    restore(db);
    outcome
}

pub(crate) fn upgrade_schema(db: &rusqlite::Connection) -> Result<()> {
    // Bot databases at schema 27 already exist in the wild. Keep these tables idempotent
    // here instead of bumping the app-wide schema version for this bot-only feature.
    db.execute_batch(SCHEMA_TABLES).map_err(|e| e.to_string())?;
    relax_channel_kind(db)?;
    for (name, definition) in ADDED_COLUMNS {
        if !has_bot_column(db, name)? {
            db.execute_batch(&format!("ALTER TABLE bots ADD COLUMN {name} {definition};"))
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn create_optional_indexes(db: &rusqlite::Connection) -> Result<()> {
    let guard = crate::storage::RollbackGuard::new(db);
    let statements = SCHEMA_INDEXES
        .split(';')
        .chain(INDEXES.split(';'))
        .map(str::trim)
        .filter(|sql| !sql.is_empty());
    let project_index = match has_bot_column(db, "project_id") {
        Ok(has_column) => has_column.then_some(PROJECT_INDEX),
        Err(error) if guard.rolled_back() => return Err(error),
        Err(error) => {
            eprintln!("Could not check for bots.project_id: {error}");
            None
        }
    };
    for sql in statements.chain(project_index) {
        if let Err(error) = db.execute_batch(sql) {
            eprintln!("Could not create optional bot index ({sql}): {error}");
            if guard.rolled_back() {
                return Err(error.to_string());
            }
        }
    }
    Ok(())
}

pub(crate) fn upgrade(db: &rusqlite::Connection) -> Result<()> {
    upgrade_schema(db)?;
    create_optional_indexes(db)
}

const MAX_TEXT: usize = 16 * 1024;
/// A soul.md larger than this is refused rather than cut short.
pub(crate) const MAX_SOUL: usize = 64 * 1024;
const MAX_MEMORIES: i64 = 500;
pub(crate) const DESKTOP: &str = "desktop";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Bot {
    pub id: String,
    pub name: String,
    pub role: String,
    pub instructions: String,
    pub goals: String,
    /// Optional personality Markdown (a soul.md copied in once); never grants tools or permissions.
    pub soul: String,
    pub avatar: String,
    pub project_id: String,
    pub provider: String,
    pub model: String,
    pub mode: String,
    pub heartbeat_minutes: i64,
    pub next_heartbeat_at: Option<i64>,
    pub paused: bool,
    pub memory_version: i64,
    pub notify_channel_id: Option<String>,
    pub notify_thread: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    /// Badge color behind a panda avatar (`#rrggbb`); empty uses the panda's own.
    pub color: String,
    pub reasoning_effort: String,
    /// Models to try, in order, when the main one is unavailable.
    pub backup_models: Vec<BackupModel>,
    /// `ask` before switching to a backup model, or switch `auto`matically.
    pub fallback_mode: String,
    pub notify: bool,
    /// What a message sent while the bot works does: `queue` or `steer`.
    pub while_working: String,
    pub show_plan: bool,
    /// Library skill ids, by reference (schema 29).
    pub skills: Vec<String>,
    /// MCP server names from the harness's own config, by reference; never their definitions.
    pub mcp: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BackupModel {
    pub provider: String,
    pub model: String,
}

/// Editable fields; workspace and timestamps are owned by native code.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct BotInput {
    pub name: String,
    pub role: String,
    pub instructions: String,
    pub goals: String,
    /// Optional personality Markdown (a soul.md copied in once); never grants tools or permissions.
    pub soul: String,
    pub avatar: String,
    pub provider: String,
    pub model: String,
    pub mode: String,
    pub heartbeat_minutes: i64,
    pub color: String,
    pub reasoning_effort: String,
    pub backup_models: Vec<BackupModel>,
    pub fallback_mode: String,
    /// Absent (an older caller) means on.
    pub notify: Option<bool>,
    pub while_working: String,
    pub show_plan: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Memory {
    pub id: String,
    pub content: String,
    pub source: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Activity {
    pub id: i64,
    pub kind: String,
    pub summary: String,
    pub detail: Value,
    pub at: i64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Thread {
    pub channel_id: String,
    pub external_id: String,
    pub session_id: String,
    pub updated_at: i64,
}

const BOT_COLUMNS: &str = "id,name,role,instructions,goals,avatar,project_id,provider,model,mode,heartbeat_minutes,next_heartbeat_at,paused,memory_version,notify_channel_id,notify_thread,created_at,updated_at,color,reasoning_effort,backup_models,fallback_mode,notify,while_working,show_plan,soul,skills,mcp";

fn bot_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Bot> {
    Ok(Bot {
        id: r.get(0)?,
        name: r.get(1)?,
        role: r.get(2)?,
        instructions: r.get(3)?,
        goals: r.get(4)?,
        avatar: r.get(5)?,
        project_id: r.get(6)?,
        provider: r.get(7)?,
        model: r.get(8)?,
        mode: r.get(9)?,
        heartbeat_minutes: r.get(10)?,
        next_heartbeat_at: r.get(11)?,
        paused: r.get(12)?,
        memory_version: r.get(13)?,
        notify_channel_id: r.get(14)?,
        notify_thread: r.get(15)?,
        created_at: r.get(16)?,
        updated_at: r.get(17)?,
        color: r.get(18)?,
        reasoning_effort: r.get(19)?,
        backup_models: serde_json::from_str(&r.get::<_, String>(20)?).unwrap_or_default(),
        fallback_mode: r.get(21)?,
        notify: r.get(22)?,
        while_working: r.get(23)?,
        show_plan: r.get(24)?,
        soul: r.get(25)?,
        skills: serde_json::from_str(&r.get::<_, String>(26)?).unwrap_or_default(),
        mcp: serde_json::from_str(&r.get::<_, String>(27)?).unwrap_or_default(),
    })
}

/// The canonical stored form of a free-text field: control characters stripped, capped.
pub(crate) fn clean(text: &str, limit: usize) -> String {
    text.chars().filter(|c| *c == '\n' || !c.is_control()).take(limit).collect::<String>().trim().to_owned()
}

fn validate(input: &BotInput) -> Result<BotInput> {
    let name = clean(&input.name, 60);
    if name.is_empty() {
        return Err("Give the bot a name.".into());
    }
    if !crate::storage::valid_permission_mode(&input.mode) {
        return Err("Choose a permission mode for the bot.".into());
    }
    if input.model.len() > 200 || !known_provider(&input.provider) {
        return Err("Choose a harness and model for the bot.".into());
    }
    if !(0..=7 * 24 * 60).contains(&input.heartbeat_minutes) {
        return Err("Check-ins run at most once a week and at least every minute.".into());
    }
    if input.soul.len() > MAX_SOUL {
        return Err("The personality is larger than 64 KB. Shorten it and try again.".into());
    }
    let color = input.color.trim();
    if !(color.is_empty() || color.len() == 7 && color.starts_with('#') && color[1..].bytes().all(|c| c.is_ascii_hexdigit())) {
        return Err("Choose a color from the list.".into());
    }
    if input.reasoning_effort.len() > 40 || input.reasoning_effort.chars().any(|c| !(c.is_ascii_alphanumeric() || c == '-' || c == '_')) {
        return Err("Choose a reasoning level from the list.".into());
    }
    if input.backup_models.len() > MAX_BACKUPS || input.backup_models.iter().any(|backup| !known_provider(&backup.provider) || backup.model.is_empty() || backup.model.len() > 200) {
        return Err(format!("Choose up to {MAX_BACKUPS} backup models from installed harnesses."));
    }
    let pick = |value: &str, allowed: &[&str]| if value.is_empty() { Ok(allowed[0].to_owned()) } else if allowed.contains(&value) { Ok(value.to_owned()) } else { Err(String::from("Choose a setting from the list.")) };
    Ok(BotInput {
        name,
        role: clean(&input.role, 200),
        instructions: clean(&input.instructions, MAX_TEXT),
        goals: clean(&input.goals, MAX_TEXT),
        soul: clean(&input.soul, MAX_SOUL),
        avatar: avatar(&input.avatar),
        provider: input.provider.clone(),
        model: input.model.clone(),
        mode: input.mode.clone(),
        heartbeat_minutes: input.heartbeat_minutes,
        color: color.to_ascii_lowercase(),
        reasoning_effort: input.reasoning_effort.clone(),
        backup_models: input.backup_models.clone(),
        fallback_mode: pick(&input.fallback_mode, &["ask", "auto"])?,
        notify: Some(input.notify.unwrap_or(true)),
        while_working: pick(&input.while_working, &["queue", "steer"])?,
        show_plan: input.show_plan,
    })
}

const MAX_BACKUPS: usize = 4;

fn known_provider(provider: &str) -> bool {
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
            | "commandcode" | "cline" | "kilo" | "goose" | "qwen" | "letta" | "fx"
            | "omp"
            | "github-copilot"
            | "muse"
            | "devin"
            | "zcode"
            | "hermes"
            | "cursor"
            | "vibe"
            | "local"
    )
}

const MAX_AVATAR: usize = 300_000;

/// A preset panda (`panda:0`..`panda:9`), an uploaded image as a base64 data URL, or a short glyph.
fn avatar(value: &str) -> String {
    let panda = value.strip_prefix("panda:").is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit());
    let image = value.len() <= MAX_AVATAR
        && ["png", "jpeg", "webp", "gif"].iter().any(|kind| {
            value.strip_prefix(&format!("data:image/{kind};base64,")).is_some_and(|data| {
                !data.is_empty() && data.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/' | b'='))
            })
        });
    if panda || image { value.into() } else { value.chars().take(4).collect() }
}

#[cfg(test)]
mod avatar_tests {
    #[test]
    fn avatars_keep_pandas_and_images_and_trim_glyphs() {
        use super::avatar;
        assert_eq!(avatar("panda:7"), "panda:7");
        assert_eq!(avatar("panda:12"), "pand");
        assert_eq!(avatar("data:image/png;base64,iVBORw0KGgo="), "data:image/png;base64,iVBORw0KGgo=");
        assert_eq!(avatar("data:image/svg+xml;base64,PHN2Zz4="), "data");
        assert_eq!(avatar("data:image/png;base64,<script>"), "data");
        assert_eq!(avatar(&format!("data:image/png;base64,{}", "A".repeat(300_000))), "data");
        assert_eq!(avatar("🐼🐼🐼🐼🐼"), "🐼🐼🐼🐼");
    }
}

/// Adds the `soul` column to a bots table created before it existed (schema 28). Idempotent.
pub(crate) fn migrate_soul(db: &rusqlite::Connection) -> Result<()> {
    // A partial legacy bot schema can block indexes on unrelated tables.
    db.execute_batch(bots_table!()).map_err(|e| e.to_string())?;
    if !has_bot_column(db, "soul")? {
        db.execute_batch("ALTER TABLE bots ADD COLUMN soul TEXT NOT NULL DEFAULT '';").map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Adds bot skill and MCP references and the task-to-bot links (schema 29). Idempotent.
pub(crate) fn migrate_capabilities(db: &rusqlite::Connection) -> Result<()> {
    db.execute_batch(concat!(bots_table!(), bot_tasks_table!())).map_err(|e| e.to_string())?;
    for column in ["skills", "mcp"] {
        if !has_bot_column(db, column)? {
            db.execute_batch(&format!("ALTER TABLE bots ADD COLUMN {column} TEXT NOT NULL DEFAULT '[]' CHECK(json_valid({column}));")).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

const MAX_REFERENCES: usize = 50;

/// Distinct, bounded references: skill ids are library slugs, MCP names short labels.
fn references(values: &[String], skill: bool) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for value in values.iter().map(|v| v.trim()) {
        let ok = !value.is_empty()
            && value.len() <= if skill { 64 } else { 100 }
            && if skill { value.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-') } else { !value.chars().any(char::is_control) };
        if !ok {
            return Err(format!("{} is not a valid {} name.", value.chars().take(64).collect::<String>(), if skill { "skill" } else { "MCP server" }));
        }
        if !out.iter().any(|v| v == value) {
            out.push(value.to_owned());
        }
    }
    if out.len() > MAX_REFERENCES {
        return Err(format!("A bot can reference up to {MAX_REFERENCES} skills and {MAX_REFERENCES} MCP servers."));
    }
    Ok(out)
}

/// Saves which library skills and configured MCP servers a bot uses. They are part of the brief.
pub(crate) fn set_capabilities(store: &Store, id: &str, skills: &[String], mcp: &[String]) -> Result<Bot> {
    let (skills, mcp) = (references(skills, true)?, references(mcp, false)?);
    get(store, id)?;
    store
        .db
        .execute(
            "UPDATE bots SET skills=?2,mcp=?3,memory_version=memory_version+1,updated_at=?4 WHERE id=?1",
            params![id, serde_json::to_string(&skills).map_err(|e| e.to_string())?, serde_json::to_string(&mcp).map_err(|e| e.to_string())?, crate::storage::now()],
        )
        .map_err(|e| e.to_string())?;
    log(store, id, "updated", "Skills and MCP servers changed", json!({"skills": skills.len(), "mcp": mcp.len()}))?;
    get(store, id)
}

/// Links an ordinary project task to a bot, or unlinks it with `None`. The task keeps its
/// own project and checkout; bot workspaces and bot conversations cannot be linked.
pub(crate) fn assign_task(store: &Store, session_id: &str, bot_id: Option<&str>) -> Result<Option<Bot>> {
    let task = store.session(session_id)?;
    if project_ids(store)?.contains(&task.project_id) {
        return Err("A bot's own conversations already use that bot.".into());
    }
    let Some(bot_id) = bot_id else {
        store.db.execute("DELETE FROM bot_tasks WHERE session_id=?1", [session_id]).map_err(|e| e.to_string())?;
        return Ok(None);
    };
    let bot = get(store, bot_id)?;
    store
        .db
        .execute("INSERT INTO bot_tasks(session_id,bot_id) VALUES(?1,?2) ON CONFLICT(session_id) DO UPDATE SET bot_id=excluded.bot_id,brief_version=-1", params![session_id, bot_id])
        .map_err(|e| e.to_string())?;
    Ok(Some(bot))
}

/// The bot an ordinary task was started with, and the brief version that task has seen.
pub(crate) fn task_bot(store: &Store, session_id: &str) -> Result<Option<(Bot, i64)>> {
    let found: Option<(String, i64)> = store.db.query_row("SELECT bot_id,brief_version FROM bot_tasks WHERE session_id=?1", [session_id], |r| Ok((r.get(0)?, r.get(1)?))).optional().map_err(|e| e.to_string())?;
    found.map(|(bot, seen)| Ok((get(store, &bot)?, seen))).transpose()
}

/// Every task-to-bot link, for the window's context bar.
pub(crate) fn task_links(store: &Store) -> Result<std::collections::HashMap<String, String>> {
    let mut statement = store.db.prepare("SELECT session_id,bot_id FROM bot_tasks").map_err(|e| e.to_string())?;
    let rows = statement.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())
}

/// Folder name for a bot workspace: readable, unique per bot.
fn slug(name: &str, id: &str) -> String {
    let base: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let base = base.split('-').filter(|part| !part.is_empty()).collect::<Vec<_>>().join("-");
    format!("{}-{}", if base.is_empty() { "bot".into() } else { base }, &id[..8])
}

pub(crate) fn workspace_root() -> PathBuf {
    crate::agent_usage_providers::home().unwrap_or_else(std::env::temp_dir).join("PandaCode Bots")
}

pub(crate) fn get(store: &Store, id: &str) -> Result<Bot> {
    store
        .db
        .prepare_cached(&format!("SELECT {BOT_COLUMNS} FROM bots WHERE id=?1"))
        .and_then(|mut statement| statement.query_row([id], bot_row).optional())
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "This bot no longer exists.".into())
}

pub(crate) fn list(store: &Store) -> Result<Vec<Bot>> {
    let mut statement = store.db.prepare_cached(&format!("SELECT {BOT_COLUMNS} FROM bots ORDER BY created_at")).map_err(|e| e.to_string())?;
    let rows = statement.query_map([], bot_row).map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())
}

/// Creates a bot with its own workspace folder, registered as a project.
pub(crate) fn create(store: &Store, input: &BotInput, root: &std::path::Path) -> Result<Bot> {
    let input = validate(input)?;
    let id = crate::storage::id();
    let folder = root.join(slug(&input.name, &id));
    std::fs::create_dir_all(&folder)
        .map_err(|e| format!("Could not create the bot's workspace: {e}"))?;
    let project = store.add_project(&folder)?;
    crate::skill_manager::projects_changed();
    // The sidebar shows the bot's name, not its folder's.
    store
        .db
        .execute(
            "UPDATE projects SET name=?2 WHERE id=?1",
            params![project.id, input.name],
        )
        .map_err(|e| e.to_string())?;
    let now = crate::storage::now();
    store
        .db
        .execute(
            "INSERT INTO bots(id,name,role,instructions,goals,avatar,project_id,provider,model,mode,heartbeat_minutes,next_heartbeat_at,created_at,updated_at,color,reasoning_effort,backup_models,fallback_mode,notify,while_working,show_plan,soul) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?13,?14,?15,?16,?17,?18,?19,?20,?21)",
            params![id, input.name, input.role, input.instructions, input.goals, input.avatar, project.id, input.provider, input.model, input.mode, input.heartbeat_minutes, schedule::heartbeat_after(input.heartbeat_minutes, now), now, input.color, input.reasoning_effort, json!(input.backup_models).to_string(), input.fallback_mode, input.notify, input.while_working, input.show_plan, input.soul],
        )
        .map_err(|e| e.to_string())?;
    schedule::notify();
    log(store, &id, "created", &format!("Created {}", input.name), json!({}))?;
    get(store, &id)
}

pub(crate) fn update(store: &Store, id: &str, input: &BotInput) -> Result<Bot> {
    let input = validate(input)?;
    let before = get(store, id)?;
    let now = crate::storage::now();
    let next = if before.heartbeat_minutes == input.heartbeat_minutes { before.next_heartbeat_at } else { schedule::heartbeat_after(input.heartbeat_minutes, now) };
    // Identity, instructions, goals and soul are part of the brief; bump the version so open threads get them.
    let brief_changed = before.instructions != input.instructions || before.goals != input.goals || before.role != input.role || before.name != input.name || before.show_plan != input.show_plan || before.soul != input.soul;
    store
        .db
        .execute(
            "UPDATE bots SET name=?2,role=?3,instructions=?4,goals=?5,avatar=?6,provider=?7,model=?8,mode=?9,heartbeat_minutes=?10,next_heartbeat_at=?11,memory_version=memory_version+?12,updated_at=?13,color=?14,reasoning_effort=?15,backup_models=?16,fallback_mode=?17,notify=?18,while_working=?19,show_plan=?20,soul=?21 WHERE id=?1",
            params![id, input.name, input.role, input.instructions, input.goals, input.avatar, input.provider, input.model, input.mode, input.heartbeat_minutes, next, brief_changed as i64, now, input.color, input.reasoning_effort, json!(input.backup_models).to_string(), input.fallback_mode, input.notify, input.while_working, input.show_plan, input.soul],
        )
        .map_err(|e| e.to_string())?;
    schedule::notify();
    if before.name != input.name {
        store.db.execute("UPDATE projects SET name=?2 WHERE id=?1", params![before.project_id, input.name]).map_err(|e| e.to_string())?;
    }
    log(store, id, "updated", "Settings changed", json!({}))?;
    let bot = get(store, id)?;
    // Detached (`/new`) conversations keep the bot, so they take its new settings too.
    for session_id in owned_sessions(store, id)? { sync_thread_profile(store, &bot, &session_id)?; }
    Ok(bot)
}

fn sync_thread_profile(store: &Store, bot: &Bot, session_id: &str) -> Result<()> {
    let session = store.session(session_id)?;
    if matches!(session.status.as_str(), "running" | "waiting") { return Ok(()); }
    // Callers hold the mode gate from before their Store lock. A console owns
    // this session's settings until the child has finished.
    if crate::terminal::has_live_harness(session_id)? {
        return Ok(());
    }
    if session.provider != bot.provider || session.model != bot.model {
        store.configure(session_id, &bot.provider, &bot.model, None)?;
    }
    store.db.execute("UPDATE sessions SET mode=?2,reasoning_effort=?3 WHERE id=?1", params![session_id,bot.mode,(!bot.reasoning_effort.is_empty()).then_some(bot.reasoning_effort.as_str())]).map_err(|e| e.to_string())?;
    Ok(())
}

pub(crate) fn set_paused(store: &Store, id: &str, paused: bool) -> Result<Bot> {
    store.db.execute("UPDATE bots SET paused=?2,updated_at=?3 WHERE id=?1", params![id, paused, crate::storage::now()]).map_err(|e| e.to_string())?;
    schedule::notify();
    log(store, id, if paused { "paused" } else { "resumed" }, if paused { "Paused" } else { "Resumed" }, json!({}))?;
    get(store, id)
}

// Resolve every descendant before deleting leads cascades away the ownership edges.
// UNION also terminates if a damaged worker graph contains a cycle.
fn delete_conversations(store: &Store, id: &str) -> Result<()> {
    store.db.execute(
        "WITH RECURSIVE bot_tree(sid) AS (
            SELECT session_id FROM bot_threads WHERE bot_id=?1
            UNION SELECT session_id FROM bot_detached_threads WHERE bot_id=?1
            UNION SELECT aw.session_id FROM architect_workers aw
                  JOIN bot_tree bt ON aw.parent_session_id=bt.sid
         ) DELETE FROM sessions WHERE id IN (SELECT sid FROM bot_tree)",
        [id],
    ).map_err(|e| e.to_string())?;
    Ok(())
}

// Arm immediately after commit, even if subsequent activity logging fails.
// Desktop commands drop this after releasing the store guard. Remote callers
// can also enqueue the work without passing their guard to the GC task.
#[derive(Default)]
pub(crate) struct ColdCleanup(Option<PathBuf>);

impl ColdCleanup {
    pub(crate) fn reset(&mut self, store: &Store, id: &str) -> Result<Bot> {
        let bot = get(store, id)?;
        let transaction = store.db.unchecked_transaction().map_err(|e| e.to_string())?;
        let open = shared_channels::open_posts(store, id)?;
        delete_conversations(store, id)?;
        delete_detached(store, id)?;
        shared_channels::settle_posts(store, &open)?;
        for table in ["bot_memories", "bot_schedules", "bot_activity"] {
            store.db.execute(&format!("DELETE FROM {table} WHERE bot_id=?1"), [id]).map_err(|e| e.to_string())?;
        }
        store.db.execute("UPDATE bots SET memory_version=memory_version+1,notify_thread=NULL,updated_at=?2 WHERE id=?1", params![id, crate::storage::now()]).map_err(|e| e.to_string())?;
        transaction.commit().map_err(|e| e.to_string())?;
        self.0 = Some(store.path.clone());
        schedule::notify();
        log(store, id, "reset", &format!("{} was reset", bot.name), json!({}))?;
        get(store, id)
    }

    pub(crate) fn delete(&mut self, store: &Store, id: &str) -> Result<()> {
        let channels: Vec<String> = store.in_transaction_immediate(|| {
            let open = shared_channels::open_posts(store, id)?;
            delete_conversations(store, id)?;
            // Nothing cascades from `bots` to the detached rows, so they go explicitly, with the bot.
            delete_detached(store, id)?;
            let channels: Vec<String> = {
                let mut statement = store.db.prepare_cached("SELECT id FROM bot_channels WHERE bot_id=?1").map_err(|e| e.to_string())?;
                let rows = statement.query_map([id], |r| r.get(0)).map_err(|e| e.to_string())?;
                rows.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())?
            };
            store.db.prepare_cached("DELETE FROM bots WHERE id=?1").and_then(|mut statement| statement.execute([id])).map_err(|e| e.to_string())?;
            shared_channels::settle_posts(store, &open)?;
            Ok(channels)
        })?;
        self.0 = Some(store.path.clone());
        // Its channels' public URLs stop being walled for computer use.
        channels::web::channels_changed();
        // Secrets go once the records are: a failed delete leaves the bot whole.
        for channel in channels {
            secrets::remove_all(&channel);
        }
        schedule::notify();
        Ok(())
    }

    pub(crate) fn schedule(&mut self) -> Option<tauri::async_runtime::JoinHandle<()>> {
        self.0.take().map(crate::loom_reconcile_cold_for_store)
    }
}

impl Drop for ColdCleanup {
    fn drop(&mut self) {
        drop(self.schedule());
    }
}

/// Reset deletes the bot's conversations (channel threads and detached `/new` ones), memories,
/// schedules and activity together.
pub(crate) fn reset(store: &Store, id: &str) -> Result<Bot> {
    ColdCleanup::default().reset(store, id)
}

/// Deletes the bot and its records, its detached (`/new`) conversations included. Its
/// workspace folder stays on disk.
pub(crate) fn delete(store: &Store, id: &str) -> Result<()> {
    ColdCleanup::default().delete(store, id)
}

/// Activity rows kept per bot; older ones are trimmed as new ones are logged.
const ACTIVITY_CAP: i64 = 5000;

/// Appends one activity row in autocommit mode or in the caller's transaction. The Store lock
/// keeps the `MAX(id)` read and the insert together. The occasional trim is a separate statement.
/// A trim failure is logged and deferred to the next rowid block if the insert survives.
/// If SQLite rolls back the caller's transaction during the trim, the trim error is returned.
pub(crate) fn log(store: &Store, bot_id: &str, kind: &str, summary: &str, detail: Value) -> Result<()> {
    log_entry(store, bot_id, kind, summary, detail).map(|_| ())
}

/// [`log`], returning the entry's id so a caller can take it back with [`unlog`].
pub(crate) fn log_entry(store: &Store, bot_id: &str, kind: &str, summary: &str, detail: Value) -> Result<i64> {
    let (summary, detail) = (clean(summary, 300), detail.to_string());
    // The bot's newest row before this insert: one seek of `bot_activity_bot(bot_id,id)`.
    let previous: Option<i64> = store
        .db
        .prepare_cached("SELECT MAX(id) FROM bot_activity WHERE bot_id=?1")
        .and_then(|mut statement| statement.query_row([bot_id], |r| r.get(0)))
        .map_err(|e| e.to_string())?;
    store
        .db
        .prepare_cached("INSERT INTO bot_activity(bot_id,kind,summary,detail,at) VALUES(?1,?2,?3,?4,?5)")
        .and_then(|mut statement| statement.execute(params![bot_id, kind, summary, detail, crate::storage::now()]))
        .map_err(|e| e.to_string())?;
    let inserted = store.db.last_insert_rowid();
    if trim_due(previous, inserted) {
        // The cutoff walks ACTIVITY_CAP entries of the covering `bot_activity_bot(bot_id,id)`
        // index (no table rows read).
        let guard = crate::storage::RollbackGuard::new(&store.db);
        let trimmed = store
            .db
            .prepare_cached("DELETE FROM bot_activity WHERE bot_id=?1 AND id <= (SELECT id FROM bot_activity WHERE bot_id=?1 ORDER BY id DESC LIMIT 1 OFFSET ?2)")
            .and_then(|mut statement| statement.execute(params![bot_id, ACTIVITY_CAP]));
        if let Err(error) = trimmed {
            if guard.rolled_back() {
                return Err(error.to_string());
            }
            eprintln!("Trimming bot {bot_id} activity: {error}");
        }
    }
    Ok(inserted)
}

/// Takes back an entry from [`log_entry`] whose event did not happen after all.
pub(crate) fn unlog(store: &Store, bot_id: &str, entry: i64) -> Result<()> {
    store.db.execute("DELETE FROM bot_activity WHERE id=?1 AND bot_id=?2", params![entry, bot_id]).map_err(|e| e.to_string())?;
    Ok(())
}

/// Rowid block width for the periodic trim in `log`.
const TRIM_EVERY: i64 = 128;

/// Whether `log` trims after inserting row `inserted`, given the bot's newest row before it.
///
/// Trimming walks ACTIVITY_CAP index entries, so it runs only when this insert enters a new
/// block of TRIM_EVERY rowids for this bot (always when `inserted % 128 == 0` follows an older
/// row), or when the bot had no row. Rowids are AUTOINCREMENT, so increasing and never reused:
/// a run of untrimmed inserts and the insert before it all fall in one block of 128 ids, so at
/// most 127 rows land between trims, even with other bots' rows interleaved. A bot therefore
/// holds at most ACTIVITY_CAP + 127 rows. (Gating on the global `inserted % 128 == 0` alone
/// would not bound it: two bots logging alternately could leave one of them never trimmed.)
fn trim_due(previous: Option<i64>, inserted: i64) -> bool {
    previous.is_none_or(|previous| previous.div_euclid(TRIM_EVERY) != inserted.div_euclid(TRIM_EVERY))
}

#[cfg(test)]
mod log_trim_tests {
    use super::*;

    fn count(store: &Store, bot_id: &str) -> i64 {
        store.db.query_row("SELECT COUNT(*) FROM bot_activity WHERE bot_id=?1", [bot_id], |r| r.get(0)).unwrap()
    }

    #[test]
    fn log_reports_rejected_commit_without_persisting_activity() {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        store.db.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
        // The bundled SQLite exposes this hook without rusqlite's optional hooks feature.
        unsafe extern "C" fn reject_commit(_: *mut std::ffi::c_void) -> std::ffi::c_int {
            1
        }
        // SAFETY: The connection is live and the callback uses no context or borrowed data.
        unsafe {
            rusqlite::ffi::sqlite3_commit_hook(
                store.db.handle(),
                Some(reject_commit),
                std::ptr::null_mut(),
            );
        }
        let result = log(&store, "a", "note", "unsaved", json!({}));
        assert_eq!(count(&store, "a"), 0);
        assert!(result.is_err(), "log must report the rejected commit");
    }

    #[test]
    fn trim_runs_once_per_rowid_block() {
        assert!(trim_due(None, 7));
        assert!(!trim_due(Some(128), 129));
        assert!(!trim_due(Some(128), 255));
        assert!(trim_due(Some(127), 128));
        assert!(trim_due(Some(10), 200));
    }

    #[test]
    fn logging_past_the_cap_keeps_each_bot_bounded_and_newest_rows() {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        store.db.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
        let total = ACTIVITY_CAP + 300;
        for n in 0..total {
            // Interleaved bots share the rowid sequence; each must still be bounded.
            log(&store, "a", "note", &format!("a{n}"), json!({})).unwrap();
            log(&store, "b", "note", &format!("b{n}"), json!({})).unwrap();
            for bot in ["a", "b"] {
                assert!(count(&store, bot) < ACTIVITY_CAP + TRIM_EVERY, "{bot} after {n}");
            }
        }
        for bot in ["a", "b"] {
            assert!(count(&store, bot) >= ACTIVITY_CAP, "{bot}");
            let newest: String = store.db.query_row("SELECT summary FROM bot_activity WHERE bot_id=?1 ORDER BY id DESC LIMIT 1", [bot], |r| r.get(0)).unwrap();
            assert_eq!(newest, format!("{bot}{}", total - 1));
            let oldest_kept: i64 = store.db.query_row("SELECT COUNT(*) FROM bot_activity WHERE bot_id=?1 AND summary=?2", params![bot, format!("{bot}0")], |r| r.get(0)).unwrap();
            assert_eq!(oldest_kept, 0, "the oldest rows were trimmed");
        }
    }

    fn store_due_for_trim() -> Store {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        store.db.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
        // Rows 1..=5119 put the next insert (5120) at the start of a new block, so it trims,
        // and there are more than ACTIVITY_CAP rows for the trim to delete.
        store.db.execute_batch("WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<5119) INSERT INTO bot_activity(id,bot_id,kind,summary,detail,at) SELECT i,'a','note','old','{}',0 FROM n").unwrap();
        store
    }

    #[test]
    fn a_failed_trim_still_reports_the_saved_row() {
        let store = store_due_for_trim();
        store.db.execute_batch("CREATE TEMP TRIGGER block_trim BEFORE DELETE ON main.bot_activity BEGIN SELECT RAISE(ABORT,'trim blocked'); END;").unwrap();
        log(&store, "a", "note", "new", json!({})).unwrap();
        let saved: (i64, String) = store.db.query_row("SELECT id,summary FROM bot_activity WHERE bot_id='a' ORDER BY id DESC LIMIT 1", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(saved, (5120, "new".into()));
        assert_eq!(count(&store, "a"), 5120, "the blocked trim deleted nothing");
        assert!(store.db.is_autocommit());
    }

    #[test]
    fn a_failed_trim_in_transaction_keeps_outer_transaction_intact() {
        let store = store_due_for_trim();
        store.db.execute_batch("CREATE TEMP TRIGGER block_trim BEFORE DELETE ON main.bot_activity BEGIN SELECT RAISE(ABORT,'trim blocked'); END;").unwrap();
        store.in_transaction(|| {
            log(&store, "a", "note", "new", json!({})).unwrap();
            assert!(!store.db.is_autocommit());
            Ok(())
        }).unwrap();
        assert!(store.db.is_autocommit());
        assert_eq!(activity(&store, "a", None, 1).unwrap()[0].summary, "new");
        assert_eq!(count(&store, "a"), 5120);
    }

    #[test]
    fn a_rolled_back_trim_in_transaction_returns_error() {
        let store = store_due_for_trim();
        store.db.execute_batch("CREATE TEMP TRIGGER rollback_trim BEFORE DELETE ON main.bot_activity BEGIN SELECT RAISE(ROLLBACK,'trim rollback'); END;").unwrap();
        let error = store.in_transaction(|| {
            let result = log(&store, "a", "note", "new", json!({}));
            assert!(result.as_ref().unwrap_err().contains("trim rollback"));
            result
        }).unwrap_err();
        assert!(error.contains("trim rollback"), "{error}");
        assert!(store.db.is_autocommit());
        assert_eq!(activity(&store, "a", None, 1).unwrap()[0].summary, "old");
        assert_eq!(count(&store, "a"), 5119);
    }
}

pub(crate) fn activity(store: &Store, bot_id: &str, before: Option<i64>, limit: i64) -> Result<Vec<Activity>> {
    let mut statement = store
        .db
        .prepare_cached("SELECT id,kind,summary,detail,at FROM bot_activity WHERE bot_id=?1 AND (?2 IS NULL OR id < ?2) ORDER BY id DESC LIMIT ?3")
        .map_err(|e| e.to_string())?;
    let rows = statement
        .query_map(params![bot_id, before, limit.clamp(1, 200)], |r| {
            Ok(Activity { id: r.get(0)?, kind: r.get(1)?, summary: r.get(2)?, detail: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or(Value::Null), at: r.get(4)? })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())
}

pub(crate) fn memories(store: &Store, bot_id: &str) -> Result<Vec<Memory>> {
    let mut statement = store.db.prepare_cached("SELECT id,content,source,created_at FROM bot_memories WHERE bot_id=?1 ORDER BY created_at").map_err(|e| e.to_string())?;
    let rows = statement
        .query_map([bot_id], |r| Ok(Memory { id: r.get(0)?, content: r.get(1)?, source: r.get(2)?, created_at: r.get(3)? }))
        .map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())
}

pub(crate) fn remember(store: &Store, bot_id: &str, content: &str, source: &str) -> Result<Memory> {
    get(store, bot_id)?;
    let content = clean(content, 2000);
    if content.is_empty() {
        return Err("A memory needs some text.".into());
    }
    let count: i64 = store.db.prepare_cached("SELECT COUNT(*) FROM bot_memories WHERE bot_id=?1").and_then(|mut statement| statement.query_row([bot_id], |r| r.get(0))).map_err(|e| e.to_string())?;
    if count >= MAX_MEMORIES {
        return Err(format!("A bot keeps up to {MAX_MEMORIES} memories. Remove some first."));
    }
    let duplicate: Option<String> = store.db.prepare_cached("SELECT id FROM bot_memories WHERE bot_id=?1 AND lower(content)=lower(?2)").and_then(|mut statement| statement.query_row(params![bot_id, content], |r| r.get(0)).optional()).map_err(|e| e.to_string())?;
    if let Some(existing) = duplicate {
        return memories(store, bot_id)?.into_iter().find(|memory| memory.id == existing).ok_or_else(|| "Memory not found.".into());
    }
    let id = crate::storage::id();
    let now = crate::storage::now();
    store.in_transaction(|| {
        store.db.prepare_cached("INSERT INTO bot_memories(id,bot_id,content,source,created_at) VALUES(?1,?2,?3,?4,?5)").and_then(|mut statement| statement.execute(params![id, bot_id, content, source, now])).map_err(|e| e.to_string())?;
        bump_memory_version(store, bot_id)?;
        log(store, bot_id, "memory", &format!("Remembered: {}", content.chars().take(120).collect::<String>()), json!({"source": source}))
    })?;
    Ok(Memory { id, content, source: source.into(), created_at: now })
}

fn bump_memory_version(store: &Store, bot_id: &str) -> Result<()> {
    store.db.prepare_cached("UPDATE bots SET memory_version=memory_version+1 WHERE id=?1").and_then(|mut statement| statement.execute([bot_id])).map_err(|e| e.to_string())?;
    Ok(())
}

pub(crate) fn forget(store: &Store, bot_id: &str, memory_id: &str) -> Result<()> {
    store.in_transaction(|| {
        let removed = store.db.prepare_cached("DELETE FROM bot_memories WHERE id=?1 AND bot_id=?2").and_then(|mut statement| statement.execute(params![memory_id, bot_id])).map_err(|e| e.to_string())?;
        if removed == 0 {
            return Err("That memory was already removed.".into());
        }
        bump_memory_version(store, bot_id)?;
        log(store, bot_id, "memory", "Forgot a memory", json!({}))
    })
}

pub(crate) fn threads(store: &Store, bot_id: &str) -> Result<Vec<Thread>> {
    let mut statement = store.db.prepare_cached("SELECT channel_id,external_id,session_id,updated_at FROM bot_threads WHERE bot_id=?1 ORDER BY updated_at DESC").map_err(|e| e.to_string())?;
    let rows = statement
        .query_map([bot_id], |r| Ok(Thread { channel_id: r.get(0)?, external_id: r.get(1)?, session_id: r.get(2)?, updated_at: r.get(3)? }))
        .map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())
}

/// Every conversation the bot owns: its channel threads and the conversations `/new`
/// detached (`bot_detached_threads`). The kill switch, Reset and Delete reach both kinds;
/// the Conversations list stays [`threads`], which names each row by its channel.
pub(crate) fn owned_sessions(store: &Store, bot_id: &str) -> Result<Vec<String>> {
    let mut statement = store
        .db
        .prepare(
            "SELECT session_id FROM bot_threads WHERE bot_id=?1
             UNION ALL
             SELECT session_id FROM bot_detached_threads WHERE bot_id=?1",
        )
        .map_err(|e| e.to_string())?;
    let rows = statement.query_map([bot_id], |r| r.get::<_, String>(0)).map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())
}

/// The bot's detached (`/new`) conversation rows. Nothing cascades from `bots` to them by
/// bot, so Reset and Delete remove them in their own transaction.
fn delete_detached(store: &Store, bot_id: &str) -> Result<()> {
    store.db.execute("DELETE FROM bot_detached_threads WHERE bot_id=?1", [bot_id]).map_err(|e| e.to_string())?;
    Ok(())
}

/// The bot that owns a task, if the task is a bot conversation.
pub(crate) fn owner_of(store: &Store, session_id: &str) -> Result<Option<(Bot, Thread)>> {
    let found: Option<(String, Thread)> = store
        .db
        .query_row("SELECT bot_id,channel_id,external_id,session_id,updated_at FROM bot_threads WHERE session_id=?1", [session_id], |r| {
            Ok((r.get(0)?, Thread { channel_id: r.get(1)?, external_id: r.get(2)?, session_id: r.get(3)?, updated_at: r.get(4)? }))
        })
        .optional()
        .map_err(|e| e.to_string())?;
    match found {
        Some((bot, thread)) => Ok(Some((get(store, &bot)?, thread))),
        None => Ok(None),
    }
}

/// How many team levels [`conversation_through_team`] climbs (a worker of a worker of a lead…)
/// before it gives up with an error.
const MAX_TEAM_DEPTH: usize = 16;

/// The bot conversation a task belongs to: the thread that owns it, or the conversation that
/// leads its team. A detached conversation (`/new`) keeps its bot but has no channel thread.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Conversation {
    pub bot: Bot,
    pub thread: Option<Thread>,
}

/// The bot whose Design policy applies to a task, including detached conversations and
/// nested team workers. An unreadable owner or team chain is an error so callers fail closed.
pub(crate) fn owner_through_team(store: &Store, session_id: &str) -> Result<Option<Bot>> {
    Ok(conversation_through_team(store, session_id)?.map(|conversation| conversation.bot))
}

/// The conversation a task's requests are routed through: a bot thread is its own, a team
/// worker's is the thread that leads its team, however many levels up. An unreadable owner or
/// team chain is an error so callers fail closed.
pub(crate) fn conversation_through_team(store: &Store, session_id: &str) -> Result<Option<Conversation>> {
    let mut current = session_id.to_owned();
    let mut seen = std::collections::HashSet::from([current.clone()]);
    let mut owner = store.db.prepare(
        "SELECT bot_id FROM bot_threads WHERE session_id=?1
         UNION ALL SELECT bot_id FROM bot_detached_threads WHERE session_id=?1 LIMIT 1",
    ).map_err(|e| e.to_string())?;
    for _ in 0..MAX_TEAM_DEPTH {
        let bot_id: Option<String> = owner.query_row([&current], |row| row.get(0))
            .optional().map_err(|e| e.to_string())?;
        if let Some(bot_id) = bot_id {
            let conversation = match owner_of(store, &current)? {
                Some((bot, thread)) => Conversation { bot, thread: Some(thread) },
                None => Conversation { bot: get(store, &bot_id)?, thread: None },
            };
            return Ok(Some(conversation));
        }
        match crate::architect::parent_of(store, &current)? {
            None => return Ok(None),
            Some(lead) if !seen.insert(lead.clone()) => {
                return Err("The task's team chain loops.".into());
            }
            Some(lead) => current = lead,
        }
    }
    Err("The task's team chain is too deep.".into())
}

/// Frees the channel address for /new while keeping the previous task's Design policy.
pub(crate) fn detach_thread(store: &Store, session_id: &str) -> Result<()> {
    let tx = store.db.unchecked_transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT INTO bot_detached_threads(session_id,bot_id)
         SELECT session_id,bot_id FROM bot_threads WHERE session_id=?1",
        [session_id],
    ).map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM bot_threads WHERE session_id=?1", [session_id])
        .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

/// The task for a conversation thread, created on first use in the bot's workspace.
pub(crate) fn thread_session(store: &Store, bot: &Bot, channel_id: &str, external_id: &str, title: &str) -> Result<(String, bool)> {
    let existing: Option<String> = store
        .db
        .query_row("SELECT session_id FROM bot_threads WHERE bot_id=?1 AND channel_id=?2 AND external_id=?3", params![bot.id, channel_id, external_id], |r| r.get(0))
        .optional()
        .map_err(|e| e.to_string())?;
    if let Some(session) = existing {
        // Only a missing row makes the thread stale: a task with an unreadable field still exists.
        if store.require_session(&session).is_ok() {
            sync_thread_profile(store, bot, &session)?;
            store.db.execute("UPDATE bot_threads SET updated_at=?2 WHERE session_id=?1", params![session, crate::storage::now()]).map_err(|e| e.to_string())?;
            return Ok((session, false));
        }
        store.db.execute("DELETE FROM bot_threads WHERE session_id=?1", [session]).map_err(|e| e.to_string())?;
    }
    let task = store.create_session(&bot.project_id, &bot.provider, &bot.model, &bot.mode)?;
    store.update(&task.id, Some(clean(title, 120)), None, None, None)?;
    if !bot.reasoning_effort.is_empty() {
        store.db.execute("UPDATE sessions SET reasoning_effort=?2 WHERE id=?1", params![task.id, bot.reasoning_effort]).map_err(|e| e.to_string())?;
    }
    store
        .db
        .execute("INSERT INTO bot_threads(bot_id,channel_id,external_id,session_id,updated_at) VALUES(?1,?2,?3,?4,?5)", params![bot.id, channel_id, external_id, task.id, crate::storage::now()])
        .map_err(|e| e.to_string())?;
    Ok((task.id, true))
}

/// Records that a thread has seen the current brief.
pub(crate) fn mark_briefed(store: &Store, session_id: &str, version: i64) -> Result<()> {
    store.db.execute("UPDATE bot_threads SET brief_version=?2 WHERE session_id=?1", params![session_id, version]).map_err(|e| e.to_string())?;
    Ok(())
}

pub(crate) fn brief_version_of(store: &Store, session_id: &str) -> Result<i64> {
    store.db.query_row("SELECT brief_version FROM bot_threads WHERE session_id=?1", [session_id], |r| r.get(0)).map_err(|e| e.to_string())
}

/// Where proactive messages go: the bot's chosen channel thread, else its latest thread.
pub(crate) fn set_notify_target(store: &Store, bot_id: &str, channel_id: Option<&str>, thread: Option<&str>) -> Result<()> {
    store.db.execute("UPDATE bots SET notify_channel_id=?2,notify_thread=?3 WHERE id=?1", params![bot_id, channel_id, thread]).map_err(|e| e.to_string())?;
    Ok(())
}

/// Project IDs that belong to bots, so ordinary task lists can leave them out.
pub(crate) fn project_ids(store: &Store) -> Result<Vec<String>> {
    let mut statement = store.db.prepare("SELECT project_id FROM bots").map_err(|e| e.to_string())?;
    let rows = statement.query_map([], |r| r.get(0)).map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())
}

// --- Desktop commands -------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BotDetail {
    bot: Bot,
    memories: Vec<Memory>,
    schedules: Vec<schedule::Schedule>,
    channels: Vec<channels::Channel>,
    pairings: Vec<channels::Pairing>,
    threads: Vec<Thread>,
    rules: Vec<guard::Rule>,
    /// The local server's port, for web chat links and the WhatsApp webhook URL.
    server_port: u16,
}

fn guard_main(window: &tauri::WebviewWindow) -> Result<()> {
    if window.label() != "main" {
        return Err("Bots are managed from the main window.".into());
    }
    Ok(())
}

/// A bot plus its desktop conversation, for the sidebar.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BotSummary {
    #[serde(flatten)]
    bot: Bot,
    desktop_session: Option<String>,
    /// The latest thing said in the desktop conversation, flattened to one short line for the sidebar.
    pub(crate) last_message: Option<LastMessage>,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct LastMessage {
    pub role: String,
    pub text: String,
    pub at: i64,
}

const PREVIEW_CHARS: usize = 160;

/// Markdown and whitespace flattened to one line, cut to a sidebar-sized preview.
/// One line of the message as the user saw it: folded context such as the bot brief is left out.
fn preview(content: &str) -> String {
    let plain: String = channels::web::visible(content).chars().filter(|c| !matches!(c, '*' | '_' | '`' | '#' | '>')).collect();
    let line = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= PREVIEW_CHARS {
        return line;
    }
    let mut cut: String = line.chars().take(PREVIEW_CHARS).collect();
    cut.push('…');
    cut
}

fn last_message(store: &Store, session: &str) -> Result<Option<LastMessage>> {
    store
        .db
        .query_row(
            "SELECT role, substr(content,1,4096), created_at FROM messages WHERE session_id=?1 AND role IN ('user','assistant') AND trim(content)<>'' ORDER BY id DESC LIMIT 1",
            params![session],
            |r| Ok(LastMessage { role: r.get(0)?, text: preview(&r.get::<_, String>(1)?), at: r.get(2)? }),
        )
        .optional()
        .map_err(|e| e.to_string())
}

pub(crate) fn summaries(store: &Store) -> Result<Vec<BotSummary>> {
    list(store)?
        .into_iter()
        .map(|bot| {
            let desktop_session = store
                .db
                .query_row("SELECT session_id FROM bot_threads WHERE bot_id=?1 AND channel_id=?2", params![bot.id, DESKTOP], |r| r.get(0))
                .optional()
                .map_err(|e| e.to_string())?;
            let last_message = match desktop_session.as_deref() { Some(session) => last_message(store, session)?, None => None };
            Ok(BotSummary { bot, desktop_session, last_message })
        })
        .collect()
}

#[tauri::command]
pub async fn bots_list(state: State<'_, AppState>) -> Result<Vec<BotSummary>> {
    summaries(&*state.store.lock().map_err(|e| e.to_string())?)
}

/// The bot's conversation in this app, created on first use, so the sidebar can open it.
#[tauri::command]
pub async fn bot_desktop_thread(app: tauri::AppHandle, state: State<'_, AppState>, bot_id: String) -> Result<String> {
    let (session, created) = {
        let store = crate::task_mode_gate::write_then_lock(&state.store)?;
        let bot = get(&store, &bot_id)?;
        thread_session(&store, &bot, DESKTOP, DESKTOP, &format!("{} · You", bot.name))?
    };
    if created {
        let _ = app.emit("sessions-changed", ());
        let _ = app.emit("bots-changed", ());
    }
    Ok(session)
}

#[tauri::command]
pub async fn bot_detail(state: State<'_, AppState>, bot_id: String) -> Result<BotDetail> {
    let store = state.store.lock().map_err(|e| e.to_string())?;
    Ok(BotDetail {
        bot: get(&store, &bot_id)?,
        memories: memories(&store, &bot_id)?,
        schedules: schedule::list(&store, &bot_id)?,
        channels: channels::list(&store, &bot_id)?,
        pairings: channels::pairings(&store, &bot_id)?,
        threads: threads(&store, &bot_id)?,
        rules: guard::rules(&store, &bot_id)?,
        server_port: channels::http::port(),
    })
}

#[tauri::command]
pub async fn bot_create(app: tauri::AppHandle, window: tauri::WebviewWindow, state: State<'_, AppState>, input: BotInput) -> Result<Bot> {
    guard_main(&window)?;
    let bot = create(&*state.store.lock().map_err(|e| e.to_string())?, &input, &workspace_root())?;
    let _ = app.emit("bots-changed", ());
    Ok(bot)
}

#[tauri::command]
pub async fn bot_update(app: tauri::AppHandle, window: tauri::WebviewWindow, state: State<'_, AppState>, bot_id: String, input: BotInput) -> Result<Bot> {
    guard_main(&window)?;
    let _mode_gate = crate::task_mode_gate::write();
    let bot = update(&*state.store.lock().map_err(|e| e.to_string())?, &bot_id, &input)?;
    let _ = app.emit("bots-changed", ());
    Ok(bot)
}

#[tauri::command]
pub async fn bot_set_paused(app: tauri::AppHandle, window: tauri::WebviewWindow, state: State<'_, AppState>, bot_id: String, paused: bool) -> Result<Bot> {
    guard_main(&window)?;
    if paused {
        gateway::stop_bot(&app, &bot_id).await;
    }
    let bot = set_paused(&*state.store.lock().map_err(|e| e.to_string())?, &bot_id, paused)?;
    let _ = app.emit("bots-changed", ());
    Ok(bot)
}

#[tauri::command]
pub async fn bot_reset(app: tauri::AppHandle, window: tauri::WebviewWindow, state: State<'_, AppState>, bot_id: String) -> Result<Bot> {
    guard_main(&window)?;
    gateway::stop_bot(&app, &bot_id).await;
    let mut cleanup = ColdCleanup::default();
    let bot = cleanup.reset(&*state.store.lock().map_err(|e| e.to_string())?, &bot_id)?;
    drop(cleanup);
    let _ = app.emit("bot-shared-channel-changed", json!({}));
    let _ = app.emit("bots-changed", ());
    let _ = app.emit("sessions-changed", ());
    Ok(bot)
}

#[tauri::command]
pub async fn bot_delete(app: tauri::AppHandle, window: tauri::WebviewWindow, state: State<'_, AppState>, bot_id: String) -> Result<()> {
    guard_main(&window)?;
    gateway::stop_bot(&app, &bot_id).await;
    channels::stop_bot_channels(&app, &bot_id).await;
    let mut cleanup = ColdCleanup::default();
    cleanup.delete(&*state.store.lock().map_err(|e| e.to_string())?, &bot_id)?;
    drop(cleanup);
    let _ = app.emit("bot-shared-channel-changed", json!({}));
    let _ = app.emit("bots-changed", ());
    let _ = app.emit("sessions-changed", ());
    Ok(())
}

#[tauri::command]
pub async fn bot_remember(app: tauri::AppHandle, state: State<'_, AppState>, bot_id: String, content: String) -> Result<Memory> {
    let memory = remember(&*state.store.lock().map_err(|e| e.to_string())?, &bot_id, &content, "user")?;
    let _ = app.emit("bots-changed", ());
    Ok(memory)
}

#[tauri::command]
pub async fn bot_forget(app: tauri::AppHandle, state: State<'_, AppState>, bot_id: String, memory_id: String) -> Result<()> {
    forget(&*state.store.lock().map_err(|e| e.to_string())?, &bot_id, &memory_id)?;
    let _ = app.emit("bots-changed", ());
    Ok(())
}

#[tauri::command]
pub async fn bot_activity(state: State<'_, AppState>, bot_id: String, before: Option<i64>) -> Result<Vec<Activity>> {
    activity(&*state.store.lock().map_err(|e| e.to_string())?, &bot_id, before, 100)
}

#[tauri::command]
pub async fn bot_project_ids(state: State<'_, AppState>) -> Result<Vec<String>> {
    project_ids(&*state.store.lock().map_err(|e| e.to_string())?)
}

/// Sends a message to the bot from the desktop app, in its desktop conversation.
#[tauri::command]
pub async fn bot_message(
    app: tauri::AppHandle,
    bot_id: String,
    text: String,
    image_ids: Option<Vec<String>>,
    moodboard_ids: Option<Vec<String>>,
    force_queue: Option<bool>,
) -> Result<String> {
    gateway::deliver_with_queue(
        &app,
        gateway::Inbound {
            bot_id,
            channel_id: DESKTOP.into(),
            thread: DESKTOP.into(),
            sender_id: DESKTOP.into(),
            sender_name: "You".into(),
            text,
            trusted: true,
            image_ids,
            moodboard_ids,
        },
        force_queue.unwrap_or(false),
    )
    .await
}

#[tauri::command]
pub async fn bot_set_capabilities(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    bot_id: String,
    skills: Vec<String>,
    mcp: Vec<String>,
) -> Result<Bot> {
    guard_main(&window)?;
    let bot = set_capabilities(
        &*state.store.lock().map_err(|e| e.to_string())?,
        &bot_id,
        &skills,
        &mcp,
    )?;
    let _ = app.emit("bots-changed", ());
    Ok(bot)
}

/// Starts an ordinary task with a bot (or none). The window then applies the bot's harness and model.
#[tauri::command]
pub async fn bot_assign_task(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    session_id: String,
    bot_id: Option<String>,
) -> Result<Option<Bot>> {
    guard_main(&window)?;
    assign_task(
        &*state.store.lock().map_err(|e| e.to_string())?,
        &session_id,
        bot_id.as_deref(),
    )
}

#[tauri::command]
pub async fn bot_task_links(
    state: State<'_, AppState>,
) -> Result<std::collections::HashMap<String, String>> {
    task_links(&*state.store.lock().map_err(|e| e.to_string())?)
}

/// The brief a bot task's next message carries, or nothing when the task has no bot or has
/// seen this version. Skills are the bot's plus the project's, deduplicated by id; the bot's
/// ride in the prompt, so nothing is written into a checkout other tasks may share.
/// The app goes through `task_brief_shared`; this form serves tests on a bare store.
#[cfg(test)]
pub(crate) fn task_brief(
    store: &Store,
    library: Option<&crate::skills::Library>,
    session_id: &str,
) -> Result<Option<String>> {
    task_brief_with(store, library, session_id, || {
        crate::skill_manager::disabled_for(session_id)
    })
}

/// `task_brief` for the app's shared store: the session's switched-off skills are read (a
/// settings file and the database) with the store unlocked, so other commands are never kept
/// waiting on that I/O. Nothing is read when the task has no brief due.
fn task_brief_shared(
    store: &std::sync::Mutex<Store>,
    library: Option<&crate::skills::Library>,
    session_id: &str,
    disabled: impl FnOnce() -> std::collections::BTreeSet<String>,
) -> Result<Option<String>> {
    let due = {
        let store = store.lock().map_err(|e| e.to_string())?;
        task_bot(&store, session_id)?.is_some_and(|(bot, seen)| seen != bot.memory_version)
    };
    if !due {
        return Ok(None);
    }
    let disabled = disabled();
    let store = store.lock().map_err(|e| e.to_string())?;
    task_brief_with(&store, library, session_id, || disabled)
}

/// `disabled` gives the session's switched-off skills (All projects and its project): they are
/// neither inlined nor announced as installed.
fn task_brief_with(
    store: &Store,
    library: Option<&crate::skills::Library>,
    session_id: &str,
    disabled: impl FnOnce() -> std::collections::BTreeSet<String>,
) -> Result<Option<String>> {
    let Some((bot, seen)) = task_bot(store, session_id)? else {
        return Ok(None);
    };
    if seen == bot.memory_version {
        return Ok(None);
    }
    let task = store.session(session_id)?;
    let root = store.workspace_root(&task.project_id, Some(session_id))?;
    let project = library
        .map(|l| l.project_active(&task.provider, &root))
        .unwrap_or_default();
    let mut resolved = crate::skills::scoped::resolve(&bot.skills, &project);
    let disabled = disabled();
    let mut skipped = Vec::new();
    if let Some(library) = library {
        let ids: Vec<String> = resolved.iter().map(|r| r.id.clone()).collect();
        let (kept, off) = library.without_switched_off(&ids, &disabled);
        resolved.retain(|r| kept.contains(&r.id));
        skipped = off;
    }
    let files = crate::skills::scoped::has_skill_folder(&task.provider);
    // Harnesses with skill folders already read the project's; the rest get every skill as text.
    let inline: Vec<String> = resolved
        .iter()
        .filter(|r| !files || r.provenance == "bot")
        .map(|r| r.id.clone())
        .collect();
    let installed: Vec<String> = resolved
        .iter()
        .filter(|r| files && r.provenance != "bot")
        .map(|r| {
            format!(
                "{} ({})",
                r.id,
                if r.provenance == "both" {
                    "bot and project"
                } else {
                    "project"
                }
            )
        })
        .collect();
    let (text, more) = library
        .map(|l| l.prompt_text_filtered(&inline, &disabled))
        .unwrap_or_default();
    skipped.extend(more);
    let memories = memories(store, &bot.id)?;
    store
        .db
        .execute(
            "UPDATE bot_tasks SET brief_version=?2 WHERE session_id=?1",
            params![session_id, bot.memory_version],
        )
        .map_err(|e| e.to_string())?;
    Ok(Some(format!(
        "{}{}",
        brief::compose(&bot, &memories, brief::TASK, ""),
        brief::skills(&text, &installed, &skipped)
    )))
}

#[tauri::command]
pub async fn bot_task_brief(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    session_id: String,
) -> Result<Option<String>> {
    let library = crate::skills::library(&app).ok();
    let store = state.store.clone();
    crate::blocking(move || {
        task_brief_shared(&store, library.as_ref(), &session_id, || {
            crate::skill_manager::disabled_for(&session_id)
        })
    })
    .await
}

/// Settle old assignments before any work can start. Cache errors too: retrying deferred
/// recovery after the window opens could mark this launch's assignments as interrupted.
pub(crate) fn recover_at_startup(store: &Store) -> Result<()> {
    store
        .bot_startup_recovery
        .get_or_init(|| startup_prepare(store))
        .clone()
}

/// Prepares the bot schema and recovers interrupted deliveries before startup.
pub(crate) fn startup_prepare(store: &Store) -> Result<()> {
    let db = &store.db;
    let run_upgrade = || {
        let version: i64 = db
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(|error| format!("Could not read the schema version: {error}"))?;
        if version > crate::storage::SCHEMA_VERSION {
            return Ok(());
        }
        upgrade(db)
    };
    let upgraded = crate::storage::with_migration_pragmas(db, true, || {
        store.in_transaction_immediate(run_upgrade)
    });
    if let Err(error) = upgraded {
        eprintln!("Could not upgrade the bots table: {error}");
    }
    shared_channels::reconcile_in_progress(store)
}

#[cfg(test)]
mod startup_tests {
    use super::*;

    struct TestDatabase(PathBuf);
    impl Drop for TestDatabase {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn store_with_interrupted_delivery() -> Store {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        // The recovery SQL only needs these delivery fields. Disable foreign keys
        // while building the fixture so we can simulate a legacy bots table.
        store.db.execute_batch(
            "PRAGMA foreign_keys=OFF;
             INSERT INTO bot_shared_channel_deliveries
               (id,channel_id,message_id,bot_id,session_id,status,created_at,updated_at)
             VALUES('delivery','channel','message','bot','task','in_progress',1,1);
             PRAGMA foreign_keys=ON;",
        ).unwrap();
        store
    }

    fn assert_delivery_reconciled(store: &Store) {
        let status: String = store.db.query_row(
            "SELECT status FROM bot_shared_channel_deliveries WHERE id='delivery'",
            [],
            |row| row.get(0),
        ).unwrap();
        assert_eq!(status, "failed");
    }

    #[test]
    fn v25_without_a_bots_table_migrates_bot_profile_columns() {
        let path = TestDatabase(std::env::temp_dir().join(format!("pandacode-bots-{}.db", crate::storage::id())));
        let store = Store::open(&path.0).unwrap();
        store.db.execute_batch(
            "PRAGMA foreign_keys=OFF; DROP TABLE bot_tasks; DROP TABLE bots; PRAGMA user_version=25;",
        ).unwrap();
        drop(store);

        let store = Store::open(&path.0).unwrap();
        for column in ["soul", "skills", "mcp"] {
            assert!(has_bot_column(&store.db, column).unwrap(), "missing bots.{column}");
        }
        store.db.prepare("SELECT session_id,bot_id,brief_version FROM bot_tasks").unwrap();
        let version: i64 = store.db.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap();
        assert_eq!(version, crate::storage::SCHEMA_VERSION);
    }

    #[test]
    fn v25_with_partial_bot_activity_migrates_bot_profile_columns() {
        let path = TestDatabase(std::env::temp_dir().join(format!("pandacode-bots-{}.db", crate::storage::id())));
        let store = Store::open(&path.0).unwrap();
        store.db.execute_batch(
            "DROP TABLE bot_activity;
             CREATE TABLE bot_activity(id INTEGER PRIMARY KEY, kind TEXT);
             INSERT INTO bot_activity VALUES(1,'legacy');
             ALTER TABLE bots DROP COLUMN soul;
             ALTER TABLE bots DROP COLUMN skills;
             ALTER TABLE bots DROP COLUMN mcp;
             DROP TABLE bot_tasks;
             PRAGMA user_version=25;",
        ).unwrap();
        drop(store);

        let store = Store::open(&path.0).unwrap();
        let version: i64 = store.db.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap();
        assert_eq!(version, crate::storage::SCHEMA_VERSION);
        for column in ["soul", "skills", "mcp"] {
            assert!(has_bot_column(&store.db, column).unwrap(), "missing bots.{column}");
        }
        store.db.prepare("SELECT session_id,bot_id,brief_version FROM bot_tasks").unwrap();
        let kind: String = store.db.query_row("SELECT kind FROM bot_activity WHERE id=1", [], |row| row.get(0)).unwrap();
        assert_eq!(kind, "legacy");
    }

    #[test]
    fn startup_prepare_restores_steady_storage_pragmas() {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        store.db.execute_batch(
            "DROP INDEX bots_project;
             PRAGMA temp_store=FILE;
             PRAGMA cache_size=-65536;",
        ).unwrap();

        startup_prepare(&store).unwrap();

        let temp_store: i64 = store.db.pragma_query_value(None, "temp_store", |row| row.get(0)).unwrap();
        let cache_size: i64 = store.db.pragma_query_value(None, "cache_size", |row| row.get(0)).unwrap();
        assert_eq!((temp_store, cache_size), (2, -8192));
        assert!(store.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='index' AND name='bots_project')",
            [],
            |row| row.get::<_, bool>(0),
        ).unwrap());
    }

    #[test]
    fn startup_prepare_keeps_published_drafts_in_sidebar_order() {
        let path = TestDatabase(std::env::temp_dir().join(format!("pandacode-bots-{}.db", crate::storage::id())));
        let store = Store::open(&path.0).unwrap();
        store.db.execute_batch(
            "INSERT INTO projects(id,name,path) VALUES('project','Project','/project');
             INSERT INTO sessions(id,project_id,title,provider,model,mode,status,created_at,updated_at,draft,sidebar_order)
             VALUES('ranked','project','Ranked','codex','default','ask','idle',1,1,0,0),
                   ('draft','project','Draft','codex','default','ask','idle',2,2,1,NULL);",
        ).unwrap();
        drop(store);

        let store = Store::open(&path.0).unwrap();
        startup_prepare(&store).unwrap();
        store.db.execute("UPDATE sessions SET draft=0 WHERE id='draft'", []).unwrap();
        let rank = |id| store.db.query_row(
            "SELECT sidebar_order FROM sessions WHERE id=?1",
            [id],
            |row| row.get::<_, Option<i64>>(0),
        ).unwrap();
        assert_eq!((rank("draft"), rank("ranked")), (Some(0), Some(1)));
    }

    #[test]
    fn startup_prepare_checks_schema_after_waiting_for_the_writer() {
        thread_local! {
            static MIGRATION: std::cell::RefCell<Option<rusqlite::Connection>> = const {
                std::cell::RefCell::new(None)
            };
        }

        let path = TestDatabase(std::env::temp_dir().join(format!("pandacode-bots-{}.db", crate::storage::id())));
        let store = Store::open(&path.0).unwrap();
        let writer = rusqlite::Connection::open(&path.0).unwrap();
        writer.execute_batch(
            "PRAGMA foreign_keys=OFF;
             BEGIN IMMEDIATE;
             DROP TABLE bots;
             CREATE TABLE bots(id TEXT PRIMARY KEY, project_id TEXT, future_profile BLOB);
             PRAGMA user_version=39;",
        ).unwrap();
        MIGRATION.with(|migration| migration.replace(Some(writer)));
        // Commit on the first attempt to acquire the writer lock, then let SQLite retry.
        store.db.busy_handler(Some(|_| {
            MIGRATION.with(|migration| {
                migration.take().is_some_and(|writer| writer.execute_batch("COMMIT").is_ok())
            })
        })).unwrap();

        assert_eq!(startup_prepare(&store), Ok(()));
        let (version, columns, has_project_index): (i64, i64, bool) = store.db.query_row(
            "SELECT (SELECT user_version FROM pragma_user_version),
                    (SELECT count(*) FROM pragma_table_info('bots')),
                    EXISTS(SELECT 1 FROM sqlite_schema WHERE name='bots_project')",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        ).unwrap();
        assert_eq!((version, columns, has_project_index), (39, 3, false));
    }

    #[test]
    fn startup_prepare_reconciles_deliveries_even_when_optional_index_is_blocked() {
        let store = store_with_interrupted_delivery();
        store.db.execute_batch(
            "DROP INDEX IF EXISTS bot_activity_model_switch;
             CREATE TABLE bot_activity_model_switch(id INTEGER);
             DROP INDEX IF EXISTS bots_project;",
        ).unwrap();

        assert_eq!(startup_prepare(&store), Ok(()));
        assert_delivery_reconciled(&store);
        assert!(store.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='index' AND name='bots_project')",
            [],
            |row| row.get::<_, bool>(0),
        ).unwrap());
    }

    #[test]
    fn startup_prepare_preserves_newer_schema_and_rolls_back_failed_upgrade() {
        let store = store_with_interrupted_delivery();
        store.db.execute_batch(
            "PRAGMA foreign_keys=OFF;
             DROP TABLE bots;
             CREATE TABLE bots(id TEXT PRIMARY KEY);
             PRAGMA foreign_keys=ON;
             PRAGMA user_version=39;",
        ).unwrap();
        assert_eq!(startup_prepare(&store), Ok(()));
        assert_delivery_reconciled(&store);
        let columns: i64 = store.db.query_row(
            "SELECT count(*) FROM pragma_table_info('bots')",
            [],
            |row| row.get(0),
        ).unwrap();
        assert_eq!(columns, 1);

        // Drop a table outside the recovery queries so we can verify both rollback
        // and successful reconciliation against the surviving delivery tables.
        store.db.pragma_update(None, "user_version", crate::storage::SCHEMA_VERSION).unwrap();
        store.db.execute_batch(
            "PRAGMA foreign_keys=OFF;
             DROP TABLE bots;
             CREATE VIEW bots AS SELECT 'b' AS id;
             PRAGMA foreign_keys=ON;
             DROP TABLE bot_memories;
             DROP INDEX IF EXISTS bot_activity_model_switch;
             UPDATE bot_shared_channel_deliveries SET status='in_progress';",
        ).unwrap();
        assert_eq!(startup_prepare(&store), Ok(()));
        assert_delivery_reconciled(&store);
        assert!(!store.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name IN ('bot_memories','bot_activity_model_switch'))",
            [],
            |row| row.get::<_, bool>(0),
        ).unwrap());
    }
}

/// Starts the scheduler and channel connections once the app is ready.
pub(crate) fn start(app: &tauri::AppHandle) {
    // Before the scheduler or any window reads a bot, so older databases have the profile columns.
    let prepared = app
        .state::<AppState>()
        .store
        .lock()
        .map_err(|e| e.to_string())
        .and_then(|store| recover_at_startup(&store));
    if let Err(error) = prepared {
        eprintln!("Could not prepare bots at startup: {error}");
    }
    schedule::start(app.clone());
    channels::start_all(app.clone());
}

/// Called when any task's run ends; replies for bot conversations go back to their channel.
pub(crate) fn run_finished(app: &tauri::AppHandle, session_id: &str, successful: bool) {
    let app = app.clone();
    let session_id = session_id.to_owned();
    tauri::async_runtime::spawn(async move {
        let reply = app.state::<AppState>().store.lock().ok()
            .and_then(|store| shared_channels::latest_reply(&store, &session_id).ok())
            .unwrap_or_default();
        if gateway::run_finished(&app, &session_id, successful).await {
            shared_channels::run_finished(&app, &session_id, successful, &reply).await;
        }
    });
}

/// Called when a run asks for approval; bot conversations forward it to their channel.
/// `lasting_only`: approving would grant a lasting permission, so no allow rule answers it.
/// `design_approval_required`: the host requires approval for this individual Design write.
pub(crate) fn approval_requested(
    app: &tauri::AppHandle,
    session_id: &str,
    request_id: &str,
    text: &str,
    lasting_only: bool,
    design_approval_required: bool,
) {
    let (app, session_id, request_id, text) = (app.clone(), session_id.to_owned(), request_id.to_owned(), text.to_owned());
    tauri::async_runtime::spawn(async move {
        gateway::approval_requested(&app, &session_id, &request_id, &text, lasting_only, design_approval_required).await;
    });
}

/// The run withdrew these approvals (its pooled account changed): bot conversations stop
/// waiting on them (`gateway::approvals_withdrawn`).
pub(crate) fn approvals_withdrawn(session_id: &str, request_ids: &[String]) {
    gateway::approvals_withdrawn(session_id, request_ids);
}

pub(crate) fn forget_run_approvals(session_id: &str, run_id: &str) {
    gateway::forget_run_approvals(session_id, run_id);
}

/// Logs activity from async code without holding the store lock across an await.
pub(crate) fn note(app: &tauri::AppHandle, bot_id: &str, kind: &str, summary: &str, detail: Value) {
    let state = app.state::<AppState>();
    let result = state.store.lock().map_err(|e| e.to_string()).and_then(|store| log(&store, bot_id, kind, summary, detail));
    if let Err(error) = result {
        eprintln!("Could not record bot activity: {error}");
    }
}

#[cfg(test)]
mod skill_switch_tests {
    use super::*;

    fn library(root: &std::path::Path, names: &[&str]) -> crate::skills::Library {
        let library = crate::skills::Library::new(root.join("library"), root.join("home"));
        let source = || crate::skills::Source {
            kind: "folder".into(),
            location: "x".into(),
            git_ref: None,
            commit: None,
        };
        for name in names {
            library
                .import(
                    crate::skills::Kind::Skill,
                    vec![(
                        "SKILL.md".into(),
                        format!("---\nname: {name}\ndescription: {name} things\n---\nDo {name}.\n")
                            .into_bytes(),
                    )],
                    name,
                    source(),
                )
                .unwrap();
        }
        library
    }

    #[test]
    fn bots_task_brief_leaves_out_skills_switched_off_for_the_session() {
        let root =
            std::env::temp_dir().join(format!("pandacode-bot-switch-{}", crate::storage::id()));
        std::fs::create_dir_all(&root).unwrap();
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let library = library(&root, &["review", "lint", "keep"]);
        let checkout = root.join("project");
        std::fs::create_dir_all(&checkout).unwrap();
        let project = store.add_project(&checkout).unwrap();
        let main = store.workspace_root(&project.id, None).unwrap();
        for (id, harness) in [("lint", "claude"), ("keep", "claude")] {
            library
                .activate(
                    id,
                    harness,
                    crate::skills::Scope::Project,
                    Some(&main),
                    false,
                )
                .unwrap();
        }
        let input = BotInput {
            name: "Scout".into(),
            role: "r".into(),
            instructions: "i".into(),
            provider: "claude".into(),
            model: "default".into(),
            mode: "ask".into(),
            ..Default::default()
        };
        let bot = create(&store, &input, &root).unwrap();
        let bot = set_capabilities(&store, &bot.id, &["review".into()], &[]).unwrap();
        let task = store
            .create_session(&project.id, "claude", "default", "ask")
            .unwrap();
        assign_task(&store, &task.id, Some(&bot.id)).unwrap();
        let off = std::collections::BTreeSet::from(["review".to_string(), "lint".to_string()]);
        let brief = task_brief_with(&store, Some(&library), &task.id, || off)
            .unwrap()
            .unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        // Neither inlined (bot skill) nor announced as installed (project skill)…
        assert!(!brief.contains("Do review."), "{brief}");
        assert!(!brief.contains("lint (project)"), "{brief}");
        // …while skills that are on still are, and the brief says why the others are missing.
        assert!(brief.contains("keep (project)"), "{brief}");
        assert!(
            brief.contains("review is off in Skills.") && brief.contains("lint is off in Skills."),
            "{brief}"
        );
    }

    #[test]
    fn bots_task_brief_reads_switched_off_skills_with_the_store_unlocked() {
        let root =
            std::env::temp_dir().join(format!("pandacode-bot-unlocked-{}", crate::storage::id()));
        let checkout = root.join("project");
        std::fs::create_dir_all(&checkout).unwrap();
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let project = store.add_project(&checkout).unwrap();
        let input = BotInput {
            name: "Scout".into(),
            role: "r".into(),
            instructions: "i".into(),
            provider: "claude".into(),
            model: "default".into(),
            mode: "ask".into(),
            ..Default::default()
        };
        let bot = create(&store, &input, &root).unwrap();
        let plain = store
            .create_session(&project.id, "claude", "default", "ask")
            .unwrap();
        let task = store
            .create_session(&project.id, "claude", "default", "ask")
            .unwrap();
        assign_task(&store, &task.id, Some(&bot.id)).unwrap();
        let store = std::sync::Mutex::new(store);
        let never = || -> std::collections::BTreeSet<String> {
            panic!("switches are read only when a brief is due")
        };
        // No bot, no brief, no switch I/O.
        assert_eq!(
            task_brief_shared(&store, None, &plain.id, never).unwrap(),
            None
        );
        let mut read = false;
        let brief = task_brief_shared(&store, None, &task.id, || {
            read = true;
            assert!(
                store.try_lock().is_ok(),
                "the store is locked during switch I/O"
            );
            Default::default()
        })
        .unwrap();
        assert!(read && brief.is_some());
        // The brief goes once; the next message reads nothing.
        assert_eq!(
            task_brief_shared(&store, None, &task.id, never).unwrap(),
            None
        );
        std::fs::remove_dir_all(&root).unwrap();
    }
}

#[cfg(test)]
mod team_owner_tests {
    use super::*;

    struct Fixture {
        store: Store,
        root: std::path::PathBuf,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn fixture() -> Fixture {
        let root = std::env::temp_dir().join(format!("pandacode-bot-team-{}", crate::storage::id()));
        std::fs::create_dir_all(&root).unwrap();
        Fixture { store: Store::open(std::path::Path::new(":memory:")).unwrap(), root }
    }

    fn worker_of(store: &Store, project_id: &str, lead: &str, worker_id: &str) -> String {
        let worker = store.create_session(project_id, "claude", "default", "full").unwrap();
        store
            .db
            .execute(
                "INSERT INTO architect_workers(parent_session_id,worker_id,session_id) VALUES(?1,?2,?3)",
                params![lead, worker_id, worker.id],
            )
            .unwrap();
        worker.id
    }

    #[test]
    fn a_bots_team_workers_resolve_to_the_bot_through_their_lead() {
        let f = fixture();
        let input = BotInput { name: "Scout".into(), role: "Designer".into(), instructions: "Be brief.".into(), provider: "claude".into(), model: "default".into(), mode: "full".into(), ..Default::default() };
        let bot = create(&f.store, &input, &f.root).unwrap();
        let (lead, _) = thread_session(&f.store, &bot, "web", "thread-1", "Design").unwrap();
        let worker = worker_of(&f.store, &bot.project_id, &lead, "w1");
        let nested = worker_of(&f.store, &bot.project_id, &worker, "w2");
        // The worker alone is no bot thread; through its lead it is the bot's.
        assert!(owner_of(&f.store, &worker).unwrap().is_none());
        for session in [&lead, &worker, &nested] {
            let owner = owner_through_team(&f.store, session).unwrap().unwrap();
            assert_eq!(owner.id, bot.id, "{session}");
            assert_eq!(owner.mode, "full");
        }
        // An ordinary task and its workers have no bot.
        let task = f.store.create_session(&bot.project_id, "claude", "default", "full").unwrap();
        let helper = worker_of(&f.store, &bot.project_id, &task.id, "w3");
        assert!(owner_through_team(&f.store, &task.id).unwrap().is_none());
        assert!(owner_through_team(&f.store, &helper).unwrap().is_none());
    }

    #[test]
    fn an_unreadable_team_chain_fails_closed() {
        let f = fixture();
        let input = BotInput { name: "Scout".into(), role: "Designer".into(), instructions: "Be brief.".into(), provider: "claude".into(), model: "default".into(), mode: "ask".into(), ..Default::default() };
        let bot = create(&f.store, &input, &f.root).unwrap();
        let task = f.store.create_session(&bot.project_id, "claude", "default", "full").unwrap();
        let worker = worker_of(&f.store, &bot.project_id, &task.id, "w1");
        // A team table that cannot be read is an error, never "no bot".
        f.store.db.execute_batch("DROP TABLE architect_workers").unwrap();
        assert!(owner_through_team(&f.store, &worker).is_err());
    }
}
