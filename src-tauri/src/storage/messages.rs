//! Conversation rows, tool snapshots, search and usage.

use super::helpers::{json_text, optional_text};
use super::schema_v38::settle_unfinished_tools;
use super::sql::{IMPORTED_TASK_SQL, PROJECT_LINKS_SQL, PROMPT_ACTIVITY_SQL, SEARCH_TASKS_SQL, USER_TURNS_SQL};
use super::{now, ContextUsage, LastFailedTurn, Message, MessagePage, Result, Session, Store, TaskLink, DEFAULT_PERMISSION_MODE, MAX_DISMISS_ERROR_IDS, SESSION_NOT_FOUND};
use rusqlite::types::ValueRef;
use rusqlite::{params, OptionalExtension};

/// What a transcript row shows when its saved content cannot be decoded.
const UNAVAILABLE_CONTENT: &str = "Saved message content is unavailable.";
/// Bytes of an assistant response read for its preview: 128 KiB plus room for one split code point.
const ASSISTANT_PREVIEW_READ: usize = 128 * 1024 + 4;
// Keep in sync with MAX_DETAIL and MAX_SCAN in the transcript.
const TOOL_OUTPUT_PREVIEW_UTF16: usize = 20_000;
const MAX_TOOL_OUTPUT_RECORD_BYTES: i64 = 8 * 1024 * 1024;
/// The largest serialized tool snapshot `tool_message` stores. A larger record
/// (or an empty or over-long ID) is permanently invalid: retrying never helps.
pub(crate) const MAX_TOOL_CONTENT_BYTES: usize = 96 * 1024;
const MAX_TOOL_ID_BYTES: usize = 512;
const TOOL_RECORD_TOO_LARGE: &str = "Tool activity exceeded its storage limit.";

fn tool_record_fits(tool_id: &str, content: &str) -> bool {
    !tool_id.is_empty() && tool_id.len() <= MAX_TOOL_ID_BYTES && content.len() <= MAX_TOOL_CONTENT_BYTES
}

// The module is private; callers reach the limit through `Store`.
impl Store {
    pub(crate) const TOOL_RECORD_TOO_LARGE: &'static str = TOOL_RECORD_TOO_LARGE;

    /// Whether `tool_message` could ever accept this record. Check before
    /// queueing a retry so a permanent size error cannot wedge the queue.
    pub(crate) fn tool_record_fits(tool_id: &str, content: &str) -> bool {
        tool_record_fits(tool_id, content)
    }
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ListedMessagePage {
    pub(crate) messages: Vec<ListedMessage>,
    pub(crate) has_older: bool,
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ListedMessage {
    #[serde(flatten)]
    pub(crate) message: Message,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) unreadable_fields: Vec<&'static str>,
}

/// Saved text in TEXT or BLOB storage, when it is UTF-8. NULL and numbers are not text.
fn stored_text(value: ValueRef<'_>) -> Option<&str> {
    value.as_bytes().ok().and_then(|bytes| std::str::from_utf8(bytes).ok())
}

fn truncate_utf16(text: &mut String, max_units: usize) -> bool {
    if text.len() <= max_units || crate::providers::text_utf16_len(text) <= max_units {
        return false;
    }
    let mut units = 0;
    let boundary = text.char_indices().find_map(|(index, c)| {
        units += c.len_utf16();
        (units > max_units).then_some(index)
    }).unwrap();
    text.truncate(boundary);
    true
}

/// Match JavaScript's detail and serialized content limits without splitting surrogate pairs.
fn compact_tool(content: &str, limit_utf16: usize) -> Option<String> {
    const MAX_ENVELOPE: usize = 128 * 1024;
    let fits = |s: &str| s.len() <= MAX_ENVELOPE
        && (s.len() <= 100_000 || crate::providers::text_utf16_len(s) <= 100_000);
    if content.len() <= limit_utf16 && fits(content) {
        return None;
    }
    let mut tool: serde_json::Value = serde_json::from_str(content).ok()?;
    let bytes = tool.get("output").and_then(|value| value.as_str()).map_or(0, str::len);
    let trim = |tool: &mut serde_json::Value, field: &str, cap: usize| {
        if let Some(serde_json::Value::String(text)) = tool.get_mut(field) {
            if truncate_utf16(text, cap) {
                if field == "output" {
                    tool["outputDeferred"] = true.into();
                    tool["outputBytes"] = bytes.into();
                } else {
                    tool["inputTruncated"] = true.into();
                }
                return true;
            }
        }
        false
    };
    let deferred = trim(&mut tool, "output", limit_utf16);
    let truncated = trim(&mut tool, "input", limit_utf16);
    if !deferred && !truncated && fits(content) {
        return None;
    }
    let preview = tool.to_string();
    if fits(&preview) {
        return Some(preview);
    }
    // Escaping can cost six bytes per UTF-16 unit. Try output first so
    // searchable input survives whenever it still fits.
    for field in ["output", "input"] {
        if trim(&mut tool, field, 7000) {
            let preview = tool.to_string();
            if fits(&preview) {
                return Some(preview);
            }
        }
    }
    if let Some(fields) = tool.as_object_mut() {
        fields.retain(|key, _| matches!(key.as_str(),
            "type" | "version" | "id" | "name" | "status" | "input" | "output"
            | "inputTruncated" | "outputDeferred" | "outputBytes"));
        let preview = tool.to_string();
        if fits(&preview) {
            return Some(preview);
        }
    }
    // Oversized metadata or non-string fields cannot be copied verbatim.
    let output = tool["output"].as_str().unwrap_or_default();
    Some(serde_json::json!({
        "output": output, "outputDeferred": output.len() < bytes, "outputBytes": bytes,
        "inputTruncated": tool.get("input").is_some()
    }).to_string())
}

/// An assistant preview read as `substr(CAST(content AS BLOB),1,ASSISTANT_PREVIEW_READ)`. A code
/// point split by that cut is dropped (the 128 KiB display limit removes that tail anyway). Any
/// other invalid UTF-8 shows the unavailable notice rather than replacement characters.
fn assistant_preview(bytes: &[u8], cut: bool) -> Option<&str> {
    match std::str::from_utf8(bytes) {
        Ok(text) => Some(text),
        Err(error) if cut && error.error_len().is_none() => {
            std::str::from_utf8(&bytes[..error.valid_up_to()]).ok()
        }
        Err(_) => None,
    }
}

/// Collects a strict read: a record that fails to decode fails the whole read with `what` named,
/// instead of being left out. Errors from SQLite pass through unchanged.
pub(super) fn strict_rows<T>(rows: impl Iterator<Item = rusqlite::Result<T>>, what: &str) -> Result<Vec<T>> {
    rows.map(|row| {
        row.map_err(|error| match error {
            rusqlite::Error::FromSqlConversionFailure(..)
            | rusqlite::Error::InvalidColumnType(..)
            | rusqlite::Error::IntegralValueOutOfRange(..) => format!("{what} is unreadable."),
            error => error.to_string(),
        })
    })
    .collect()
}

/// One saved `task_links` row. Placing a link needs its kind and number; an unreadable URL, title,
/// state or check time gets a label (`""`, `Unavailable`, `unavailable`, `0`, so the next refresh
/// checks it again) and sets `damaged`.
struct SavedLink {
    kind: Option<&'static str>,
    link: Option<TaskLink>,
    damaged: bool,
}

impl SavedLink {
    /// The `Session` wire field this row fills, named in `unreadableFields` when it is damaged.
    fn field(&self) -> &'static str {
        match self.kind {
            Some("pull") => "pullRequest",
            Some(_) => "issue",
            None => "taskLinks",
        }
    }
}

