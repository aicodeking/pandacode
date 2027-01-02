//! The task, sidebar and startup recovery statements `Store` runs, built at compile time so
//! they can use the prepared statement cache. Each comment names the index its query relies on;
//! `schema_v38::tests::hot_queries_use_their_indexes` checks the plans.

/// The first tables and indexes, also used to restore missing base indexes on open.
pub(super) const BASE_SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS projects(id TEXT PRIMARY KEY, name TEXT NOT NULL, path TEXT NOT NULL UNIQUE);
    CREATE TABLE IF NOT EXISTS sessions(id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
      title TEXT NOT NULL, provider TEXT NOT NULL, model TEXT NOT NULL, mode TEXT NOT NULL, status TEXT NOT NULL,
      created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, archived INTEGER NOT NULL DEFAULT 0, resume_id TEXT);
    CREATE TABLE IF NOT EXISTS messages(id INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
      role TEXT NOT NULL, content TEXT NOT NULL, created_at INTEGER NOT NULL);
    CREATE INDEX IF NOT EXISTS messages_session ON messages(session_id, id);
    CREATE INDEX IF NOT EXISTS messages_handoffs ON messages(session_id, id) WHERE role='handoff';";

/// A macro so the order can be spliced into `concat!` constants (see `SESSIONS_SQL`).
macro_rules! sidebar_order {
    () => {
        "pinned DESC,sidebar_order IS NULL,sidebar_order,COALESCE(MAX(last_response_at,last_prompt_at),last_response_at,last_prompt_at,created_at) DESC,id"
    };
}
pub(super) const SIDEBAR_ORDER: &str = sidebar_order!();
/// The sidebar listing: card previews only, built once at compile time so `sessions` can use
/// the prepared statement cache.
pub(super) const SESSIONS_SQL: &str = concat!(
    "SELECT id,project_id,title,provider,model,mode,status,created_at,updated_at,archived,resume_id,last_response_at,worktree_path,reasoning_effort,context_used_tokens,context_window,task_stage,CASE WHEN typeof(task_description)='text' THEN substr(task_description,1,512) ELSE task_description END,completed_at,goal_state,codex_settings,worktree_branch,last_prompt_at,pinned,sidebar_order,draft,limited_at,limited_until,resume_at_reset,remote_device,cloud FROM sessions WHERE draft IS NOT 1 AND NOT EXISTS(SELECT 1 FROM architect_workers WHERE session_id=sessions.id) ORDER BY ",
    sidebar_order!(),
    " LIMIT 500"
);
/// The whole order `reorder_sessions` rewrites, with each row's current rank.
pub(super) const REORDER_SQL: &str = concat!(
    "SELECT id,pinned,sidebar_order FROM sessions WHERE draft=0 AND id NOT IN (SELECT session_id FROM architect_workers) ORDER BY ",
    sidebar_order!()
);
/// `search_tasks`: a project's tasks newest first (`sessions_project`), each with its newest
/// user or assistant message matching ?2 (`messages_session_conversation`). That one lookup is
/// both the filter and the excerpt; `LIMIT -1` keeps SQLite from flattening the inner query
/// (or pushing the outer filter into it), which would run the lookup a second time. The inner
/// query streams as a co-routine, so the outer `LIMIT` still stops the walk early.
pub(super) const SEARCH_TASKS_SQL: &str = "SELECT id,title,updated_at,excerpt FROM (
      SELECT s.id,s.title,s.updated_at,
        (SELECT m.content FROM messages m WHERE m.session_id=s.id AND m.role IN ('user','assistant') AND m.content LIKE ?2 ESCAPE '\\' ORDER BY m.id DESC LIMIT 1) AS excerpt
      FROM sessions s LEFT JOIN architect_workers w ON w.session_id=s.id
      WHERE s.project_id=?1 AND s.draft IS NOT 1 AND w.session_id IS NULL
      ORDER BY s.updated_at DESC LIMIT -1)
    WHERE excerpt IS NOT NULL OR title LIKE ?2 ESCAPE '\\'
    ORDER BY updated_at DESC LIMIT ?3";
