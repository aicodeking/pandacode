//! Subagent snapshots, run state transitions and remote cursors.

use crate::providers::SubagentActivity;
use crate::subagent_state::SubagentRow;
use super::helpers::{json_text, optional_text};
use super::messages::strict_rows;
use super::schema_v38::settle_unfinished_subagents;
use super::sql::{whole_value, DUE_LIMIT_RESUMES_SQL};
use super::{now, serialize_subagent, Result, Session, Store};
use rusqlite::types::ValueRef;
use rusqlite::{params, OptionalExtension};

macro_rules! child_field {
    ($path:literal, $kind:literal) => {
        concat!("CASE WHEN json_type(snapshot,'", $path, "')='", $kind, "' THEN json_extract(snapshot,'", $path, "') END")
    };
}

/// A single pass over the task's children. SQLite validates the syntax before projecting
/// fields and checks each field's JSON type independently. Rust checks UTF-8 on the original
/// bytes before using any projections because SQLite can accept invalid bytes in JSON text.
pub(super) const SUBAGENT_ROWS_SQL: &str = concat!(
    "SELECT id,updated_at,content,COALESCE(json_type(snapshot)='object',0),",
    "json_type(snapshot,'$.parentId'),", child_field!("$.parentId", "text"), ",",
    child_field!("$.name", "text"), ",", child_field!("$.prompt", "text"), ",",
    child_field!("$.status", "text"), ",", child_field!("$.response", "text"), ",",
    "CASE WHEN json_type(snapshot,'$.tools')='array' THEN json_array_length(snapshot,'$.tools') END,",
    child_field!("$.startedAt", "integer"), ",", child_field!("$.updatedAt", "integer"),
    " FROM (SELECT id,updated_at,content,CASE WHEN ", whole_value!("content"),
    " AND json_valid(CAST(content AS TEXT),2) THEN CAST(content AS TEXT) END AS snapshot",
    " FROM subagents WHERE session_id=?1) ORDER BY updated_at DESC,id DESC"
);

#[derive(Clone, Debug, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ListedChildRow {
    #[serde(flatten)]
    row: SubagentRow,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) unreadable_fields: Vec<&'static str>,
}

impl From<SubagentRow> for ListedChildRow {
    fn from(row: SubagentRow) -> Self {
        Self { row, unreadable_fields: Vec::new() }
    }
}

impl std::ops::Deref for ListedChildRow {
    type Target = SubagentRow;

    fn deref(&self) -> &Self::Target {
        &self.row
    }
}

impl ListedChildRow {
    pub(crate) fn into_row(self) -> SubagentRow {
        self.row
    }

    pub(crate) fn merge_live(live: &crate::subagent_state::SubagentState, history: Vec<Self>) -> Vec<Self> {
        let mut damage = std::collections::HashMap::new();
        let saved = history.into_iter().map(|listed| {
            if !listed.unreadable_fields.is_empty() && !live.contains(&listed.row.id) {
                damage.insert(listed.row.id.clone(), listed.unreadable_fields);
            }
            listed.row
        }).collect();
        live.merge_rows(saved).into_iter().map(|row| Self {
            unreadable_fields: damage.remove(&row.id).unwrap_or_default(),
            row,
        }).collect()
    }
}

/// How many (scope, count) pairs `first_skip_report` remembers before it starts over.
const SKIP_REPORTS_REMEMBERED: usize = 256;

/// Whether to log `skipped` unreadable records in `sid` (a task, or another named scope): once
/// per process for each (scope, count) pair, so a persistently damaged row is not logged on every
/// read, while a change in the count is. Bounded: a full set is cleared, so a pair may repeat.
pub(super) fn first_skip_report(sid: &str, skipped: usize) -> bool {
    static REPORTED: std::sync::Mutex<Option<std::collections::HashSet<(String, usize)>>> = std::sync::Mutex::new(None);
    let mut reported = REPORTED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let reported = reported.get_or_insert_with(Default::default);
    let key = (sid.to_owned(), skipped);
    if reported.contains(&key) {
        return false;
    }
    if reported.len() >= SKIP_REPORTS_REMEMBERED {
        reported.clear();
    }
    reported.insert(key)
}

/// A full snapshot may be stored as UTF-8 JSON in either SQLite text or a blob. `None` when the
/// saved value is not a readable snapshot; errors are SQLite's own.
fn read_child(row: &rusqlite::Row<'_>) -> rusqlite::Result<Option<SubagentActivity>> {
    Ok(json_text(row, 0)?.and_then(|text| serde_json::from_str(text).ok()))
}