fn task_link(row: &rusqlite::Row<'_>, at: usize) -> rusqlite::Result<SavedLink> {
    let kind = optional_text(row, at)?.and_then(|kind| match kind {
        "issue" => Some("issue"),
        "pull" => Some("pull"),
        _ => None,
    });
    let number = row.get_ref(at + 1)?.as_i64().ok();
    let url = optional_text(row, at + 2)?;
    let title = optional_text(row, at + 3)?;
    let state = optional_text(row, at + 4)?;
    let checked_at = row.get_ref(at + 5)?.as_i64().ok();
    let damaged = kind.is_none() || number.is_none() || url.is_none() || title.is_none() || state.is_none() || checked_at.is_none();
    let link = kind.zip(number).map(|(kind, number)| TaskLink {
        kind: kind.to_owned(),
        number,
        url: url.unwrap_or_default().to_owned(),
        title: title.unwrap_or("Unavailable").to_owned(),
        state: state.unwrap_or("unavailable").to_owned(),
        checked_at: checked_at.unwrap_or(0),
    });
    Ok(SavedLink { kind, link, damaged })
}

/// Puts a saved link on its task, naming the link's field when any part of it was unreadable.
fn place_link(session: &mut Session, saved: SavedLink) {
    if saved.damaged {
        let field = saved.field();
        if !session.unreadable_fields.contains(&field) {
            session.unreadable_fields.push(field);
        }
    }
    match (saved.kind, saved.link) {
        (Some("pull"), Some(link)) => session.pull_request = Some(link),
        (Some(_), Some(link)) => session.issue = Some(link),
        _ => {}
    }
}