/// Usage-limit resumes that are due, through the `sessions_limit_resume` partial index.
pub(super) const DUE_LIMIT_RESUMES_SQL: &str = "SELECT id FROM sessions WHERE resume_at_reset=1 AND limited_until IS NOT NULL AND limited_until<=?1 AND archived=0 AND draft=0 ORDER BY limited_until LIMIT 50";
/// Through the `sessions_provider_resume` partial index (an equality on `resume_id` implies it is not NULL).
pub(super) const IMPORTED_TASK_SQL: &str = "SELECT id FROM sessions WHERE provider=?1 AND resume_id=?2 ORDER BY updated_at DESC LIMIT 1";
// Historical rows can use a BLOB containing the same identity bytes as the current TEXT key.
macro_rules! empty_draft {
    () => { "draft=1 AND pandacode_valid_utf8(id,0)
        AND (remote_device IS NULL OR pandacode_valid_utf8(remote_device,0))
        AND (worktree_path IS NULL OR pandacode_valid_utf8(worktree_path,0))
        AND NOT EXISTS(SELECT 1 FROM messages WHERE session_id IN (sessions.id,CAST(sessions.id AS BLOB)))" };
}
pub(super) const IS_EMPTY_DRAFT_SQL: &str = concat!("SELECT EXISTS(SELECT 1 FROM sessions WHERE id=?1 AND ", empty_draft!(), ")");
/// Through the `sessions_draft` partial index.
#[cfg(test)]
pub(super) const DISCARD_EMPTY_DRAFTS_SQL: &str = concat!("DELETE FROM sessions WHERE ", empty_draft!(), "
    AND NOT EXISTS(SELECT 1 FROM architect_workers WHERE session_id IN (sessions.id,CAST(sessions.id AS BLOB)))
    AND NOT EXISTS(SELECT 1 FROM architect_workers WHERE parent_session_id IN (sessions.id,CAST(sessions.id AS BLOB)))");
/// A project's links: its tasks through `sessions_project`, then each task's links by primary key.
pub(super) const PROJECT_LINKS_SQL: &str = "SELECT l.session_id,l.kind,l.number,l.url,l.title,l.state,l.checked_at FROM task_links l JOIN sessions s ON s.id=l.session_id WHERE s.project_id=?1 ORDER BY l.number";
/// Through the `messages_session_conversation` partial index (user and assistant rows only, so
/// tool rows are skipped without a separate index for user rows to maintain). The `IN` term
/// repeats the index's WHERE clause: SQLite does not infer it from `role='user'`.
pub(super) const USER_TURNS_SQL: &str = "SELECT COUNT(*) FROM messages WHERE session_id=?1 AND role IN ('user','assistant') AND role='user'";
/// Through the `messages_user_activity` partial index (a range on `created_at`, covering `session_id`).
pub(super) const PROMPT_ACTIVITY_SQL: &str = "SELECT m.created_at/3600000,s.provider,COUNT(*) FROM messages m JOIN sessions s ON s.id=m.session_id WHERE m.role='user' AND m.created_at>=?1 GROUP BY 1,2 ORDER BY 1";

/// SQLite's JSON functions accept invalid UTF-8 in strings and stop at the first raw NUL.
/// Check all bytes before rewriting a JSON snapshot stored as TEXT or BLOB.
macro_rules! whole_value {
    ($c:literal) => {
        concat!("pandacode_valid_utf8(", $c, ",1)")
    };
}
pub(super) use whole_value;

// Recovery rewrites `content` only when the entire value is JSON/JSON5 (`whole_value!`).
// JSON5 hexadecimal integers outside SQLite's integer range can normalize to infinity
// (0x10000000000000000 becomes 9.0e999). Preserve the entire snapshot rather than
// silently replacing a finite number. Guard validation before walking normalized JSON.
macro_rules! recovery_value_safe {
    () => {
        concat!("CASE WHEN ", $crate::storage::sql::whole_value!("content"), " AND json_valid(content,2) THEN NOT EXISTS(SELECT 1 FROM json_tree(json(content)) WHERE type='real' AND abs(atom)>1.7976931348623157e308) ELSE 0 END")
    };
}
pub(super) use recovery_value_safe;

/// Whether column `$c` holds UTF-8 TEXT, as required by the app's String reader.
macro_rules! readable_text {
    ($c:literal) => {
        concat!("pandacode_valid_utf8(", $c, ",0)")
    };
}
pub(super) use readable_text;

/// A task's goal is active: `$.status` read only from RFC 8259 text. `sessions_active_goal`'s
/// predicate, `PAUSE_GOALS_SQL` and `agent_updates::ACTIVE_GOAL_SQL` share it, so each reads
/// through that index. Every query testing for an active goal must use it verbatim.
macro_rules! active_goal_pred {
    () => {
        "CASE WHEN json_valid(goal_state) THEN json_extract(goal_state,'$.status') END='active'"
    };
}
pub(crate) use active_goal_pred;

// Startup recovery updates repeat the corresponding index predicates to find candidates.
macro_rules! legacy_prompt_cutoff_set {
    () => {
        "UPDATE architect_teams SET content=json_set(content,'$.legacyPromptThroughId',COALESCE((SELECT MAX(id) FROM messages WHERE session_id=architect_teams.session_id),0))"
    };
}
macro_rules! legacy_prompt_cutoff_pred {
    () => {
        concat!(recovery_value_safe!(), " AND CASE WHEN json_valid(content,2) THEN COALESCE(json_type(content,'$.legacyPromptThroughId'),'null') END='null'")
    };
}
/// Through the `architect_team_meta_legacy_cutoff` partial index on the trigger-kept tracker
/// (`SCHEMA_38_RUNNING`), which holds only teams still missing the `legacyPromptThroughId`
/// watermark. The content test repeats the tracker's predicate, so a
/// stale tracker row can never stamp a team that already has a watermark: valid JSON whose key is
/// missing or JSON `null` (unparsable content makes the CASE NULL, so `json_type` never sees it).
pub(super) const LEGACY_PROMPT_CUTOFF_SQL: &str = concat!(legacy_prompt_cutoff_set!(), "
            WHERE session_id IN (SELECT session_id FROM architect_team_meta WHERE needs_legacy_cutoff=1)
              AND ", legacy_prompt_cutoff_pred!(), ";");
/// `LEGACY_PROMPT_CUTOFF_SQL` for the version 19 migration, which runs before version 38 creates
/// `architect_team_meta`: it reads every team, as it always did.
pub(super) const LEGACY_PROMPT_CUTOFF_SCAN_SQL: &str = concat!(legacy_prompt_cutoff_set!(), " WHERE ", legacy_prompt_cutoff_pred!(), ";");
// Machine threads keep their host's status so the parent can keep waiting for them. A task whose
// non-NULL `remote_device` cannot be read (`readable_text!`) keeps its state too: recovery cannot
// tell where it runs, so no restart pass interrupts it, settles its tools, subagents or team, or
// resets its remote start. `restarting_session!` is exactly the active tasks that are not retained.
macro_rules! retained_session {
    () => { concat!("remote_device IS NOT NULL AND (NOT ", $crate::storage::sql::readable_text!("remote_device"), " OR (status IN ('running','waiting') AND id IN (SELECT session_id FROM machine_threads)))") };
}
macro_rules! restarting_session {
    () => { concat!("status IN ('running','waiting') AND (remote_device IS NULL OR (id NOT IN (SELECT session_id FROM machine_threads) AND ", $crate::storage::sql::readable_text!("remote_device"), "))") };
}
macro_rules! restarting_sources {
    () => { concat!("session_id IN (SELECT id FROM sessions WHERE ", $crate::storage::sql::restarting_session!(), ")") };
}
/// Rows of any task except a retained one, for the passes that also settle idle tasks' rows.
macro_rules! unretained_sources {
    () => { concat!("NOT EXISTS(SELECT 1 FROM sessions WHERE id=session_id AND (", $crate::storage::sql::retained_session!(), "))") };
}
pub(super) use {restarting_session, restarting_sources, retained_session, unretained_sources};

pub(super) const INTERRUPT_SESSIONS_SQL: &str = concat!("UPDATE sessions SET status='interrupted',task_stage='in_progress',completed_at=NULL,restart_interrupted=1-stop_requested WHERE ", restarting_session!());
/// Archived or explicitly stopped tasks do not contribute to the crash notice.
pub(super) const COUNT_RESTART_INTERRUPTED_SQL: &str = concat!("SELECT COUNT(*) FROM sessions WHERE ", restarting_session!(), " AND stop_requested=0 AND archived=0");
/// A remote start's leftover row that may be deleted, the one rule for both deleters: restart
/// cleanup ([`DELETE_UNSTARTED_COPIES_SQL`]) and a failed start's (`remote::mirror_sweep`, through
/// [`UNSTARTED_COPY_SQL`]). Only a row `remote::mirror::mirror_row` made fresh for a start and
/// marked with that start's `last_prompt_at` in `remote_start_copy` (cleared when it is linked to its
/// host task; a row an older build sent from since no longer matches). Its prompt was never this
/// row's: until the start links, the window keeps the typed text in its own draft storage
/// (`keepStartDraft`, src/remote-progress.ts) and gives it back to the project's New task,
/// after a quit too. The row must also hold nothing of its own: no
/// messages, no queued follow-up, no description, no title the user or a parent gave it, not a
/// machine thread, no team or architect links. A reused draft is never marked, so it may hold the
/// only copy of a prompt and keeps the reset. Rows from builds before the marker are unmarked and
/// keep the reset to a draft too.
macro_rules! unstarted_copy {
    () => {
        concat!("remote_start_copy>0 AND remote_start_copy=last_prompt_at AND remote_device IS NOT NULL AND remote_session IS NULL AND draft=0 AND ", readable_text!("remote_device"), "
    AND id NOT IN (SELECT session_id FROM machine_threads)
    AND NOT EXISTS(SELECT 1 FROM messages WHERE session_id=sessions.id)
    AND NOT EXISTS(SELECT 1 FROM queued_messages WHERE session_id=sessions.id)
    AND NOT EXISTS(SELECT 1 FROM architect_workers WHERE session_id=sessions.id OR parent_session_id=sessions.id)
    AND NOT EXISTS(SELECT 1 FROM architect_teams WHERE session_id=sessions.id)
    AND COALESCE(task_description,'')='' AND title_origin IS NOT 'manual'")
    };
}
/// Restart cleanup of remote starts that never got their host task ([`unstarted_copy`]), before
/// [`RESET_REMOTE_STARTS_SQL`] turns every other one back into a draft.
pub(super) const DELETE_UNSTARTED_COPIES_SQL: &str = concat!("DELETE FROM sessions WHERE ", unstarted_copy!());
/// Whether the row `?1` is one [`unstarted_copy`] lets a failed start delete.
pub(super) const UNSTARTED_COPY_SQL: &str = concat!("SELECT EXISTS(SELECT 1 FROM sessions WHERE id=?1 AND ", unstarted_copy!(), ")");
/// `remote_session` of a row whose start on another computer made no task, while it has follow-ups queued
/// for it (`Store::queue_elsewhere`). Kept until the user acts, however often PandaCode restarts.
pub(super) const UNSTARTED: &str = "unstarted";
macro_rules! unstarted_mark {
    () => {
        "remote_session=CASE WHEN EXISTS(SELECT 1 FROM queued_messages WHERE session_id=sessions.id) THEN 'unstarted' END"
    };
}
/// Through `sessions_remote_pending`. An unreadable `remote_device` is kept, never cleared.
pub(super) const RESET_REMOTE_STARTS_SQL: &str = concat!("UPDATE sessions SET remote_device=NULL,remote_start_copy=0,status='idle',", unstarted_mark!(), ",draft=NOT EXISTS(SELECT 1 FROM messages WHERE session_id=sessions.id) WHERE remote_device IS NOT NULL AND remote_session IS NULL AND id NOT IN (SELECT session_id FROM machine_threads) AND ", readable_text!("remote_device"));
/// A reused draft whose start did not happen is a draft of this computer again.
pub(super) const RELEASE_REUSED_SQL: &str = concat!("UPDATE sessions SET remote_device=NULL,status='idle',draft=1,", unstarted_mark!(), " WHERE id=?1 AND remote_device IS NOT NULL AND remote_session IS NULL");
macro_rules! queue_elsewhere {
    () => {
        "remote_device IS NULL AND remote_session IS NOT NULL AND NOT EXISTS(SELECT 1 FROM messages WHERE session_id=sessions.id AND role='user')"
    };
}
/// `Store::queue_elsewhere`.
pub(super) const QUEUE_ELSEWHERE_SQL: &str = concat!("SELECT ", queue_elsewhere!(), " FROM sessions WHERE id=?1");
/// A queued entry's columns; the last is `Store::queue_elsewhere` of its task.
pub(crate) const QUEUED_COLUMNS: &str = concat!("id,session_id,position,text,attachments,created_at,updated_at,unattended,COALESCE((SELECT ", queue_elsewhere!(), " FROM sessions WHERE id=queued_messages.session_id),0)");
/// `Store::keep_unstarted`'s row.
pub(super) const KEEP_UNSTARTED_SQL: &str = concat!("UPDATE sessions SET remote_device=NULL,remote_start_copy=0,status='idle',", unstarted_mark!(), ",draft=0 WHERE id=?1 AND remote_device IS NOT NULL AND remote_session IS NULL");
/// Linked drafts (including previously-published ones with no local user messages) with late
/// follow-ups, and the one row of that host task they belong to.
pub(super) const LINKED_DRAFT_QUEUES_SQL: &str = "SELECT d.id,m.id FROM sessions d JOIN sessions m ON m.remote_session=d.remote_session AND m.remote_device IS NOT NULL WHERE d.remote_device IS NULL AND d.remote_session IS NOT NULL AND d.remote_session<>'unstarted' AND NOT EXISTS(SELECT 1 FROM messages WHERE session_id=d.id AND role='user') AND EXISTS(SELECT 1 FROM queued_messages WHERE session_id=d.id) GROUP BY d.id HAVING COUNT(*)=1";
/// Whether `from` (`?1`) has a persisted link to remote mirror `to` (`?2`), with no local user
/// messages and not running on another computer.
pub(super) const DRAFT_LINKED_TO_MIRROR_SQL: &str = "SELECT EXISTS(SELECT 1 FROM sessions d JOIN sessions m ON m.id=?2 WHERE d.id=?1 AND d.project_id=m.project_id AND d.remote_device IS NULL AND d.remote_session IS NOT NULL AND d.remote_session<>'unstarted' AND m.remote_device IS NOT NULL AND m.remote_session=d.remote_session AND NOT EXISTS(SELECT 1 FROM messages WHERE session_id=d.id AND role='user'))";
/// Whether `from` (`?1`) is a draft eligible to move entries into an active pending mirror `to` (`?2`).
pub(super) const DRAFT_PENDING_FOR_MIRROR_SQL: &str = "SELECT EXISTS(SELECT 1 FROM sessions d JOIN sessions m ON m.id=?2 WHERE d.id=?1 AND d.project_id=m.project_id AND d.remote_device IS NULL AND (d.remote_session IS NULL OR d.remote_session='unstarted') AND m.remote_device IS NOT NULL AND m.remote_session IS NULL AND NOT EXISTS(SELECT 1 FROM messages WHERE session_id=d.id AND role='user'))";
/// A draft with queued follow-ups (a remote start that failed, was cut off, or linked to a row that is gone)
/// becomes a listed task: a draft is listed nowhere and swept at launch, its queue with it. The queue keeps
/// or gets its mark, so nothing sends it here by itself. Through `sessions_draft`.
pub(super) const PUBLISH_QUEUED_DRAFTS_SQL: &str = "UPDATE sessions SET draft=0,remote_session=CASE WHEN remote_device IS NULL THEN COALESCE(remote_session,'unstarted') ELSE remote_session END WHERE draft=1 AND EXISTS(SELECT 1 FROM queued_messages WHERE session_id=sessions.id)";
/// Through `sessions_active_goal`, whose predicate this repeats word for word. The CASE reads
/// `$.status` only from RFC 8259 text (`json_valid` without flags, as the goal code checks), so a
/// malformed `goal_state` is skipped rather than failing the statement, whatever order SQLite
/// evaluates the terms in. The whole-value check also rejects invalid UTF-8 and raw NUL bytes.
pub(super) const PAUSE_GOALS_SQL: &str = concat!("UPDATE sessions SET goal_state=json_set(goal_state,'$.status','paused')
            WHERE ", active_goal_pred!(), " AND ", whole_value!("goal_state"), " AND NOT (", retained_session!(), ")");
macro_rules! interrupt_team_set {
    () => {
        "json_set(content,'$.status','interrupted','$.pendingTurn',NULL,'$.error','PandaCode restarted. Resume explicitly to continue.','$.generation',COALESCE(json_extract(content,'$.generation'),0)+1,'$.revision',COALESCE(json_extract(content,'$.revision'),0)+1"
    };
}
macro_rules! interrupt_teams {
    ($candidates:expr) => {
        // Pull unchanged elements as JSON so their types and number tokens survive recovery.
        concat!("UPDATE architect_teams SET content=CASE WHEN json_type(content,'$.workers')='array' THEN ",
            interrupt_team_set!(),
            ",'$.workers',json((SELECT json_group_array(CASE
                 WHEN type='object' AND pandacode_cancel_worker(json_extract(value,'$.status')) IS NOT NULL
                 THEN json(json_set(value,'$.status',pandacode_cancel_worker(json_extract(value,'$.status'))))
                 ELSE json(content -> fullkey) END) FROM json_each(content,'$.workers')))) ELSE ",
            interrupt_team_set!(),
            ") END WHERE ", $candidates, recovery_value_safe!(), " AND CASE WHEN json_valid(content,2) THEN json_extract(content,'$.status') END IN ('running','waiting');")
    };
}
/// Through the architect_team_meta_status index, with a status re-check on each snapshot. A
/// retained task's team (a machine thread, an unreadable `remote_device`) keeps working.
pub(super) const INTERRUPT_TEAMS_SQL: &str =
    interrupt_teams!(concat!("session_id IN (SELECT session_id FROM architect_team_meta WHERE status IN ('running','waiting')) AND ", unretained_sources!(), " AND "));
pub(super) const INTERRUPT_TEAMS_RESTARTING: &str =
    interrupt_teams!(concat!(restarting_sources!(), " AND "));
/// For newer schemas where the tracker cannot be used.
pub(super) const INTERRUPT_TEAMS_FALLBACK_SQL: &str = interrupt_teams!(concat!(unretained_sources!(), " AND "));
/// `Store::settle_archived`, through the `sessions_archived` partial index.
pub(super) const SETTLE_ARCHIVED_SQL: &str = "UPDATE sessions SET archived=0,task_stage='completed',completed_at=COALESCE(completed_at,updated_at) WHERE archived=1";
pub(super) const SESSION_SQL: &str = "SELECT id,project_id,title,provider,model,mode,status,created_at,updated_at,archived,resume_id,last_response_at,worktree_path,reasoning_effort,context_used_tokens,context_window,task_stage,task_description,completed_at,goal_state,codex_settings,worktree_branch,last_prompt_at,pinned,sidebar_order,draft,limited_at,limited_until,resume_at_reset,remote_device,cloud FROM sessions WHERE id=?1";