/// A placeholder preserves the identity and position of an unreadable child. On a readable
/// snapshot only the affected fields get placeholders, and a missing parent remains ordinary.
fn listed_child(row: &rusqlite::Row<'_>) -> rusqlite::Result<ListedChildRow> {
    let raw = row.get_ref(0)?;
    let mut unreadable_fields = Vec::new();
    let id = if let Ok(id) = raw.as_str() {
        id.to_owned()
    } else {
        unreadable_fields.push("id");
        match raw {
            ValueRef::Text(bytes) | ValueRef::Blob(bytes) => format!("Unreadable ID ({bytes:02X?})"),
            _ => format!("Unreadable ID ({raw:?})"),
        }
    };
    let saved_at = row.get_ref(1)?.as_i64().unwrap_or(0);
    let readable = row.get::<_, bool>(3)? && json_text(row, 2)?.is_some();
    let text = |column| {
        if readable { optional_text(row, column) } else { Ok(None) }
    };
    let number = |column| -> rusqlite::Result<Option<i64>> {
        if readable { Ok(row.get_ref(column)?.as_i64().ok()) } else { Ok(None) }
    };
    let parent_id = text(5)?;
    if parent_id.is_none() && (!readable || !matches!(text(4)?, None | Some("null"))) {
        unreadable_fields.push("parentId");
    }
    let (name, prompt, status, response) = (text(6)?, text(7)?, text(8)?, text(9)?);
    let status = status.filter(|status| matches!(*status, "running" | "waiting" | "completed" | "failed" | "stopped"));
    let (tool_count, started_at, updated_at) = (number(10)?, number(11)?, number(12)?);
    for (missing, field) in [
        (name.is_none(), "name"), (prompt.is_none(), "prompt"), (status.is_none(), "status"),
        (response.is_none(), "response"), (tool_count.is_none(), "toolCount"),
        (started_at.is_none(), "startedAt"), (updated_at.is_none(), "updatedAt"),
    ] {
        if missing {
            unreadable_fields.push(field);
        }
    }
    let preview = |text: &str| text.chars().take(crate::subagent_state::PREVIEW_CHARS as usize).collect();
    let row = SubagentRow {
        id,
        parent_id: parent_id.map(str::to_owned),
        name: name.unwrap_or("Unavailable").to_owned(),
        prompt: preview(prompt.unwrap_or_default()),
        status: status.unwrap_or("unreadable").to_owned(),
        response: preview(response.unwrap_or("Saved child snapshot is unavailable.")),
        tool_count: tool_count.unwrap_or(0),
        started_at: started_at.unwrap_or(saved_at),
        updated_at: updated_at.unwrap_or(saved_at),
    };
    Ok(ListedChildRow { row, unreadable_fields })
}