impl Store {
    /// Prompts sent from PandaCode per hour and agent since `since_ms`, for the usage calendar.
    /// A task whose provider is unreadable counts under `unavailable`; no prompt is left out.
    pub fn prompt_activity(&self, since_ms: i64) -> Result<Vec<(i64, String, u64)>> {
        let mut statement = self
            .db
            .prepare_cached(PROMPT_ACTIVITY_SQL)
            .map_err(|e| e.to_string())?;
        let rows = statement
            .query_map([since_ms], |row| {
                // A REAL creation time divides to a REAL hour; it still names that hour.
                let hour = row.get::<_, f64>(0)?.floor() as i64;
                let provider = optional_text(row, 1)?.unwrap_or("unavailable").to_owned();
                Ok((hour, provider, row.get::<_, i64>(2)?.max(0) as u64))
            })
            .map_err(|e| e.to_string())?;
        let mut activity: Vec<(i64, String, u64)> = Vec::new();
        for row in strict_rows(rows, "A saved prompt time")? {
            // Rows arrive by hour; distinct unreadable providers share one `unavailable` entry.
            match activity.iter_mut().rev().take_while(|entry| entry.0 == row.0).find(|entry| entry.1 == row.1) {
                Some(entry) => entry.2 += row.2,
                None => activity.push(row),
            }
        }
        Ok(activity)
    }
    /// Tasks in a project whose title or conversation mentions `query`, newest first,
    /// each with a short excerpt around the first match in its messages. A result with an
    /// unreadable field keeps its place: the field is `null` (`taskId`, `excerpt`) or labelled
    /// (`title`, `updatedAt` 0) and named in `unreadableFields`.
    pub fn search_tasks(&self, project_id: &str, query: &str, limit: usize) -> Result<Vec<serde_json::Value>> {
        let query = query.trim();
        if query.is_empty() || query.chars().count() > 200 {
            return Err("Search for 1 to 200 characters.".into());
        }
        let pattern = format!("%{}%", query.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
        let mut statement = self.db.prepare_cached(SEARCH_TASKS_SQL).map_err(|e| e.to_string())?;
        let needle = query.to_lowercase();
        let rows = statement.query_map(params![project_id, pattern, limit as i64], |r| {
            let mut unreadable: Vec<&'static str> = Vec::new();
            let task_id = optional_text(r, 0)?;
            let title = optional_text(r, 1)?;
            let updated_at = r.get_ref(2)?.as_i64().ok();
            for (missing, field) in [(task_id.is_none(), "taskId"), (title.is_none(), "title"), (updated_at.is_none(), "updatedAt")] {
                if missing {
                    unreadable.push(field);
                }
            }
            let excerpt = match r.get_ref(3)? {
                ValueRef::Null => None,
                value => {
                    let content = stored_text(value);
                    if content.is_none() {
                        unreadable.push("excerpt");
                    }
                    content
                }
            };
            let excerpt = excerpt.map(|text| {
                let lower = text.to_lowercase();
                let at = lower.find(&needle).unwrap_or(0);
                let start = text.char_indices().map(|(i, _)| i).take_while(|i| *i + 80 <= at).last().unwrap_or(0);
                text[start..].chars().take(220).collect::<String>()
            });
            let mut task = serde_json::json!({"taskId": task_id, "title": title.unwrap_or("Unavailable"), "updatedAt": updated_at.unwrap_or(0), "excerpt": excerpt});
            if !unreadable.is_empty() {
                task["unreadableFields"] = serde_json::json!(unreadable);
            }
            Ok(task)
        }).map_err(|e| e.to_string())?;
        strict_rows(rows, "A search result")
    }

    /// The PandaCode task already continuing an agent conversation, if any.
    pub fn imported_task(&self, provider: &str, resume_id: &str) -> Result<Option<String>> {
        self.db
            .prepare_cached(IMPORTED_TASK_SQL)
            .and_then(|mut statement| statement.query_row(params![provider, resume_id], |row| row.get(0)))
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
        {
            let mut insert = self
                .db
                .prepare_cached("INSERT INTO messages(session_id,role,content,created_at) VALUES (?1,?2,?3,?4)")
                .map_err(|e| e.to_string())?;
            for (role, content, at) in entries {
                insert.execute(params![task.id, role, content, at]).map_err(|e| e.to_string())?;
            }
        }
        transaction.commit().map_err(|e| e.to_string())?;
        self.session(&task.id)
    }

    /// Fills each task's issue and pull request. A link with an unreadable part keeps its place
    /// when its kind and number are readable (see `SavedLink`), and its field is named in the
    /// task's `unreadableFields`; one that cannot be placed leaves the field empty and named.
    pub(super) fn attach_links(&self, sessions: &mut [Session]) -> Result<()> {
        if sessions.is_empty() {
            return Ok(());
        }
        if let [session] = sessions {
            // One task (`session`): a primary-key seek instead of reading every link.
            let mut stmt = self
                .db
                .prepare_cached("SELECT kind,number,url,title,state,checked_at FROM task_links WHERE session_id=?1")
                .map_err(|e| e.to_string())?;
            let links = stmt.query_map([&session.id], |r| task_link(r, 0)).map_err(|e| e.to_string())?;
            for found in links {
                place_link(session, found.map_err(|e| e.to_string())?);
            }
            return Ok(());
        }
        let found = {
            // The first task with an id takes its links, as a linear search would.
            let mut index: std::collections::HashMap<&str, usize> = std::collections::HashMap::with_capacity(sessions.len());
            for (at, session) in sessions.iter().enumerate() {
                index.entry(session.id.as_str()).or_insert(at);
            }
            let mut stmt = self
                .db
                .prepare_cached("SELECT session_id,kind,number,url,title,state,checked_at FROM task_links")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| Ok((optional_text(r, 0)?.map(str::to_owned), task_link(r, 1)?)))
                .map_err(|e| e.to_string())?;
            let mut found = Vec::new();
            for row in rows {
                // A link whose task id is unreadable matches no listed id: that task is listed
                // with its own `id` marker and a stand-in id (`display::session`).
                if let (Some(session_id), saved) = row.map_err(|e| e.to_string())? {
                    if let Some(&at) = index.get(session_id.as_str()) {
                        found.push((at, saved));
                    }
                }
            }
            found
        };
        for (at, saved) in found {
            place_link(&mut sessions[at], saved);
        }
        Ok(())
    }
    /// Replace the task's link of one kind for one repo; `''` is the primary repo, whose link
    /// stays in `task_links` for the single-link readers, while another repo's row lives in
    /// `task_repo_links` so those readers never see it. `None` removes the link.
    pub fn set_task_link(&self, sid: &str, kind: &str, repo: &str, link: Option<&TaskLink>) -> Result<Session> {
        if !["issue", "pull"].contains(&kind) {
            return Err("Unknown link kind.".into());
        }
        self.require_session(sid)?;
        match link {
            Some(link) => {
                if link.number <= 0 || link.url.len() > 2048 || link.title.len() > 1024 || link.state.len() > 32 {
                    return Err("Invalid GitHub link.".into());
                }
                if repo.is_empty() {
                    self.db.execute("INSERT INTO task_links(session_id,kind,number,url,title,state,checked_at) VALUES(?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(session_id,kind) DO UPDATE SET number=excluded.number,url=excluded.url,title=excluded.title,state=excluded.state,checked_at=excluded.checked_at",
                        params![sid, kind, link.number, link.url, link.title, link.state, now()]).map_err(|e| e.to_string())?;
                } else {
                    self.db.execute("INSERT INTO task_repo_links(session_id,kind,repo,number,url,title,state,checked_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8) ON CONFLICT(session_id,kind,repo) DO UPDATE SET number=excluded.number,url=excluded.url,title=excluded.title,state=excluded.state,checked_at=excluded.checked_at",
                        params![sid, kind, repo, link.number, link.url, link.title, link.state, now()]).map_err(|e| e.to_string())?;
                }
            }
            None if repo.is_empty() => {
                self.db
                    .execute("DELETE FROM task_links WHERE session_id=?1 AND kind=?2", params![sid, kind])
                    .map_err(|e| e.to_string())?;
            }
            None => {
                self.db
                    .execute("DELETE FROM task_repo_links WHERE session_id=?1 AND kind=?2 AND repo=?3", params![sid, kind, repo])
                    .map_err(|e| e.to_string())?;
            }
        }
        self.session(sid)
    }
    /// Every repository's pull link for one task: the primary's '' first, then
    /// the repositories by key; issue links never appear.
    pub fn session_pull_links(&self, sid: &str) -> Result<Vec<(String, TaskLink)>> {
        let mut stmt = self
            .db
            .prepare_cached("SELECT '' AS repo,number,url,title,state,checked_at FROM task_links WHERE session_id=?1 AND kind='pull' UNION ALL SELECT repo,number,url,title,state,checked_at FROM task_repo_links WHERE session_id=?1 AND kind='pull' ORDER BY repo")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([sid], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    TaskLink {
                        kind: "pull".to_string(),
                        number: r.get(1)?,
                        url: r.get(2)?,
                        title: r.get(3)?,
                        state: r.get(4)?,
                        checked_at: r.get(5)?,
                    },
                ))
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }
    /// Linked numbers for one project with each link's repo key, so states can
    /// be refreshed per repository in one batch. A refresh needs every link's task,
    /// kind and number: one that is unreadable fails the batch rather than leaving
    /// that link out. Other unreadable parts are labelled (see `SavedLink`).
    pub fn project_links(&self, project_id: &str) -> Result<Vec<(String, String, TaskLink)>> {
        let mut stmt = self.db.prepare_cached(PROJECT_LINKS_SQL).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([project_id], |r| {
                Ok((
                    optional_text(r, 0)?.map(str::to_owned),
                    optional_text(r, 1)?.map(str::to_owned),
                    task_link(r, 2)?.link,
                ))
            })
            .map_err(|e| e.to_string())?;
        rows.map(|row| -> Result<(String, String, TaskLink)> {
            match row.map_err(|e| e.to_string())? {
                (Some(session_id), Some(repo), Some(link)) => Ok((session_id, repo, link)),
                _ => Err("A linked issue or pull request in this project is unreadable.".into()),
            }
        })
        .collect()
    }
    /// Record refreshed states without touching which task owns which link.
    pub fn update_link_states(&self, project_id: &str, states: &[(String, String, i64, String, String)]) -> Result<()> {
        if states.is_empty() {
            return Ok(());
        }
        // One write transaction for the batch, unless the caller already holds one.
        self.in_transaction(|| {
            let mut primary = self
                .db
                .prepare_cached("UPDATE task_links SET state=?3,title=CASE WHEN ?4='' THEN title ELSE ?4 END,checked_at=?5 WHERE kind=?1 AND number=?2 AND session_id IN (SELECT id FROM sessions WHERE project_id=?6)")
                .map_err(|e| e.to_string())?;
            let mut repo = self
                .db
                .prepare_cached("UPDATE task_repo_links SET state=?4,title=CASE WHEN ?5='' THEN title ELSE ?5 END,checked_at=?6 WHERE repo=?1 AND kind=?2 AND number=?3 AND session_id IN (SELECT id FROM sessions WHERE project_id=?7)")
                .map_err(|e| e.to_string())?;
            for (key, kind, number, state, title) in states {
                let at = now();
                if key.is_empty() {
                    primary.execute(params![kind, number, state, title, at, project_id]).map_err(|e| e.to_string())?;
                } else {
                    repo.execute(params![key, kind, number, state, title, at, project_id]).map_err(|e| e.to_string())?;
                }
            }
            Ok(())
        })
    }
    /// How many messages the user has sent in a task, including the one being sent.
    pub fn user_turns(&self, sid: &str) -> Result<i64> {
        self.db.prepare_cached(USER_TURNS_SQL).and_then(|mut statement| statement.query_row([sid], |r| r.get(0))).map_err(|e| e.to_string())
    }
    pub fn record_context_usage(&self, sid: &str, usage: &ContextUsage) -> Result<()> {
        if !usage.is_valid() {
            return Err("Invalid context usage metadata.".into());
        }
        let changed = self
            .db
            .prepare_cached("UPDATE sessions SET context_used_tokens=?2,context_window=?3 WHERE id=?1")
            .and_then(|mut statement| {
                statement.execute(params![
                    sid,
                    usage.used_tokens as i64,
                    usage.context_window.map(|window| window as i64)
                ])
            })
            .map_err(|e| e.to_string())?;
        if changed == 0 {
            return Err(SESSION_NOT_FOUND.into());
        }
        Ok(())
    }
    pub fn resume(&self, sid: &str, resume_id: &str) -> Result<()> {
        self.db
            .prepare_cached("UPDATE sessions SET resume_id=?2,goal_state=CASE WHEN resume_id=?2 THEN goal_state ELSE NULL END WHERE id=?1")
            .and_then(|mut statement| statement.execute(params![sid, resume_id]))
            .map_err(|e| e.to_string())?;
        self.db
            .prepare_cached("INSERT OR IGNORE INTO task_usage_links(session_id,harness_id,created_at) VALUES (?1,?2,?3)")
            .and_then(|mut statement| statement.execute(params![sid, resume_id, now()]))
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    /// Every harness session id the task has run under, including the current resume id.
    /// Usage totals are summed over these ids, so an unreadable one fails the read rather than
    /// undercounting the task.
    pub fn usage_links(&self, sid: &str) -> Result<Vec<String>> {
        let mut stmt = self
            .db
            .prepare("SELECT harness_id FROM task_usage_links WHERE session_id=?1 UNION SELECT resume_id FROM sessions WHERE id=?1 AND resume_id IS NOT NULL")
            .map_err(|e| e.to_string())?;
        let rows = stmt.query_map([sid], |row| row.get(0)).map_err(|e| e.to_string())?;
        let mut ids = strict_rows(rows, "A saved agent session ID for this task's usage")?;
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
            .prepare_cached("INSERT INTO messages(session_id,role,content,created_at) VALUES (?1,?2,?3,?4)")
            .and_then(|mut statement| statement.execute(params![sid, role, content, now()]))
            .map_err(|e| e.to_string())?;
        Ok(self.db.last_insert_rowid())
    }
    /// Deletes only `role='error'` rows of `sid` whose id is listed; every other id is left alone.
    /// A plain delete stays consistent: the running-row trackers drop a deleted row's entry
    /// through `running_tools`'s foreign key (`running_subagents` is keyed to `subagents`), and
    /// messages carry no other derived state.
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
        self.in_transaction_immediate(|| {
            let mut stmt = self
                .db
                .prepare("DELETE FROM messages WHERE session_id=?1 AND role='error' AND id=?2 AND NOT EXISTS (SELECT 1 FROM sessions WHERE id=?1 AND remote_device IS NOT NULL)")
                .map_err(|e| e.to_string())?;
            let mut deleted = 0;
            for id in ids {
                deleted += stmt.execute(params![sid, id]).map_err(|e| e.to_string())?;
            }
            Ok(deleted)
        })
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
        // Keep an unreadable candidate's ID so an image search can page past a full batch.
        let rows = stmt
            .query_map(params![sid, fragment, before, limit], |row| Ok((row.get(0)?, json_text(row, 1)?.unwrap_or_default().to_owned())))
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
        if !tool_record_fits(tool_id, content) {
            return Err(TOOL_RECORD_TOO_LARGE.into());
        }
        self.db
            .prepare_cached(
                "INSERT INTO messages(session_id,role,content,created_at,tool_id)
          VALUES (?1,'tool',?2,?3,?4)
          ON CONFLICT(session_id,tool_id) DO UPDATE SET content=excluded.content",
            )
            .and_then(|mut statement| statement.execute(params![sid, content, now(), tool_id]))
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    pub fn finish_tools(&self, sid: &str) -> Result<()> {
        settle_unfinished_tools(
            &self.db,
            Some(sid),
            "\n\n[The turn ended before this tool reported a result.]",
            self.trackers_usable,
        )
    }

    /// Fetch one complete saved conversation message on demand. App-origin
    /// coordination prompts stay private even if older versions stored them as user text.
    /// UTF-8 in TEXT or BLOB storage is readable; other saved bytes are an error, never a
    /// partial or replaced copy.
    pub fn message_content(&self, sid: &str, message_id: i64) -> Result<String> {
        let selected: Option<(Option<String>, Option<String>)> = self
            .db
            .query_row(
                "SELECT role,content FROM messages WHERE session_id=?1 AND id=?2",
                params![sid, message_id],
                |row| Ok((optional_text(row, 0)?.map(str::to_owned), json_text(row, 1)?.map(str::to_owned))),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let (role, content) =
            selected.ok_or("This saved message does not belong to the selected task.")?;
        // An unreadable role could hide an app-origin prompt, so its content stays private.
        let role = role.ok_or("This saved message is unreadable.")?;
        if !matches!(role.as_str(), "user" | "assistant") {
            return Err("Choose a saved user message or assistant response.".into());
        }
        let content = content.ok_or("This saved message is unreadable.")?;
        if role == "user"
            && crate::architect::internal_turns::legacy_kind(self, sid, message_id, &content)?.is_some()
        {
            return Err("Choose a saved user message or assistant response.".into());
        }
        Ok(content)
    }

    /// The next saved switch identifies the provider at this point, even when
    /// that switch lies outside the requested page or fork boundary. The partial
    /// index visits only handoffs and reads at most one small app-owned notice.
    /// Forks must decline an unreadable switch instead of choosing the current harness.
    pub(crate) fn provider_at_message(&self, sid: &str, message_id: i64) -> Result<String> {
        match self.next_handoff_provider(sid, message_id)? {
            Some(Some(provider)) => Ok(provider),
            Some(None) => Err("A saved harness switch is unreadable.".into()),
            None => self.session_provider(sid),
        }
    }

    /// Outer None means no further switch. Inner None means the selected switch is unreadable.
    fn next_handoff_provider(&self, sid: &str, message_id: i64) -> Result<Option<Option<String>>> {
        self.db
            .prepare_cached("SELECT CASE WHEN length(CAST(content AS BLOB))<=4096 THEN content END
                FROM messages WHERE session_id=?1 AND role='handoff' AND id>?2 ORDER BY id LIMIT 1")
            .and_then(|mut statement| statement.query_row(params![sid, message_id], |row| Ok(json_text(row, 0)?.and_then(handoff_from_provider))))
            .optional()
            .map_err(|e| e.to_string())
    }

    /// The last turn of a task that failed, if any: its saved prompt row, and the newest error
    /// row's failure class. A user turn sent after that error means the failed turn is not the
    /// last one; the caller decides what to do with it (`has_message_after`).
    /// Classifying the error and replaying a prompt both require readable saved text.
    pub fn last_failed_turn(&self, sid: &str) -> Result<Option<LastFailedTurn>> {
        self.require_session(sid)?;
        let error: Option<(i64, Option<String>)> = self
            .db
            .prepare_cached("SELECT id,content FROM messages WHERE session_id=?1 AND role='error' ORDER BY id DESC LIMIT 1")
            .and_then(|mut query| query.query_row([sid], |r| Ok((r.get(0)?, json_text(r, 1)?.map(str::to_owned)))))
            .optional()
            .map_err(|e| e.to_string())?;
        let Some((error_id, content)) = error else { return Ok(None) };
        // A classified failure is saved as its envelope (the way a tool row carries
        // `tool_activity`); any other error row reads as an unclassified one.
        let content = content.ok_or("The saved error is unreadable, so this turn cannot be retried.")?;
        let envelope = super::turn_failure_envelope(&content);
        let failure = envelope.as_ref().and_then(|value| value["failure"].as_str()).map(str::to_owned);
        let login_command = envelope.as_ref().and_then(|value| value["loginCommand"].as_str()).map(str::to_owned);
        let turn: Option<(i64, String, Option<String>)> = self
            .db
            .prepare_cached("SELECT id,role,content FROM messages WHERE session_id=?1 AND role IN ('user','coordination') AND id<?2 ORDER BY id DESC LIMIT 1")
            .and_then(|mut query| query.query_row(params![sid, error_id], |r| Ok((r.get(0)?, r.get(1)?, json_text(r, 2)?.map(str::to_owned)))))
            .optional()
            .map_err(|e| e.to_string())?;
        let Some((message_id, role, text)) = turn else { return Ok(None) };
        if role == "coordination" {
            return Ok(None);
        }
        // A later unreadable role could be a newer user or coordination turn.
        let unknown_role: bool = self.db.prepare_cached("SELECT EXISTS(SELECT 1 FROM messages WHERE session_id=?1 AND id>?2
            AND (typeof(role)<>'text' OR NOT pandacode_valid_utf8(role,1)))")
            .and_then(|mut query| query.query_row(params![sid, message_id], |r| r.get(0))).map_err(|e| e.to_string())?;
        if unknown_role { return Err("The saved message role is unreadable, so this turn cannot be retried.".into()); }
        let text = text.ok_or("The failed turn's saved prompt is unreadable, so it cannot be sent again.")?;
        if crate::architect::internal_turns::legacy_kind(self, sid, message_id, &text)?.is_some() {
            return Ok(None);
        }
        Ok(Some(LastFailedTurn { message_id, text, error_id, failure, login_command }))
    }

    /// Whether a message of `role` exists after `message_id` in the task.
    pub fn has_message_after(&self, sid: &str, message_id: i64, role: &str) -> Result<bool> {
        let after = self
            .db
            .prepare_cached("SELECT 1 FROM messages WHERE session_id=?1 AND role=?2 AND id>?3 LIMIT 1")
            .and_then(|mut query| query.query_row(rusqlite::params![sid, role, message_id], |_| Ok(())))
            .optional()
            .map_err(|e| e.to_string())?;
        Ok(after.is_some())
    }

    pub fn messages(&self, sid: &str, before: Option<i64>) -> Result<Vec<Message>> {
        Ok(self.read_message_page(sid, before, super::PAGE_LIMIT, super::PAGE_MAX_BYTES, None)?.into_iter().map(|row| row.message).collect())
    }

    /// Read the original output only for a tool message owned by this session.
    pub fn tool_output(&self, sid: &str, message_id: i64) -> Result<Option<String>> {
        #[derive(serde::Deserialize)]
        struct Output {
            output: String,
        }
        self.db.prepare_cached(
            "SELECT octet_length(content) > ?3, CASE WHEN octet_length(content) <= ?3 THEN content END
             FROM messages WHERE session_id=?1 AND id=?2 AND role='tool'"
        ).and_then(|mut query| query.query_row(params![sid, message_id, MAX_TOOL_OUTPUT_RECORD_BYTES], |row| {
            if row.get::<_, Option<bool>>(0)? == Some(true) {
                return Ok(Err("Saved tool output exceeds the preview limit.".into()));
            }
            Ok(Ok(json_text(row, 1)?.and_then(|text| serde_json::from_str::<Output>(text).ok()).map(|tool| tool.output)))
        }).optional()).map_err(|e| e.to_string())?.unwrap_or(Ok(None))
    }

    /// One transcript page within caller-specified row and byte budgets, oldest first. The newest
    /// row is always kept so a tight budget never hides the history (`has_older` is read from the
    /// first row returned).
    fn listed_messages_within(
        &self,
        sid: &str,
        before: Option<i64>,
        limit: usize,
        max_bytes: usize,
    ) -> Result<Vec<ListedMessage>> {
        self.read_message_page(sid, before, limit, max_bytes, Some(TOOL_OUTPUT_PREVIEW_UTF16))
    }

    fn read_message_page(
        &self,
        sid: &str,
        before: Option<i64>,
        limit: usize,
        max_bytes: usize,
        max_tool_output_utf16: Option<usize>,
    ) -> Result<Vec<ListedMessage>> {
        const PAGE_BYTES: usize = super::PAGE_MAX_BYTES;
        // Keep the literal SQL bounds in sync with both read limits.
        const _: () = assert!(MAX_TOOL_OUTPUT_RECORD_BYTES == 8388608);
        const _: () = assert!(ASSISTANT_PREVIEW_READ == 131076);
        self.require_session(sid)?;
        let limit = i64::try_from(limit.clamp(1, super::PAGE_LIMIT)).unwrap_or(super::PAGE_LIMIT as i64);
        // Read only the assistant preview before allocating the saved response.
        // BLOB substr preserves embedded NUL; four extra bytes keep any partial
        // UTF-8 code point beyond the existing byte-safe display truncation.
        let mut stmt = self.db.prepare_cached("SELECT m.id,m.session_id,m.role,CASE
            WHEN m.role='assistant' AND typeof(m.content) IN ('text','blob') THEN COALESCE(substr(CAST(m.content AS BLOB),1,131076),X'')
            WHEN ?4 AND m.role='tool' AND octet_length(m.content)>8388608 THEN NULL
            WHEN m.role IN ('tool','handoff') AND typeof(m.content)='blob' THEN CASE WHEN json_valid(m.content,2) THEN CAST(m.content AS TEXT) END
            ELSE m.content END,m.created_at,m.turn_duration_ms,t.summary,
            CASE WHEN m.role='assistant' AND octet_length(m.content)>131076 THEN 1 ELSE 0 END
            FROM messages m LEFT JOIN turn_changes t ON t.message_id=m.id
            WHERE m.session_id=?1 AND m.id<?2 ORDER BY m.id DESC LIMIT ?3").map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![sid, before.unwrap_or(i64::MAX), limit, max_tool_output_utf16.is_some()], |r| {
                // An unreadable role could hide an app-origin prompt: its row shows only the notice.
                let role = optional_text(r, 2)?;
                let content = match (role, r.get_ref(3)?) {
                    (Some("assistant"), ValueRef::Blob(bytes)) => assistant_preview(bytes, r.get(7)?),
                    // Tool and handoff BLOBs arrive as text only when they hold JSON (see the SQL).
                    (Some(_), value) => stored_text(value),
                    (None, _) => None,
                };
                let created_at = r.get_ref(4)?.as_i64().ok();
                let duration = r.get_ref(5)?;
                let turn_duration_ms = duration.as_i64().ok().filter(|ms| *ms >= 0);
                // The page budget counts the raw stored summary's length (`teamSources`
                // included), so the parsed changes are never serialized a second time.
                let summary = r.get_ref(6)?;
                let changes = stored_text(summary).filter(|json| json.len() <= PAGE_BYTES)
                    .and_then(|json| serde_json::from_str(json).ok().map(|parsed| (parsed, json.len())));
                let (turn_changes, metadata_bytes) = changes.map_or((None, 0), |(changes, len)| (Some(changes), len));
                let mut unreadable_fields = Vec::new();
                for (unreadable, field) in [
                    (role.is_none(), "role"),
                    (role.is_some() && content.is_none(), "content"),
                    (created_at.is_none(), "createdAt"),
                    (duration != ValueRef::Null && turn_duration_ms.is_none(), "turnDurationMs"),
                    (summary != ValueRef::Null && turn_changes.is_none(), "turnChanges"),
                ] {
                    if unreadable {
                        unreadable_fields.push(field);
                    }
                }
                let text = content.unwrap_or(UNAVAILABLE_CONTENT);
                let preview = match (role, max_tool_output_utf16) {
                    (Some("tool"), Some(cap)) => compact_tool(text, cap),
                    _ => None,
                };
                let message = Message {
                    id: r.get(0)?,
                    session_id: r.get(1)?,
                    role: role.unwrap_or("system").to_owned(),
                    content: preview.unwrap_or_else(|| text.to_owned()),
                    created_at: created_at.unwrap_or_default(),
                    turn_duration_ms,
                    author_provider: None,
                    coordination_kind: None,
                    turn_changes,
                };
                Ok((ListedMessage { message, unreadable_fields }, metadata_bytes))
            })
            .map_err(|e| e.to_string())?;
        let mut page = Vec::new();
        let mut bytes = 0;
        for row in rows {
            let (mut row, mut metadata_bytes) = row.map_err(|e| e.to_string())?;
            let message = &mut row.message;
            crate::architect::internal_turns::project_message(self, message)?;
            if message.role == "coordination" && message.coordination_kind.is_none() {
                row.unreadable_fields.push("coordinationKind");
            }
            const NOTICE:&str="\n\n[Message preview truncated at 128 KiB. The provider retains the complete conversation.]";
            // Internal callers inspect original tool records, including links late in the output.
            if message.content.len() > 128 * 1024 && !(message.role == "tool" && max_tool_output_utf16.is_none()) {
                let mut end = 128 * 1024 - NOTICE.len();
                while !message.content.is_char_boundary(end) {
                    end -= 1;
                }
                message.content.truncate(end);
                message.content.push_str(NOTICE);
            }
            if message.content.len() + metadata_bytes > max_bytes {
                message.turn_changes = None;
                metadata_bytes = 0;
            }
            if !page.is_empty() && bytes + message.content.len() + metadata_bytes > max_bytes {
                break;
            }
            bytes += message.content.len() + metadata_bytes;
            page.push(row);
        }
        page.reverse();
        self.attribute_message_page(sid, &mut page)?;
        Ok(page)
    }

    /// Attributes the responses in a chronological display page. A damaged switch leaves
    /// earlier authors unavailable until a readable switch re-establishes them.
    fn attribute_message_page(&self, sid: &str, page: &mut [ListedMessage]) -> Result<()> {
        if let Some(last) = page.last() {
            let mut author = match self.next_handoff_provider(sid, last.message.id)? {
                Some(author) => author,
                None => self.session_columns("SELECT provider FROM sessions WHERE id=?1", sid, |row| {
                    Ok(optional_text(row, 0)?.map(str::to_owned))
                })?,
            };
            // Rows are newest first. An in-page switch changes the author of
            // the preceding responses without another database lookup.
            for row in page.iter_mut().rev() {
                let message = &mut row.message;
                if message.role == "handoff" {
                    author = handoff_from_provider(&message.content);
                    // A readable switch that names a harness this build does not know keeps
                    // its text and leaves the author unknown; only a row that is no switch at
                    // all is shown as unavailable.
                    if author.is_none() && !row.unreadable_fields.contains(&"content") && handoff_notice(&message.content).is_none() {
                        row.unreadable_fields.push("content");
                        message.content = UNAVAILABLE_CONTENT.to_owned();
                    }
                } else if row.unreadable_fields.contains(&"role") {
                    // This may have been a switch. A readable earlier switch restores attribution.
                    author = None;
                } else if message.role == "assistant" {
                    message.author_provider.clone_from(&author);
                    if author.is_none() {
                        row.unreadable_fields.push("authorProvider");
                    }
                }
            }
        }
        Ok(())
    }
    pub fn message_page(&self, sid: &str, before: Option<i64>) -> Result<MessagePage> {
        self.message_page_within(sid, before, super::PAGE_LIMIT, super::PAGE_MAX_BYTES)
    }

    /// `message_page` within caller-specified row and byte bounds: thread open asks for a tighter tail.
    pub fn message_page_within(
        &self,
        sid: &str,
        before: Option<i64>,
        limit: usize,
        max_bytes: usize,
    ) -> Result<MessagePage> {
        let page = self.listed_message_page_within(sid, before, limit, max_bytes)?;
        Ok(MessagePage {
            messages: page.messages.into_iter().map(|row| row.message).collect(),
            has_older: page.has_older,
        })
    }

    pub(crate) fn listed_message_page(&self, sid: &str, before: Option<i64>) -> Result<ListedMessagePage> {
        self.listed_message_page_within(sid, before, super::PAGE_LIMIT, super::PAGE_MAX_BYTES)
    }

    pub(crate) fn listed_message_page_within(
        &self,
        sid: &str,
        before: Option<i64>,
        limit: usize,
        max_bytes: usize,
    ) -> Result<ListedMessagePage> {
        let messages = self.listed_messages_within(sid, before, limit, max_bytes)?;
        // IDs are shared by every task, so the first ID alone cannot tell us
        // whether this task has earlier history. The session/id index keeps
        // this lookup bounded even when the returned page hit its byte limit.
        let has_older = match messages.first() {
            Some(first) => self
                .db
                .prepare_cached("SELECT EXISTS(SELECT 1 FROM messages WHERE session_id=?1 AND id<?2)")
                .and_then(|mut statement| statement.query_row(params![sid, first.message.id], |row| row.get(0)))
                .map_err(|e| e.to_string())?,
            None => false,
        };
        Ok(ListedMessagePage {
            messages,
            has_older,
        })
    }
}

/// A saved harness switch (`Store::configure` writes it): the harness it switched from and
/// the one it switched to, whatever they are. `None` when the text is not a switch notice.
fn handoff_notice(content: &str) -> Option<(String, String)> {
    let value: serde_json::Value = serde_json::from_str(content).ok()?;
    let from = value.get("fromProvider")?.as_str()?.to_owned();
    let to = value.get("toProvider")?.as_str()?.to_owned();
    value.get("summary")?.as_str()?;
    Some((from, to))
}

/// The provider a saved switch identifies, or `None` when the notice is not a switch or names
/// a harness this build does not know (`providers::PROVIDERS`). `None` leaves the author
/// unknown; the notice's own text is kept. Fork routing declines a `None` rather than
/// choosing the current harness.
fn handoff_from_provider(content: &str) -> Option<String> {
    let (from, to) = handoff_notice(content)?;
    let known = |provider: &str| crate::providers::PROVIDERS.iter().any(|(id, _)| *id == provider);
    (known(&from) && known(&to)).then_some(from)
}

impl Store {
    /// The local runner receives prior conversational rows, bounded by its maximum context budget.
    pub(crate) fn local_model_history(
        &self,
        sid: &str,
        turn_message_id: i64,
    ) -> Result<Vec<serde_json::Value>> {
        const MAX_HISTORY_BYTES: usize = 1024 * 1024;
        const MAX_ROW_BYTES: i64 = 512 * 1024;
        let mut stmt = self.db.prepare(
            "SELECT role, substr(CAST(content AS BLOB), 1, ?3), created_at
             FROM messages WHERE session_id=?1 AND id<?2 AND role IN ('user','assistant')
             ORDER BY id DESC",
        ).map_err(|error| error.to_string())?;
        let mut rows = stmt.query(params![sid, turn_message_id, MAX_ROW_BYTES])
            .map_err(|error| error.to_string())?;
        let mut history = Vec::new();
        let mut remaining = MAX_HISTORY_BYTES;
        while let Some(row) = rows.next().map_err(|error| error.to_string())? {
            let role: String = row.get(0).map_err(|error| error.to_string())?;
            let bytes: Vec<u8> = row.get(1).map_err(|error| error.to_string())?;
            let created_at: i64 = row.get(2).map_err(|error| error.to_string())?;
            let size = bytes.len().saturating_add(64); // Role, timestamp and JSON fields.
            if size > remaining {
                break;
            }
            remaining -= size;
            // The SQL byte cap can end in the middle of a multibyte character.
            let text = match std::str::from_utf8(&bytes) {
                Ok(text) => text,
                Err(error) => std::str::from_utf8(&bytes[..error.valid_up_to()]).unwrap_or_default(),
            };
            history.push(serde_json::json!({"role": role, "content": text, "createdAt": created_at}));
        }
        history.reverse();
        Ok(history)
    }
}

#[cfg(test)]
mod deferred_output_tests {
    use super::*;
    use serde_json::{json, Value};

    fn previews(store: &Store, sid: &str, before: Option<i64>, cap: usize) -> Vec<Message> {
        use crate::storage::{PAGE_LIMIT, PAGE_MAX_BYTES};
        store.read_message_page(sid, before, PAGE_LIMIT, PAGE_MAX_BYTES, Some(cap)).unwrap()
            .into_iter().map(|row| row.message).collect()
    }

    fn fixture() -> (Store, String) {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let project = store.add_project(&std::env::temp_dir()).unwrap();
        let session = store.create_session(&project.id, "codex", "default", "ask").unwrap();
        (store, session.id)
    }

    #[test]
    fn escaped_tool_json_obeys_the_serialized_js_limit_below_the_byte_cap() {
        let (store, sid) = fixture();
        let output = "\0".repeat(18_000);
        let raw = json!({"type":"tool_activity","version":1,"id":"t","name":"Read",
            "status":"completed","input":"needle","output":output}).to_string();
        assert!(raw.len() < 128 * 1024 && raw.encode_utf16().count() > 100_000);
        let id = store.insert_message(&sid, "tool", &raw).unwrap();
        let page = store.listed_message_page(&sid, None).unwrap();
        let content = &page.messages[0].message.content;
        assert!(content.encode_utf16().count() <= 100_000);
        let preview: Value = serde_json::from_str(content).unwrap();
        assert_eq!(preview["input"], "needle");
        assert_eq!(preview["outputDeferred"], true);
        assert_eq!(preview["outputBytes"], output.len());
        assert_eq!(store.tool_output(&sid, id).unwrap(), Some(output));
    }

    #[test]
    fn compact_outputs_keep_utf8_metadata_and_pagination_without_rewriting_rows() {
        let (store, sid) = fixture();
        let small = r#"{ "output": "界a" }"#;
        store.message(&sid, "tool", small).unwrap();
        let output = "界🙂\n\0".repeat(20000);
        let raw = json!({"output":output,"status":"completed","input":{"cmd":"test"}}).to_string();
        let id = store.insert_message(&sid, "tool", &raw).unwrap();
        let before = store.insert_message(&sid, "assistant", "later").unwrap();
        let page = previews(&store, &sid, Some(before), 2);
        assert_eq!(page.len(), 2);
        assert_eq!(page[0].content, small);
        assert_eq!(page[1].id, id);
        let preview: Value = serde_json::from_str(&page[1].content).unwrap();
        assert_eq!(preview, json!({"output":"界","outputBytes":output.len(),"outputDeferred":true,
            "status":"completed","input":{"cmd":"test"}}));
        assert_eq!(store.tool_output(&sid, id).unwrap(), Some(output));
        let saved: String = store.db.query_row("SELECT content FROM messages WHERE id=?1", [id], |r| r.get(0)).unwrap();
        assert_eq!(saved, raw);
        let regular = store.messages(&sid, None).unwrap();
        assert_eq!(regular[0].content, small);
        assert_eq!(regular[1].content, raw);
        let ui = store.message_page(&sid, None).unwrap();
        let preview: Value = serde_json::from_str(&ui.messages[1].content).unwrap();
        assert_eq!(preview["outputDeferred"], true);
        assert_eq!(preview["outputBytes"], "界🙂\n\0".len() * 20000);
        assert!(preview["output"].as_str().unwrap().encode_utf16().count() <= TOOL_OUTPUT_PREVIEW_UTF16);
    }

    #[test]
    fn listed_tools_preserve_searchable_multibyte_details_and_defer_over_limit_output() {
        let (store, sid) = fixture();
        let detail = format!("{}needle", "界".repeat(7000));
        let mut record = json!({"type":"tool_activity","version":1,"id":"t","name":"test",
            "status":"completed","input":detail,"output":detail});
        let raw = serde_json::to_string_pretty(&record).unwrap();
        store.message(&sid, "tool", &raw).unwrap();
        record["output"] = "界".repeat(20_005).into();
        store.message(&sid, "tool", &record.to_string()).unwrap();
        let page = store.listed_message_page(&sid, None).unwrap();
        assert_eq!(page.messages[0].message.content, raw);
        assert_eq!(page.messages[0].message.content.matches("needle").count(), 2);
        let preview: Value = serde_json::from_str(&page.messages[1].message.content).unwrap();
        assert_eq!(preview["input"], detail);
        assert_eq!(preview["output"], "界".repeat(20_000));
        assert_eq!(preview["outputDeferred"], true);
        assert_eq!(preview["outputBytes"], 60_015);
    }

    #[test]
    fn production_tool_preview_limits_output_and_total_row_bytes() {
        let (store, sid) = fixture();
        let exact = format!(r#"{{ "output": "{}" }}"#, "x".repeat(TOOL_OUTPUT_PREVIEW_UTF16));
        store.message(&sid, "tool", &exact).unwrap();
        let huge = json!({"input":"界".repeat(50_000),"output":"o".repeat(TOOL_OUTPUT_PREVIEW_UTF16 + 1)});
        store.message(&sid, "tool", &huge.to_string()).unwrap();
        let escaped = json!({"input":"\0".repeat(40_000),"output":"\0".repeat(40_000)});
        store.message(&sid, "tool", &escaped.to_string()).unwrap();
        let page = store.message_page(&sid, None).unwrap().messages;
        assert_eq!(page[0].content, exact);
        for row in &page[1..] {
            assert!(row.content.len() <= 128 * 1024);
            let preview: Value = serde_json::from_str(&row.content).unwrap();
            assert_eq!(preview["inputTruncated"], true);
            assert_eq!(preview["outputDeferred"], true);
            assert!(preview["input"].as_str().unwrap().encode_utf16().count() <= TOOL_OUTPUT_PREVIEW_UTF16);
        }
        let preview: Value = serde_json::from_str(&page[1].content).unwrap();
        assert_eq!(preview["input"], "界".repeat(20_000));
        assert_eq!(preview["output"], "o".repeat(20_000));
        assert_eq!(store.messages(&sid, None).unwrap()[1].content, huge.to_string());
    }

    #[test]
    fn escaped_fields_at_utf16_limit_still_fit_the_json_envelope() {
        let (store, sid) = fixture();
        let detail = "\0".repeat(20_000);
        let raw = json!({"input": detail, "output": detail}).to_string();
        assert!(raw.len() > 128 * 1024);
        let id = store.insert_message(&sid, "tool", &raw).unwrap();
        let page = store.listed_message_page(&sid, None).unwrap();
        let content = &page.messages[0].message.content;
        assert!(content.len() <= 128 * 1024);
        let preview: Value = serde_json::from_str(content).unwrap();
        assert_eq!(preview["outputDeferred"], true);
        assert_eq!(preview["outputBytes"], detail.len());
        assert_eq!(preview["inputTruncated"], true);
        assert_eq!(store.tool_output(&sid, id).unwrap(), Some(detail));
    }

    #[test]
    fn listed_page_marks_oversized_tool_content_unavailable() {
        let (store, sid) = fixture();
        let raw = json!({"output": "x".repeat(MAX_TOOL_OUTPUT_RECORD_BYTES as usize)}).to_string();
        let id = store.insert_message(&sid, "tool", &raw).unwrap();
        let page = store.listed_message_page(&sid, None).unwrap();
        let row = &page.messages[0];
        assert_eq!(row.message.id, id);
        assert_eq!(row.message.content, UNAVAILABLE_CONTENT);
        assert_eq!(row.unreadable_fields, ["content"]);
        assert_eq!(store.messages(&sid, None).unwrap()[0].content, raw);
    }

    #[test]
    fn oversized_tool_record_is_rejected_before_json_parsing() {
        let (store, sid) = fixture();
        let id = store.insert_message(&sid, "tool", &"x".repeat(MAX_TOOL_OUTPUT_RECORD_BYTES as usize + 1)).unwrap();
        assert_eq!(store.tool_output("another", id).unwrap(), None);
        assert_eq!(store.tool_output(&sid, id).unwrap_err(), "Saved tool output exceeds the preview limit.");
    }

    #[test]
    fn tool_output_requires_matching_session_role_and_string_field() {
        let (store, sid) = fixture();
        let raw = r#"{"output":"private"}"#;
        let id = store.insert_message(&sid, "tool", raw).unwrap();
        assert_eq!(store.tool_output("another", id).unwrap(), None);
        assert_eq!(store.tool_output(&sid, id).unwrap().as_deref(), Some("private"));
        for (role, content) in [("assistant", raw), ("tool", "{"), ("tool", "{}"), ("tool", r#"{"output":3}"#)] {
            let other = store.insert_message(&sid, role, content).unwrap();
            assert_eq!(store.tool_output(&sid, other).unwrap(), None);
        }
        let compact = previews(&store, &sid, None, 0);
        assert_eq!(serde_json::from_str::<Value>(&compact[0].content).unwrap()["output"], "");
        assert_eq!(compact[1].content, raw);
        assert_eq!(compact[2].content, "{");
        assert_eq!(store.messages(&sid, None).unwrap()[0].content, raw);
    }
}