impl Store {
    /// Saved Connect viewer cursors: (host device, host task, journal epoch, newest seq seen).
    /// All or nothing: an unreadable cursor fails the read, and the caller (`load_cursors`) then
    /// restores none, so the viewer copies from the start instead of trusting a partial set.
    pub fn remote_cursors(&self) -> Result<Vec<(String, String, String, u64)>> {
        let mut statement = self.db.prepare("SELECT device,session,epoch,seq FROM remote_cursors").map_err(|e| e.to_string())?;
        let rows = statement.query_map([], |r| {
            let stored: i64 = r.get(3)?;
            let seq = u64::try_from(stored).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(3, stored))?;
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, seq))
        }).map_err(|e| e.to_string())?;
        strict_rows(rows, "A saved Connect event position")
    }

    /// Replaces one host's saved cursors with `seqs` under `epoch`. An unreadable saved cursor
    /// or a position SQLite cannot hold leaves that host's cursors intact.
    pub fn save_remote_cursors(&self, device: &str, epoch: &str, seqs: &[(String, u64)]) -> Result<()> {
        let positions = seqs
            .iter()
            .map(|(session, seq)| i64::try_from(*seq).map(|seq| (session, seq)))
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|_| "A Connect event position is out of range.".to_string())?;
        self.in_transaction_immediate(|| {
            {
                // Match even a device key stored as BLOB bytes before a TEXT replacement can
                // hide the damaged key beside the new one.
                let mut saved = self.db.prepare_cached(
                    "SELECT device,session,epoch,seq FROM remote_cursors WHERE device=?1 OR (typeof(device)='blob' AND device=CAST(?1 AS BLOB))",
                ).map_err(|e| e.to_string())?;
                let rows = saved.query_map([device], |row| {
                    Ok(optional_text(row, 0)?.is_some()
                        && optional_text(row, 1)?.is_some()
                        && optional_text(row, 2)?.is_some()
                        && row.get_ref(3)?.as_i64().is_ok_and(|seq| seq >= 0))
                }).map_err(|e| e.to_string())?;
                for readable in rows {
                    if !readable.map_err(|e| e.to_string())? {
                        return Err("A saved Connect event position is unreadable.".into());
                    }
                }
            }
            self.db.execute("DELETE FROM remote_cursors WHERE device=?1", [device]).map_err(|e| e.to_string())?;
            let mut insert = self.db.prepare_cached("INSERT INTO remote_cursors(device,session,epoch,seq) VALUES (?1,?2,?3,?4)").map_err(|e| e.to_string())?;
            for (session, seq) in positions {
                insert.execute(params![device, session, epoch, seq]).map_err(|e| e.to_string())?;
            }
            Ok(())
        })
    }

    /// Records a usage limit hit by the task's run.
    pub fn set_limited(&self, sid: &str, until: Option<i64>) -> Result<()> {
        let until = until.filter(|at| *at > 0 && *at < 4_102_444_800_000);
        self.db.prepare_cached("UPDATE sessions SET limited_at=?2,limited_until=?3 WHERE id=?1").and_then(|mut statement| statement.execute(params![sid, now(), until])).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Turns automatic continuation at the reset on or off for a limited task.
    pub fn set_resume_at_reset(&self, sid: &str, enabled: bool) -> Result<Session> {
        let changed = self.db.prepare_cached("UPDATE sessions SET resume_at_reset=?2 WHERE id=?1 AND limited_at IS NOT NULL AND (?2=0 OR limited_until IS NOT NULL)").and_then(|mut statement| statement.execute(params![sid, enabled])).map_err(|e| e.to_string())?;
        if changed == 0 && enabled {
            return Err("This task has no usage limit with a known reset time.".into());
        }
        self.session(sid)
    }

    /// Clears a limit once it has been handled (resumed, archived or dismissed).
    pub fn clear_limited(&self, sid: &str) -> Result<()> {
        self.db.prepare_cached("UPDATE sessions SET limited_at=NULL,limited_until=NULL,resume_at_reset=0 WHERE id=?1").and_then(|mut statement| statement.execute([sid])).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Tasks set to resume at reset whose limit has lifted (`pandacode serve` resumes them;
    /// the desktop window schedules the same sends from the frontend). Each listed task is sent a
    /// message, so a task whose id is unreadable is not resumed (it could not be addressed) and is
    /// logged, while the other due tasks still resume. SQLite errors fail the read.
    pub fn due_limit_resumes(&self, now: i64) -> Result<Vec<String>> {
        let mut statement = self
            .db
            .prepare_cached(DUE_LIMIT_RESUMES_SQL)
            .map_err(|e| e.to_string())?;
        let rows = statement.query_map([now], |r| Ok(optional_text(r, 0)?.map(str::to_owned))).map_err(|e| e.to_string())?;
        let mut due = Vec::new();
        let mut unreadable = 0;
        for row in rows {
            match row.map_err(|e| e.to_string())? {
                Some(id) => due.push(id),
                None => unreadable += 1,
            }
        }
        if unreadable > 0 && first_skip_report("due usage-limit resumes", unreadable) {
            eprintln!("Not resuming {unreadable} task(s) at their usage-limit reset: their saved task IDs are unreadable.");
        }
        Ok(due)
    }

    pub fn record_goal(
        &self,
        sid: &str,
        goal: Option<&crate::goal_state::GoalState>,
    ) -> Result<()> {
        let (provider, resume_id): (String, Option<String>) =
            self.session_columns("SELECT provider,resume_id FROM sessions WHERE id=?1", sid, |r| Ok((r.get(0)?, r.get(1)?)))?;
        if goal.is_some_and(|g| {
            !g.is_valid()
                || provider != "codex"
                || resume_id.as_deref() != Some(&g.thread_id)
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
        let (archived, task_stage): (bool, String) =
            self.session_columns("SELECT archived,task_stage FROM sessions WHERE id=?1", sid, |r| Ok((r.get(0)?, r.get(1)?)))?;
        if archived || task_stage == "completed" {
            return Err("Reopen this task first.".into());
        }
        self.db.execute("UPDATE sessions SET status='running',task_stage='in_progress',completed_at=NULL,updated_at=?2,stop_requested=0 WHERE id=?1", params![sid,now()]).map_err(|e|e.to_string())?;
        Ok(())
    }

    /// Saves the user's Stop before the run is signalled (see `Store::open`). Only a
    /// running local task takes it; the next turn start clears it. A task whose saved
    /// remote device cannot be read and that has no remote run (`remote_session IS NULL`)
    /// takes it too: no host can be asked to end it, so Stop ends it here
    /// (`remote::mirror::stop`). A start still waiting for its host does not.
    pub fn request_stop(&self, sid: &str) -> Result<()> {
        self.db.execute(
            "UPDATE sessions SET stop_requested=1 WHERE id=?1 AND status IN ('running','waiting')
             AND (remote_device IS NULL OR (remote_session IS NULL AND NOT pandacode_valid_utf8(remote_device,0)))",
            [sid],
        ).map_err(|e| e.to_string())?;
        Ok(())
    }
    pub fn status(&self, sid: &str, status: &str) -> Result<()> {
        self.set_status_count(sid, status).map(|_| ()).map_err(|e| e.to_string())
    }
    /// [`Store::status`] through its cached statement; returns the rows updated.
    pub(crate) fn set_status_count(&self, id: &str, status: &str) -> rusqlite::Result<usize> {
        self.db
            .prepare_cached("UPDATE sessions SET status=?2,updated_at=?3 WHERE id=?1")?
            .execute(params![id, status, now()])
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
        // The title check reads before the claim writes, so take the write lock up front.
        self.in_transaction_immediate(|| self.claim_task_turn(sid, content, kind, reported))
    }

    /// `begin_task_turn_reporting`'s reads and writes, inside its immediate transaction.
    fn claim_task_turn(
        &self,
        sid: &str,
        content: &str,
        kind: Option<crate::architect::internal_turns::CoordinationKind>,
        reported: &[String],
    ) -> Result<i64> {
        // A task the last quit/crash interrupted and the user now resumes: that was the agent dying,
        // so it advances the resume-then-relay ladder before the claim below clears the flag. Read
        // here, never at startup, so opening the app writes nothing.
        let crashed = self
            .db
            .query_row(
                "SELECT restart_interrupted=1 AND stop_requested=0 AND status='interrupted' FROM sessions WHERE id=?1",
                [sid],
                |row| row.get::<_, bool>(0),
            )
            .unwrap_or(false);
        // An unreadable title is kept as saved (`COALESCE` below): it never names the task from
        // this prompt, and never keeps the turn from starting.
        let current_title: Option<String> =
            self.session_columns("SELECT title FROM sessions WHERE id=?1", sid, |r| Ok(optional_text(r, 0)?.map(str::to_owned)))?;
        let title: Option<String> = if kind.is_none() && current_title.as_deref() == Some("New conversation")
            && crate::session_titles::automatic(self, sid)? {
            Some(content
                .lines()
                .next()
                .unwrap_or(content)
                .chars()
                .take(64)
                .collect())
        } else {
            None
        };
        let claimed = self
            .db
            .execute(
                "UPDATE sessions SET status='running',task_stage='in_progress',completed_at=NULL,
                title=COALESCE(?2,title),updated_at=?3,restart_interrupted=0,stop_requested=0 WHERE id=?1 AND archived=0 AND task_stage<>'completed'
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
        // A turn PandaCode writes itself is nobody's queued message.
        if kind.is_none() {
            crate::live_checkpoint::prompt_saved(self, sid)?;
        }
        for child in reported {
            // A thread still running (its computer went offline) stays unreported: the wake told
            // of it once (`reported_by`), and its end reports as usual.
            self.db.execute("UPDATE machine_threads SET reported_by=?3,reported=NOT EXISTS(SELECT 1 FROM sessions WHERE id=?1 AND status IN ('running','waiting')) WHERE session_id=?1 AND parent_session_id=?2", params![child, sid, message_id]).map_err(|e| e.to_string())?;
        }
        // Fail open: escalation bookkeeping never blocks a start. A task this run resumes after a
        // crash has now recorded that death, so its next failure relays instead of resuming again.
        if crashed {
            match crate::relay::record_death(self, sid, crate::relay::EndKind::Crashed) {
                Ok(crate::relay::EscalationStep::Relay) => {
                    if let Err(error) = crate::relay::queue_from_checkpoint(self, sid) {
                        eprintln!("Relay: could not queue a packet after a crashed run: {error}");
                    }
                }
                Ok(crate::relay::EscalationStep::Resume) => {}
                Err(error) => eprintln!("Relay: could not record a crashed run: {error}"),
            }
        }
        Ok(message_id)
    }

    /// Claims execution to run a failed turn again (`retry_last_turn`). Its saved prompt row is
    /// reused, so the thread keeps one row for the turn; `message_id` must be that row. The
    /// same claim a new turn makes: nothing runs while the task runs or waits.
    pub fn retry_task_turn(&self, sid: &str, message_id: i64) -> Result<()> {
        let saved = self
            .db
            .prepare_cached("SELECT 1 FROM messages WHERE id=?1 AND session_id=?2 AND role='user'")
            .and_then(|mut query| query.query_row(params![message_id, sid], |_| Ok(())))
            .optional()
            .map_err(|e| e.to_string())?;
        if saved.is_none() {
            return Err("Nothing to retry.".into());
        }
        let claimed = self
            .db
            .execute(
                "UPDATE sessions SET status='running',task_stage='in_progress',completed_at=NULL,
                updated_at=?2,restart_interrupted=0,stop_requested=0 WHERE id=?1 AND archived=0 AND task_stage<>'completed'
                AND status NOT IN ('running','waiting')",
                params![sid, now()],
            )
            .map_err(|e| e.to_string())?;
        if claimed == 0 {
            return Err("Restore or reopen the task and stop its agent before starting it.".into());
        }
        Ok(())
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
        // The stage depends on the goal: an unfinished goal keeps the task in progress. A saved
        // goal whose status cannot be read decides nothing: the stage stays as it is (or as the
        // context command restores it), never moved as though there were no goal.
        let outcome = self.in_transaction_immediate(|| {
            let goal_complete = self.db.prepare_cached("SELECT goal_state FROM sessions WHERE id=?1")
                .and_then(|mut query| query.query_row([sid], |row| {
                    let raw = row.get_ref(0)?;
                    if raw == ValueRef::Null {
                        return Ok(Some(true));
                    }
                    // SQLite's JSON reader accepts invalid UTF-8 and valid prefixes followed by
                    // NUL. Parse the original bytes before allowing the goal to decide a stage.
                    let goal = raw.as_bytes().ok().and_then(|bytes| serde_json::from_slice::<serde_json::Value>(bytes).ok());
                    Ok(match goal.as_ref().and_then(|goal| goal["status"].as_str()) {
                        Some("complete") => Some(true),
                        Some("active" | "paused" | "blocked" | "usageLimited" | "budgetLimited") => Some(false),
                        _ => None,
                    })
                }))
                .optional()
                .map_err(|e| e.to_string())?;
            let Some(goal_complete) = goal_complete else { return Ok(()) };
            self.db.execute(
                "UPDATE sessions SET status=?2,restart_interrupted=0,
                 task_stage=CASE ?6 WHEN 0 THEN 'in_progress'
                    WHEN 1 THEN COALESCE(?5, CASE WHEN ?3 THEN 'review' ELSE 'in_progress' END)
                    ELSE COALESCE(?5,task_stage) END,
                 completed_at=NULL,updated_at=?4 WHERE id=?1",
                params![sid, status, successful && !stopped, now(), restore_stage, goal_complete],
            ).map_err(|e| e.to_string())?;
            if goal_complete.is_none() && first_skip_report(&format!("goal stage:{sid}"), 1) {
                eprintln!("Saved goal status is unreadable in task {sid}; it did not decide the task stage.");
            }
            Ok(())
        });
        outcome?;
        // A run that actually died advances the resume-then-relay ladder; a success, a user's Stop
        // and a context command all start the task over. Fail open: escalation bookkeeping must
        // never fail the run end itself.
        if !successful && !stopped && restore_stage.is_none() {
            match crate::relay::record_death(self, sid, crate::relay::EndKind::Harness) {
                // The resume attempt is spent and this death relays: queue the packet now, so the
                // next run of this task (whoever drives it) starts from the checkpoint. A run that
                // fails again just replaces the undelivered packet with a newer one.
                Ok(crate::relay::EscalationStep::Relay) => {
                    if let Err(error) = crate::relay::queue_from_checkpoint(self, sid) {
                        eprintln!("Relay: could not queue a packet after a failed run: {error}");
                    }
                }
                Ok(crate::relay::EscalationStep::Resume) => {}
                Err(error) => eprintln!("Relay: could not record a failed run: {error}"),
            }
        } else if let Err(error) = crate::relay::clear_escalation(self, sid) {
            eprintln!("Relay: could not reset the escalation ladder: {error}");
        }
        Ok(())
    }

    /// Subagent history is independent of the bounded parent message window.
    pub fn save_subagent(
        &self,
        sid: &str,
        activity: &crate::providers::SubagentActivity,
    ) -> Result<()> {
        let content = serialize_subagent(activity)?;
        self.save_subagent_rows(sid, &[(activity.id.as_str(), content.as_str(), activity.updated_at)])
    }

    /// Upserts `(id, content, updated_at)` subagent rows (content from `serialize_subagent`) in
    /// one transaction, or the caller's.
    pub(crate) fn save_subagent_rows(&self, sid: &str, rows: &[(&str, &str, i64)]) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        self.in_transaction(|| {
            for (id, content, updated_at) in rows {
                self.upsert_subagent_row(sid, id, content, *updated_at)?;
            }
            Ok(())
        })
    }

    /// Upserts one subagent row with the cached statement, opening no transaction or savepoint:
    /// the caller owns atomicity (`save_subagent_rows`, or `subagent_state::flush`'s transaction).
    pub(crate) fn upsert_subagent_row(&self, sid: &str, id: &str, content: &str, updated_at: i64) -> Result<()> {
        self.db
            .prepare_cached("INSERT INTO subagents(session_id,id,content,updated_at) VALUES (?1,?2,?3,?4)
            ON CONFLICT(session_id,id) DO UPDATE SET content=excluded.content,updated_at=excluded.updated_at")
            .and_then(|mut upsert| upsert.execute(params![sid, id, content, updated_at]))
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    /// Every saved child of a task in full, newest first. Callers merge these over newer copies
    /// (`remote/mirror.rs`), so the read is all or nothing: one unreadable snapshot fails it rather
    /// than leaving that child out or standing in a label for its saved work.
    pub fn subagents(&self, sid: &str) -> Result<Vec<SubagentActivity>> {
        self.require_session(sid)?;
        let mut query = self
            .db
            .prepare_cached(
                "SELECT content FROM subagents WHERE session_id=?1
            ORDER BY updated_at DESC,id DESC",
            )
            .map_err(|error| error.to_string())?;
        let rows = query.query_map([sid], read_child).map_err(|error| error.to_string())?;
        rows.map(|row| -> Result<SubagentActivity> {
            row.map_err(|error| error.to_string())?.ok_or_else(|| "A saved child snapshot of this task is unreadable.".to_string())
        })
        .collect()
    }

    #[cfg(test)]
    pub fn subagent_rows(&self, sid: &str) -> Result<Vec<SubagentRow>> {
        Ok(self.listed_subagent_rows(sid)?.into_iter().map(|listed| listed.row).collect())
    }

    /// The list of a task's children without their tools and with short previews. SQLite extracts
    /// fields, and Rust clips borrowed preview text before allocating the list for the webview.
    // ponytail: the parse is linear in saved bytes; give `subagents` plain columns if a task's
    // history ever makes opening its thread slow.
    pub(crate) fn listed_subagent_rows(&self, sid: &str) -> Result<Vec<ListedChildRow>> {
        self.require_session(sid)?;
        let mut query = self.db.prepare_cached(SUBAGENT_ROWS_SQL).map_err(|error| error.to_string())?;
        let rows = query.query_map([sid], listed_child).map_err(|error| error.to_string())?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(|error| error.to_string())
    }

    /// One saved child in full. A saved snapshot that cannot be read is an error, not a
    /// missing child (`None` means no such child).
    pub fn subagent(&self, sid: &str, id: &str) -> Result<Option<SubagentActivity>> {
        let saved = self
            .db
            .prepare_cached("SELECT content FROM subagents WHERE session_id=?1 AND id=?2")
            .and_then(|mut statement| statement.query_row([sid, id], read_child))
            .optional()
            .map_err(|error| error.to_string())?;
        match saved {
            Some(None) => Err("This child's saved snapshot is unreadable.".into()),
            Some(child) => Ok(child),
            None => Ok(None),
        }
    }

    pub fn finish_subagents(&self, sid: &str, status: &str) -> Result<()> {
        settle_unfinished_subagents(&self.db, Some(sid), status, self.trackers_usable)
    }
}
