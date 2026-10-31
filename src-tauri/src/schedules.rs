//! Task schedules: wake-ups and timed messages that agents or the user set for any
//! thread. The IPC contract is `src/schedules-api.ts`. Clock times reuse the bot
//! scheduler's local-time arithmetic (`bots::schedule::next_run_zoned`). Overdue runs
//! after a restart fire once, not once per missed slot; a paused scheduler leaves
//! due runs due.

mod cron;
mod firing;
mod wording;
pub(crate) mod tools;
#[cfg(test)]
mod tests;

use crate::bots::schedule::{local_offset_ms, next_run_zoned};
use crate::{storage::Store, AppState, Result};
#[cfg(test)]
pub(crate) use firing::GLOBAL_CLAIM_CLEANUP_TEST_LOCK;
pub(crate) use firing::{claim_cleanup, run_finished, wait_for_claim_cleanup, ClaimCleanup};
pub(crate) use wording::{cadence, message};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::future::Future;
use std::sync::{atomic::{AtomicU8, Ordering}, Mutex};
use std::time::Duration;
use tauri::{Emitter, State};

/// A fired message is the prompt plus its trace block, and must still fit a message.
const PROMPT_LIMIT: usize = crate::MESSAGE_LIMIT - 4096;
/// First line of the trace block a fired schedule appends to its message.
pub const TRACE_HEADER: &str = "Scheduled wake-up (PandaCode scheduler)";
const MINUTE: i64 = 60_000;
const DAY: i64 = 24 * 60 * MINUTE;
const RUNS_PER_SESSION: i64 = 200;
/// An `after` schedule waits at least this long after its previous run.
const AFTER_GAP: i64 = 30_000;
const FAILURE_LIMIT: i64 = 3;
const TICK_SECONDS: u64 = 15;
/// Longest wait while a schedule is armed. On macOS `power::on_wake` wakes the loop after sleep, so
/// the 5-minute cap only absorbs wall-clock and DST shifts. Elsewhere nothing reports a wake and
/// timers pause during suspend, so the cap stays at the old tick to bound how late a run that came
/// due during suspend fires. With nothing armed the loop waits for `SCHEDULES_CHANGED` alone.
#[cfg(target_os = "macos")]
const MAX_FUTURE_WAIT_SECONDS: u64 = 300;
#[cfg(not(target_os = "macos"))]
const MAX_FUTURE_WAIT_SECONDS: u64 = TICK_SECONDS;
/// Woken by every schedule or scheduler change (`changed`), so an idle scheduler needs no timer.
static SCHEDULES_CHANGED: tokio::sync::Notify = tokio::sync::Notify::const_new();
const KINDS: &str = "Choose once, interval, daily, weekdays, weekly, cron or after.";

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS task_schedules(id TEXT PRIMARY KEY,
  session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  title TEXT NOT NULL, prompt TEXT NOT NULL,
  kind TEXT NOT NULL CHECK(kind IN ('once','interval','daily','weekdays','weekly','after','cron')),
  interval_minutes INTEGER, time_of_day TEXT, days TEXT NOT NULL DEFAULT '[]' CHECK(json_valid(days)),
  watch_session_id TEXT REFERENCES sessions(id) ON DELETE CASCADE,
  only_on_success INTEGER NOT NULL DEFAULT 0, next_run_at INTEGER, last_run_at INTEGER,
  enabled INTEGER NOT NULL DEFAULT 1, created_by TEXT NOT NULL CHECK(created_by IN ('user','agent')),
  created_by_session TEXT REFERENCES sessions(id) ON DELETE SET NULL,
  run_count INTEGER NOT NULL DEFAULT 0, max_runs INTEGER, consecutive_failures INTEGER NOT NULL DEFAULT 0,
  trigger_ok INTEGER, workflow_id TEXT, chain_from_id TEXT, saved_remotely INTEGER NOT NULL DEFAULT 0,
  agent_provider TEXT, agent_model TEXT,
  created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, cron TEXT, timezone TEXT);
CREATE INDEX IF NOT EXISTS task_schedules_due ON task_schedules(enabled,next_run_at);
CREATE INDEX IF NOT EXISTS task_schedules_session ON task_schedules(session_id);
CREATE INDEX IF NOT EXISTS task_schedules_watch ON task_schedules(watch_session_id);
CREATE INDEX IF NOT EXISTS task_schedules_workflow ON task_schedules(workflow_id);
-- Fresh databases get this index here and v35-v37 ones from the v38 step; a fresh database
-- runs both, so both say IF NOT EXISTS.
CREATE INDEX IF NOT EXISTS task_schedules_creator ON task_schedules(created_by_session) WHERE created_by_session IS NOT NULL;
CREATE TABLE IF NOT EXISTS task_schedule_runs(id TEXT PRIMARY KEY, schedule_id TEXT NOT NULL,
  session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE, title TEXT NOT NULL, at INTEGER NOT NULL,
  outcome TEXT NOT NULL CHECK(outcome IN ('started','queued','skipped','failed')), detail TEXT NOT NULL DEFAULT '',
  sequence INTEGER NOT NULL, manual INTEGER NOT NULL DEFAULT 0);
CREATE INDEX IF NOT EXISTS task_schedule_runs_session ON task_schedule_runs(session_id,at DESC);
CREATE INDEX IF NOT EXISTS task_schedule_runs_schedule ON task_schedule_runs(schedule_id,at DESC);
CREATE TABLE IF NOT EXISTS scheduler_settings(id INTEGER PRIMARY KEY CHECK(id=1), content TEXT NOT NULL CHECK(json_valid(content)));";

/// The columns a schedule's agent pin (#496) needs. Both nullable: no pin keeps the
/// thread's current agent.
const AGENT_COLUMNS: [(&str, &str); 2] = [("agent_provider", "TEXT"), ("agent_model", "TEXT")];

/// Adds the agent-pin columns a database created before them lacks. They are additive, like
/// the version 38 objects and the PandaOS install-lock columns: `user_version` stays at 37 so
/// older PandaCode releases can still open the database, and every read-write open adds any
/// missing column. A database with both columns takes no write lock.
pub(crate) fn ensure_agent_columns(db: &mut Connection) -> std::result::Result<(), String> {
    let mut missing = Vec::new();
    for (name, definition) in AGENT_COLUMNS {
        let exists: bool = db
            .query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('task_schedules') WHERE name=?1)", [name], |row| row.get(0))
            .map_err(|e| e.to_string())?;
        if !exists {
            missing.push((name, definition));
        }
    }
    if missing.is_empty() {
        return Ok(());
    }
    let upgrade = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|e| e.to_string())?;
    // Another app instance may have added them while this one waited.
    for (name, definition) in missing {
        let exists: bool = upgrade
            .query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('task_schedules') WHERE name=?1)", [name], |row| row.get(0))
            .map_err(|e| e.to_string())?;
        if !exists {
            upgrade.execute_batch(&format!("ALTER TABLE task_schedules ADD COLUMN {name} {definition};")).map_err(|e| e.to_string())?;
        }
    }
    upgrade.commit().map_err(|e| e.to_string())
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TaskSchedule {
    pub id: String,
    pub session_id: String,
    pub session_title: String,
    pub project_id: String,
    pub project_name: String,
    pub title: String,
    pub prompt: String,
    pub kind: String,
    pub interval_minutes: Option<i64>,
    pub time_of_day: Option<String>,
    pub days: Vec<i64>,
    /// For `cron`: the five-field expression.
    pub cron: Option<String>,
    /// IANA timezone for the clock kinds; None = this computer's local zone.
    pub timezone: Option<String>,
    pub watch_session_id: Option<String>,
    pub watch_session_title: Option<String>,
    pub only_on_success: bool,
    pub next_run_at: Option<i64>,
    pub last_run_at: Option<i64>,
    pub enabled: bool,
    pub created_by: String,
    pub created_by_session: Option<String>,
    pub run_count: i64,
    pub max_runs: Option<i64>,
    /// Groups the steps of one workflow.
    pub workflow_id: Option<String>,
    /// For a workflow `after` step: the step whose run must come first.
    pub chain_from_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    /// Title of the thread that created it (for the trace), not part of the IPC type.
    #[serde(skip)]
    pub created_by_title: Option<String>,
    /// For a pending `after` run: whether the watched run succeeded.
    #[serde(skip)]
    pub trigger_ok: Option<bool>,
    /// The harness and model this schedule wakes its thread with; both null means the
    /// thread's current agent (#496).
    pub agent_provider: Option<String>,
    pub agent_model: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleRun {
    pub id: String,
    pub schedule_id: String,
    pub session_id: String,
    pub title: String,
    pub at: i64,
    pub outcome: String,
    pub detail: String,
    pub sequence: i64,
    pub manual: bool,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ScheduleInput {
    pub session_id: String,
    pub title: String,
    pub prompt: String,
    pub kind: String,
    pub interval_minutes: Option<i64>,
    pub time_of_day: Option<String>,
    pub days: Vec<i64>,
    /// For `cron`: the five-field expression.
    pub cron: Option<String>,
    /// IANA timezone for the clock kinds; None/empty = this computer's local zone.
    pub timezone: Option<String>,
    pub run_at: Option<i64>,
    pub watch_session_id: Option<String>,
    pub only_on_success: bool,
    pub max_runs: Option<i64>,
    pub workflow_id: Option<String>,
    pub chain_from_id: Option<String>,
    /// A harness id from the known list, with the model to run it on. Both or neither.
    pub agent_provider: Option<String>,
    pub agent_model: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct SchedulerSettings {
    pub agents_may_schedule: bool,
    pub ask_before_messaging_other_tasks: bool,
    pub paused: bool,
    pub agent_limit_per_task: i64,
}

impl Default for SchedulerSettings {
    fn default() -> Self {
        Self { agents_may_schedule: true, ask_before_messaging_other_tasks: true, paused: false, agent_limit_per_task: 10 }
    }
}

pub(crate) fn settings(store: &Store) -> Result<SchedulerSettings> {
    let content: Option<String> = store.db.query_row("SELECT content FROM scheduler_settings WHERE id=1", [], |r| r.get(0)).optional().map_err(|e| e.to_string())?;
    Ok(content.and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default())
}

pub(crate) fn set_settings(store: &Store, settings: &SchedulerSettings) -> Result<SchedulerSettings> {
    if !(0..=100).contains(&settings.agent_limit_per_task) {
        return Err("The per-thread agent limit must be 0 to 100.".into());
    }
    let content = serde_json::to_string(settings).map_err(|e| e.to_string())?;
    store.db.execute("INSERT INTO scheduler_settings(id,content) VALUES(1,?1) ON CONFLICT(id) DO UPDATE SET content=excluded.content", [content]).map_err(|e| e.to_string())?;
    self::settings(store)
}

/// Records where schedule `id` was last saved: from a remote device (PandaConnect) or not (the
/// desktop, an agent).
pub(crate) fn mark_saved_remotely(store: &Store, id: &str, remote: bool) -> Result<()> {
    store.db.execute("UPDATE task_schedules SET saved_remotely=?2 WHERE id=?1", params![id, remote]).map_err(|e| e.to_string())?;
    Ok(())
}

pub(crate) fn saved_remotely(store: &Store, id: &str) -> Result<bool> {
    Ok(store.db.query_row("SELECT saved_remotely FROM task_schedules WHERE id=?1", [id], |r| r.get(0)).optional().map_err(|e| e.to_string())?.unwrap_or(false))
}

/// Recorded when a schedule saved from a remote device (or carried over from before version 37,
/// which did not record it) fires at a thread that now leads a team
/// while "Full access for remote tasks" is off: the team's workers would run in full access.
pub(crate) const REMOTE_TEAM_SKIP: &str = "Skipped: this schedule may have been saved from a remote device and its thread now leads a team, whose workers run with full access. Allow full access for remote tasks, or open the schedule on this computer and save it again to clear this.";

/// Whether a firing schedule may send: one saved from a remote device reaches a thread that
/// leads a team only while the host allows full access for remote tasks (as at save time).
pub(crate) fn remote_team_gate(store: &Store, schedule: &TaskSchedule, remote_full_access: bool) -> Result<Option<&'static str>> {
    if remote_full_access || !saved_remotely(store, &schedule.id)? {
        return Ok(None);
    }
    let leads_team = crate::architect::leads_team(store, &schedule.session_id)?;
    Ok(leads_team.then_some(REMOTE_TEAM_SKIP))
}

const COLUMNS: &str = "t.id,t.session_id,s.title,s.project_id,p.name,t.title,t.prompt,t.kind,t.interval_minutes,t.time_of_day,t.days,t.watch_session_id,w.title,t.only_on_success,t.next_run_at,t.last_run_at,t.enabled,t.created_by,t.created_by_session,t.run_count,t.max_runs,t.created_at,t.updated_at,c.title,t.trigger_ok,t.workflow_id,t.chain_from_id,t.agent_provider,t.agent_model";,t.cron,t.timezone";
const FROM: &str = "FROM task_schedules t JOIN sessions s ON s.id=t.session_id JOIN projects p ON p.id=s.project_id LEFT JOIN sessions w ON w.id=t.watch_session_id LEFT JOIN sessions c ON c.id=t.created_by_session";

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<TaskSchedule> {
    Ok(TaskSchedule {
        id: r.get(0)?,
        session_id: r.get(1)?,
        session_title: r.get(2)?,
        project_id: r.get(3)?,
        project_name: r.get(4)?,
        title: r.get(5)?,
        prompt: r.get(6)?,
        kind: r.get(7)?,
        interval_minutes: r.get(8)?,
        time_of_day: r.get(9)?,
        days: serde_json::from_str(&r.get::<_, String>(10)?).unwrap_or_default(),
        watch_session_id: r.get(11)?,
        watch_session_title: r.get(12)?,
        only_on_success: r.get(13)?,
        next_run_at: r.get(14)?,
        last_run_at: r.get(15)?,
        enabled: r.get(16)?,
        created_by: r.get(17)?,
        created_by_session: r.get(18)?,
        run_count: r.get(19)?,
        max_runs: r.get(20)?,
        created_at: r.get(21)?,
        updated_at: r.get(22)?,
        created_by_title: r.get(23)?,
        trigger_ok: r.get(24)?,
        workflow_id: r.get(25)?,
        chain_from_id: r.get(26)?,
        agent_provider: r.get(27)?,
        agent_model: r.get(28)?,
        cron: r.get(29)?,
        timezone: r.get(30)?,
    })
}

/// Schedules matching `filter` (SQL over `t`, `s`, `w`), soonest first, never-due last.
pub(crate) fn select(store: &Store, filter: &str, args: impl rusqlite::Params) -> Result<Vec<TaskSchedule>> {
    let sql = format!("SELECT {COLUMNS} {FROM} WHERE {filter} ORDER BY t.next_run_at IS NULL, t.next_run_at, t.created_at, t.id");
    let mut statement = store.db.prepare_cached(&sql).map_err(|e| e.to_string())?;
    let rows = statement.query_map(args, row).map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())
}

pub(crate) fn list(store: &Store, session_id: Option<&str>) -> Result<Vec<TaskSchedule>> {
    // Separate statements, so a thread's list uses `task_schedules_session`.
    match session_id {
        Some(session_id) => select(store, "t.session_id=?1", [session_id]),
        None => select(store, "1", params![]),
    }
}

pub(crate) fn get(store: &Store, id: &str) -> Result<TaskSchedule> {
    select(store, "t.id=?1", [id])?.pop().ok_or_else(|| "This schedule no longer exists.".into())
}

/// The next clock slot after `after`: interval and daily/weekly arithmetic recheck the
/// offset at the slot in the schedule's timezone (local when unset); cron scans the
/// expression in it.
fn next_slot(kind: &str, interval_minutes: Option<i64>, time_of_day: Option<&str>, days: &[i64], cron: Option<&str>, timezone: Option<&str>, after: i64) -> Option<i64> {
    if kind == "cron" {
        let expr = cron::parse(cron?);
        return expr.and_then(|expr| cron::cron_next_fire(&expr, timezone.unwrap_or_default(), after));
    }
    next_run_zoned(kind, interval_minutes, time_of_day, days, after, |at| zone_offset(timezone, at))
}

/// The UTC offset in ms at `at` in `timezone` (an IANA name); unset falls back to the
/// computer's zone.
fn zone_offset(timezone: Option<&str>, at: i64) -> i64 {
    match timezone.and_then(|name| name.parse::<chrono_tz::Tz>().ok()) {
        Some(tz) => offset_ms(tz, at),
        None => local_offset_ms(at),
    }
}

fn offset_ms<T: chrono::TimeZone>(tz: T, at: i64) -> i64 {
    use chrono::Offset;
    tz.timestamp_millis_opt(at).single().map_or(0, |time| i64::from(time.offset().fix().local_minus_utc()) * 1000)
}

/// Whether an `after` schedule waking `target` when `watch` ends would come back round to
/// `watch` through enabled `after` schedules (ignoring `exclude`, the one being edited).
fn would_loop(store: &Store, target: &str, watch: &str, exclude: Option<&str>) -> Result<bool> {
    store
        .db
        .query_row(
            "WITH RECURSIVE reach(id) AS (SELECT ?1 UNION SELECT t.session_id FROM task_schedules t JOIN reach r ON t.watch_session_id=r.id WHERE t.enabled=1 AND t.kind='after' AND t.id IS NOT ?3)
             SELECT EXISTS(SELECT 1 FROM reach WHERE id=?2)",
            params![target, watch, exclude],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())
}

fn loop_error(watch: &str, target: &str) -> String {
    format!("This would loop: “{target}” runs after “{watch}”, and its own schedules lead back to “{watch}”.")
}

/// A validated input: normalized fields plus the first run.
#[derive(Debug)]
struct Plan {
    input: ScheduleInput,
    next_run_at: Option<i64>,
}

fn time_of_day(text: Option<&str>) -> Result<String> {
    text.map(str::trim)
        .and_then(|text| text.split_once(':'))
        .filter(|(hours, minutes)| (1..=2).contains(&hours.len()) && minutes.len() == 2)
        .and_then(|(hours, minutes)| Some((hours.parse::<u32>().ok()?, minutes.parse::<u32>().ok()?)))
        .filter(|(hours, minutes)| *hours < 24 && *minutes < 60)
        .map(|(hours, minutes)| format!("{hours:02}:{minutes:02}"))
        .ok_or_else(|| "Use a 24-hour local time like 09:30.".into())
}

/// The schedule's IANA timezone for the clock kinds: empty means this computer's zone
/// (today's behaviour). The canonical name is stored, so the UI round-trips it.
fn timezone(text: Option<&str>) -> Result<Option<String>> {
    let text = text.map(str::trim).unwrap_or_default();
    if text.is_empty() {
        return Ok(None);
    }
    let zone: chrono_tz::Tz = text.parse().map_err(|_| format!("Unknown timezone: {text}."))?;
    Ok(Some(zone.name().to_owned()))
}

fn validate(store: &Store, input: &ScheduleInput, existing: Option<&str>, now: i64) -> Result<Plan> {
    let target = store.session(&input.session_id).map_err(|_| String::from("That thread no longer exists."))?;
    if target.draft {
        return Err("Send this thread's first message before scheduling it.".into());
    }
    let prompt = input.prompt.trim().to_owned();
    if prompt.is_empty() {
        return Err("Write the message the thread should be sent.".into());
    }
    if prompt.len() > PROMPT_LIMIT {
        return Err("Keep the message under 16 MiB.".into());
    }
    let title = input.title.trim();
    if title.chars().count() > 120 {
        return Err("Keep the title under 120 characters.".into());
    }
    let title = if title.is_empty() { prompt.lines().next().unwrap_or_default().chars().take(60).collect() } else { title.to_owned() };
    if input.max_runs.is_some_and(|runs| !(1..=1000).contains(&runs)) {
        return Err("Max runs must be 1 to 1000, or empty to run until removed.".into());
    }
    let (agent_provider, agent_model) = agent_pair(input)?;
    let mut plan = ScheduleInput { session_id: target.id.clone(), title, prompt, kind: input.kind.clone(), max_runs: input.max_runs, ..Default::default() };
    let next_run_at = match input.kind.as_str() {
        "once" => {
            let at = input.run_at.ok_or("Pick when the one-off run should happen.")?;
            if at < now - MINUTE {
                return Err("That time has already passed.".into());
            }
            if at > now + 366 * DAY {
                return Err("Schedule one-off runs within a year.".into());
            }
            Some(at.max(now))
        }
        "interval" => {
            let minutes = input.interval_minutes.filter(|m| (5..=7 * 24 * 60).contains(m)).ok_or("Intervals are 5 minutes to 7 days (10080 minutes).")?;
            plan.interval_minutes = Some(minutes);
            Some(now + minutes * MINUTE)
        }
        kind @ ("daily" | "weekdays" | "weekly") => {
            let time = time_of_day(input.time_of_day.as_deref())?;
            if kind == "weekly" {
                if input.days.is_empty() {
                    return Err("Pick at least one day for a weekly schedule.".into());
                }
                if input.days.iter().any(|day| !(0..=6).contains(day)) {
                    return Err("Days are 0 (Sunday) to 6 (Saturday).".into());
                }
                let mut days = input.days.clone();
                days.sort_unstable();
                days.dedup();
                plan.days = days;
            }
            plan.timezone = timezone(input.timezone.as_deref())?;
            let next = next_slot(kind, None, Some(&time), &plan.days, None, plan.timezone.as_deref(), now);
            plan.time_of_day = Some(time);
            Some(next.ok_or("Could not find the next run for that time.")?)
        }
        "cron" => {
            let expr = input
                .cron
                .as_deref()
                .map(str::trim)
                .filter(|expr| !expr.is_empty())
                .ok_or("Write a cron expression: five fields (minute hour day-of-month month day-of-week).")?;
            let parsed = cron::parse_cron(expr)?;
            plan.timezone = timezone(input.timezone.as_deref())?;
            plan.cron = Some(expr.to_owned());
            let next = cron::cron_next_fire(&parsed, plan.timezone.as_deref().unwrap_or_default(), now);
            Some(next.ok_or("Could not find the next run for that cron expression.")?)
        }
        "after" => {
            let watch_id = input.watch_session_id.as_deref().filter(|id| !id.is_empty()).ok_or("Pick the thread whose run should trigger this one.")?;
            let watch = store.session(watch_id).map_err(|_| String::from("The thread to watch no longer exists."))?;
            if watch.id == target.id {
                return Err("A thread cannot wake itself after its own run; pick another thread to watch.".into());
            }
            if watch.project_id != target.project_id {
                return Err("The thread to watch must be in the same project.".into());
            }
            if watch.draft {
                return Err("The thread to watch has not started yet.".into());
            }
            if would_loop(store, &target.id, &watch.id, existing)? {
                return Err(loop_error(&watch.title, &target.title));
            }
            plan.watch_session_id = Some(watch.id);
            plan.only_on_success = input.only_on_success;
            None
        }
        _ => return Err(KINDS.into()),
    };
    plan.workflow_id = input.workflow_id.as_deref().map(str::trim).filter(|id| !id.is_empty()).map(str::to_owned);
    if plan.workflow_id.as_ref().is_some_and(|id| id.chars().count() > 64) {
        return Err("Keep the workflow ID under 64 characters.".into());
    }
    plan.chain_from_id = match input.chain_from_id.as_deref().map(str::trim).filter(|id| !id.is_empty()) {
        None => None,
        Some(id) => Some(chain_from(store, &plan, &target.project_id, id, existing)?),
    };
    plan.agent_provider = agent_provider;
    plan.agent_model = agent_model;
    Ok(Plan { input: plan, next_run_at })
}

/// The schedule's pinned harness and model, or neither. A schedule that names one harness but
/// not the model to run it on cannot work, so it is refused with the reason.
fn agent_pair(input: &ScheduleInput) -> Result<(Option<String>, Option<String>)> {
    let provider = input.agent_provider.as_deref().map(str::trim).filter(|id| !id.is_empty());
    let model = input.agent_model.as_deref().map(str::trim).filter(|id| !id.is_empty());
    match (provider, model) {
        (None, None) => Ok((None, None)),
        (Some(provider), Some(model)) => {
            if !crate::providers::PROVIDERS.iter().any(|(id, _)| *id == provider) {
                return Err("Unknown agent. Pick one from the list, or leave it on the thread's current agent.".into());
            }
            if model.chars().count() > 200 {
                return Err("The agent's model name is too long.".into());
            }
            Ok((Some(provider.to_owned()), Some(model.to_owned())))
        }
        _ => Err("Pick both an agent and its model, or neither.".into()),
    }
}

/// Checks a workflow step's predecessor: an existing schedule in the same project whose
/// thread is the one this `after` step watches.
fn chain_from(store: &Store, plan: &ScheduleInput, project_id: &str, id: &str, existing: Option<&str>) -> Result<String> {
    if plan.kind != "after" {
        return Err("Only an after schedule can follow another step.".into());
    }
    if Some(id) == existing {
        return Err("A step cannot follow itself.".into());
    }
    let before = get(store, id).map_err(|_| String::from("The step this one follows no longer exists."))?;
    if before.project_id != project_id {
        return Err("The step this one follows must be in the same project.".into());
    }
    if plan.watch_session_id.as_deref() != Some(before.session_id.as_str()) {
        return Err("A step must watch the thread its previous step wakes.".into());
    }
    Ok(before.id)
}

pub(crate) fn create(store: &Store, input: &ScheduleInput, created_by: &str, created_by_session: Option<&str>, now: i64) -> Result<TaskSchedule> {
    let Plan { input, next_run_at } = validate(store, input, None, now)?;
    let id = crate::storage::id();
    store
        .db
        .execute(
            "INSERT INTO task_schedules(id,session_id,title,prompt,kind,interval_minutes,time_of_day,days,watch_session_id,only_on_success,next_run_at,enabled,created_by,created_by_session,max_runs,created_at,updated_at,workflow_id,chain_from_id,agent_provider,agent_model,cron,timezone)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,1,?12,?13,?14,?15,?15,?16,?17,?18,?19,?20,?21)",
            params![id, input.session_id, input.title, input.prompt, input.kind, input.interval_minutes, input.time_of_day, json!(input.days).to_string(), input.watch_session_id, input.only_on_success, next_run_at, created_by, created_by_session, input.max_runs, now, input.workflow_id, input.chain_from_id, input.agent_provider, input.agent_model, input.cron, input.timezone],
        )
        .map_err(|e| e.to_string())?;
    get(store, &id)
}

#[cfg(test)]
fn update(store: &Store, id: &str, input: &ScheduleInput, now: i64) -> Result<TaskSchedule> {
    update_schedule(store, id, input, None, now)
}

fn update_schedule(store: &Store, id: &str, input: &ScheduleInput, remote: Option<bool>, now: i64) -> Result<TaskSchedule> {
    let transaction = store.db.unchecked_transaction().map_err(|e| e.to_string())?;
    let before = get(store, id)?;
    if input.max_runs.is_some_and(|max| max <= before.run_count) {
        return Err(format!("This schedule has already run {} times; set Max runs above that, or leave it empty.", before.run_count));
    }
    let Plan { input, next_run_at } = validate(store, input, Some(id), now)?;
    let timing_changed = before.session_id != input.session_id
        || before.kind != input.kind
        || before.interval_minutes != input.interval_minutes
        || before.time_of_day != input.time_of_day
        || before.days != input.days
        || before.watch_session_id != input.watch_session_id
        || before.only_on_success != input.only_on_success
        || before.cron != input.cron
        || before.timezone != input.timezone
        || before.chain_from_id != input.chain_from_id
        || (input.kind == "once" && before.next_run_at != next_run_at);
    transaction
        .execute(
            "UPDATE task_schedules SET session_id=?2,title=?3,prompt=?4,kind=?5,interval_minutes=?6,time_of_day=?7,days=?8,watch_session_id=?9,only_on_success=?10,next_run_at=?11,max_runs=?12,updated_at=MAX(updated_at+1,?13),workflow_id=?14,chain_from_id=?15,trigger_ok=CASE WHEN ?16 THEN NULL ELSE trigger_ok END,agent_provider=?17,agent_model=?18,cron=?19,timezone=?20 WHERE id=?1",
            params![id, input.session_id, input.title, input.prompt, input.kind, input.interval_minutes, input.time_of_day, json!(input.days).to_string(), input.watch_session_id, input.only_on_success, next_run_at, input.max_runs, now, input.workflow_id, input.chain_from_id, timing_changed, input.agent_provider, input.agent_model, input.cron, input.timezone],
        )
        .map_err(|e| e.to_string())?;
    let schedule = get(store, id)?;
    if let Some(remote) = remote {
        mark_saved_remotely(store, id, remote)?;
    }
    transaction.commit().map_err(|e| e.to_string())?;
    if timing_changed {
        firing::note_timing_edit(id);
    }
    Ok(schedule)
}

fn exhausted(schedule: &TaskSchedule) -> bool {
    schedule.max_runs.is_some_and(|max| schedule.run_count >= max)
}

pub(crate) fn set_enabled(store: &Store, id: &str, enabled: bool, now: i64) -> Result<TaskSchedule> {
    let schedule = get(store, id)?;
    let next = if !enabled {
        schedule.next_run_at
    } else if exhausted(&schedule) {
        return Err("This schedule has used all its runs. Raise Max runs to turn it on.".into());
    } else {
        match schedule.kind.as_str() {
            "once" => Some(schedule.next_run_at.filter(|at| *at >= now - MINUTE).ok_or("This one-off run has passed. Edit it to pick a new time.")?),
            "after" => {
                let watch = schedule.watch_session_id.as_deref().unwrap_or_default();
                if would_loop(store, &schedule.session_id, watch, Some(id))? {
                    return Err(loop_error(schedule.watch_session_title.as_deref().unwrap_or("a task"), &schedule.session_title));
                }
                None
            }
            kind => next_slot(kind, schedule.interval_minutes, schedule.time_of_day.as_deref(), &schedule.days, schedule.cron.as_deref(), schedule.timezone.as_deref(), now),
        }
    };
    store
        .db
        .execute("UPDATE task_schedules SET enabled=?2,next_run_at=?3,consecutive_failures=CASE WHEN ?2 THEN 0 ELSE consecutive_failures END,updated_at=MAX(updated_at+1,?4) WHERE id=?1", params![id, enabled, next, now])
        .map_err(|e| e.to_string())?;
    // At the run limit, an explicit disable can leave `enabled` unchanged.
    firing::note_enabled_edit(id, enabled);
    get(store, id)
}

pub(crate) fn delete(store: &Store, id: &str) -> Result<TaskSchedule> {
    let schedule = get(store, id)?;
    store.db.execute("DELETE FROM task_schedules WHERE id=?1", [id]).map_err(|e| e.to_string())?;
    Ok(schedule)
}

pub(crate) fn snooze(store: &Store, id: &str, minutes: i64, now: i64) -> Result<TaskSchedule> {
    if !(1..=7 * 24 * 60).contains(&minutes) {
        return Err("Snooze for 1 minute to 7 days.".into());
    }
    let schedule = get(store, id)?;
    let next = schedule.next_run_at.filter(|_| schedule.enabled).ok_or("This schedule has no upcoming run to snooze.")?;
    store.db.execute("UPDATE task_schedules SET next_run_at=?2,updated_at=?3 WHERE id=?1", params![id, next.max(now) + minutes * MINUTE, now]).map_err(|e| e.to_string())?;
    get(store, id)
}

/// Enabled clock schedules whose time has come, unless the scheduler is paused.
pub(crate) fn due(store: &Store, now: i64) -> Result<Vec<TaskSchedule>> {
    if settings(store)?.paused {
        return Ok(Vec::new());
    }
    let mut due = select(store, "t.enabled=1 AND t.next_run_at IS NOT NULL AND t.next_run_at<=?1 AND (t.max_runs IS NULL OR t.run_count<t.max_runs)", [now])?;
    due.truncate(20);
    Ok(due)
}

/// Marks the `after` schedules watching `session_id` due, for the clock loop to fire. A
/// paused scheduler holds them, and quick repeat finishes coalesce into one pending run.
/// A workflow step (`chain_from_id`) arms only when its previous step has run since it
/// last did and the watched thread has taken a prompt since (a step queued behind a busy
/// turn waits for the turn that reads it), so it runs once per pass, never on an unrelated turn end.
pub(crate) fn trigger(store: &Store, session_id: &str, successful: bool, now: i64) -> Result<usize> {
    store
        .db
        .prepare_cached(
            "UPDATE task_schedules SET next_run_at=COALESCE(next_run_at,MAX(?3,COALESCE(last_run_at,0)+?4)),trigger_ok=?2,updated_at=?3
             WHERE enabled=1 AND kind='after' AND watch_session_id=?1 AND (only_on_success=0 OR ?2) AND (max_runs IS NULL OR run_count<max_runs)
               AND (chain_from_id IS NULL OR ((SELECT p.last_run_at FROM task_schedules p WHERE p.id=task_schedules.chain_from_id)>COALESCE(last_run_at,0)
                 AND (SELECT MAX(created_at) FROM messages WHERE session_id=?1 AND role='user')>=(SELECT p.last_run_at FROM task_schedules p WHERE p.id=task_schedules.chain_from_id)))",
        )
        .and_then(|mut update| update.execute(params![session_id, successful, now, AFTER_GAP]))
        .map_err(|e| e.to_string())
}

/// Moves a schedule past this run before it fires: counts the run, finds the next slot
/// (skipping missed ones), and turns off one-off and used-up schedules. A manual run
/// keeps the next clock slot.
pub(crate) fn advance(store: &Store, schedule: &TaskSchedule, now: i64, manual: bool) -> Result<TaskSchedule> {
    let runs = schedule.run_count + 1;
    let finished = schedule.kind == "once" || schedule.max_runs.is_some_and(|max| runs >= max);
    let next = match schedule.kind.as_str() {
        _ if finished => None,
        // Run now leaves a pending trigger (or the next clock slot) in place.
        _ if manual => schedule.next_run_at,
        "after" => None,
        kind => next_slot(kind, schedule.interval_minutes, schedule.time_of_day.as_deref(), &schedule.days, schedule.cron.as_deref(), schedule.timezone.as_deref(), now),
    };
    store
        .db
        .prepare_cached(
            "UPDATE task_schedules SET run_count=?2,last_run_at=?3,next_run_at=?4,enabled=CASE WHEN ?5 THEN 0 ELSE enabled END,trigger_ok=CASE WHEN ?6 THEN trigger_ok END,updated_at=?3 WHERE id=?1 AND run_count=?7",
        )
        .and_then(|mut update| update.execute(params![schedule.id, runs, now, next, finished, manual, schedule.run_count]))
        .map_err(|e| e.to_string())
        .and_then(|changed| if changed == 0 { Err(String::from("This schedule already ran.")) } else { Ok(()) })?;
    // The trace reports what triggered this run.
    Ok(TaskSchedule { trigger_ok: schedule.trigger_ok.filter(|_| !manual), ..get(store, &schedule.id)? })
}

fn run_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<ScheduleRun> {
    Ok(ScheduleRun { id: r.get(0)?, schedule_id: r.get(1)?, session_id: r.get(2)?, title: r.get(3)?, at: r.get(4)?, outcome: r.get(5)?, detail: r.get(6)?, sequence: r.get(7)?, manual: r.get(8)? })
}

/// Records a run and keeps the newest `RUNS_PER_SESSION` per thread.
pub(crate) fn record_run(store: &Store, schedule: &TaskSchedule, at: i64, outcome: &str, detail: &str, manual: bool) -> Result<ScheduleRun> {
    let id = crate::storage::id();
    store.in_transaction(|| {
        let db = &store.db;
        db.prepare_cached(
            "INSERT INTO task_schedule_runs(id,schedule_id,session_id,title,at,outcome,detail,sequence,manual) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        )
        .and_then(|mut insert| insert.execute(params![id, schedule.id, schedule.session_id, schedule.title, at, outcome, detail, schedule.run_count, manual]))
        .map_err(|e| e.to_string())?;
        db.prepare_cached(
            "DELETE FROM task_schedule_runs WHERE session_id=?1 AND id NOT IN (SELECT id FROM task_schedule_runs WHERE session_id=?1 ORDER BY at DESC, rowid DESC LIMIT ?2)",
        )
        .and_then(|mut delete| delete.execute(params![schedule.session_id, RUNS_PER_SESSION]))
        .map_err(|e| e.to_string())?;
        db.prepare_cached("SELECT id,schedule_id,session_id,title,at,outcome,detail,sequence,manual FROM task_schedule_runs WHERE id=?1")
            .and_then(|mut query| query.query_row([&id], run_row))
            .map_err(|e| e.to_string())
    })
}

pub(crate) fn runs(store: &Store, session_id: Option<&str>, schedule_id: Option<&str>, limit: i64) -> Result<Vec<ScheduleRun>> {
    // One statement per filter shape, so SQLite can use the session or schedule index;
    // an absent filter stays bound as a constant `NULL` test.
    let filter = match (session_id.is_some(), schedule_id.is_some()) {
        (true, true) => "session_id=?1 AND schedule_id=?2",
        (true, false) => "session_id=?1 AND ?2 IS NULL",
        (false, true) => "?1 IS NULL AND schedule_id=?2",
        (false, false) => "?1 IS NULL AND ?2 IS NULL",
    };
    let mut statement = store
        .db
        .prepare_cached(&format!("SELECT id,schedule_id,session_id,title,at,outcome,detail,sequence,manual FROM task_schedule_runs WHERE {filter} ORDER BY at DESC, rowid DESC LIMIT ?3"))
        .map_err(|e| e.to_string())?;
    let rows = statement.query_map(params![session_id, schedule_id, limit.clamp(1, RUNS_PER_SESSION)], run_row).map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())
}

/// Counts a failed delivery; three in a row turn the schedule off. Returns the detail to record.
fn note_outcome(store: &Store, schedule: &TaskSchedule, error: Option<&str>) -> Result<String> {
    let db = &store.db;
    let Some(error) = error else {
        db.prepare_cached("UPDATE task_schedules SET consecutive_failures=0 WHERE id=?1")
            .and_then(|mut update| update.execute([&schedule.id]))
            .map_err(|e| e.to_string())?;
        return Ok(String::new());
    };
    store.in_transaction(|| {
        let failures: i64 = db
            .prepare_cached("UPDATE task_schedules SET consecutive_failures=consecutive_failures+1 WHERE id=?1 RETURNING consecutive_failures")
            .and_then(|mut update| update.query_row([&schedule.id], |r| r.get(0)).optional())
            .map_err(|e| e.to_string())?
            .unwrap_or_default();
        if failures >= FAILURE_LIMIT {
            db.prepare_cached("UPDATE task_schedules SET enabled=0,next_run_at=NULL WHERE id=?1")
                .and_then(|mut update| update.execute([&schedule.id]))
                .map_err(|e| e.to_string())?;
            return Ok(format!("{error} Turned off after {FAILURE_LIMIT} failures in a row."));
        }
        Ok(error.to_owned())
    })
}

pub(crate) fn notify_changed() {
    // A stored permit: a loop between its query and its wait still sees the change.
    SCHEDULES_CHANGED.notify_one();
}

pub(crate) fn changed(app: &tauri::AppHandle, session_id: Option<&str>) {
    notify_changed();
    let _ = app.emit("schedules-changed", json!({"sessionId": session_id}));
}

/// The only tick dispatcher: a tick at startup (overdue runs fire once), then a tick when the next
/// armed schedule comes due (capped at `MAX_FUTURE_WAIT_SECONDS`) or something changes.
/// With no armed schedule, or a paused scheduler, it sleeps until a change.
pub(crate) fn start(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        let state = tauri::Manager::state::<AppState>(&app);
        run_loop(&state.store, &state.shutdown, &SCHEDULES_CHANGED, || firing::tick(&app)).await;
    });
}

async fn run_loop<F: Future<Output = ()>>(
    store: &Mutex<Store>,
    shutdown: &AtomicU8,
    changed: &tokio::sync::Notify,
    mut tick: impl FnMut() -> F,
) {
    loop {
        if shutdown.load(Ordering::SeqCst) != 0 {
            break;
        }
        tick().await;
        if shutdown.load(Ordering::SeqCst) != 0 {
            break;
        }
        let wait = {
            let Ok(store) = store.lock() else {
                eprintln!("Task scheduler stopped: store mutex is poisoned.");
                break;
            };
            match next_armed(&store) {
                Ok(next) => tick_wait(next, crate::storage::now()),
                // A failed read may have hidden an armed schedule. Retry it on the normal cadence.
                Err(_) => Some(Duration::from_secs(TICK_SECONDS)),
            }
        };
        if shutdown.load(Ordering::SeqCst) != 0 {
            break;
        }
        if let Some(wait) = wait {
            let _ = tokio::time::timeout(wait, changed.notified()).await;
        } else {
            changed.notified().await;
        }
        if shutdown.load(Ordering::SeqCst) != 0 {
            break;
        }
    }
}

/// When the earliest armed schedule is due; None with none armed or the scheduler paused.
fn next_armed(store: &Store) -> Result<Option<i64>> {
    if settings(store)?.paused {
        return Ok(None);
    }
    store
        .db
        .query_row(
            "SELECT MIN(next_run_at) FROM task_schedules WHERE enabled=1 AND next_run_at IS NOT NULL AND (max_runs IS NULL OR run_count<max_runs)",
            [],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())
}

/// How long the loop may sleep after a tick. A due run that could not fire is retried on the
/// old cadence rather than in a spin; a future one wakes the loop when it comes due (capped at
/// `MAX_FUTURE_WAIT_SECONDS` to absorb wall-clock, DST or suspend shifts).
fn tick_wait(next: Option<i64>, now: i64) -> Option<Duration> {
    let at = next?;
    let millis = if at <= now {
        TICK_SECONDS * 1000
    } else {
        at.abs_diff(now).min(MAX_FUTURE_WAIT_SECONDS * 1000)
    };
    Some(Duration::from_millis(millis))
}

fn lock(state: &AppState) -> Result<std::sync::MutexGuard<'_, Store>> {
    state.store.lock().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn schedules_list(state: State<'_, AppState>, session_id: Option<String>) -> Result<Vec<TaskSchedule>> {
    list(&*lock(&state)?, session_id.as_deref())
}

#[tauri::command]
pub async fn schedule_create(app: tauri::AppHandle, state: State<'_, AppState>, input: ScheduleInput) -> Result<TaskSchedule> {
    save_create(&app, &state, &input, false)
}

/// Creates a user's schedule, recording whether a remote device saved it (`remote_team_gate`).
pub(crate) fn save_create(app: &tauri::AppHandle, state: &State<'_, AppState>, input: &ScheduleInput, remote: bool) -> Result<TaskSchedule> {
    let schedule = create_marked(&*lock(state)?, input, remote, crate::storage::now())?;
    changed(app, Some(&schedule.session_id));
    Ok(schedule)
}

/// A user's save and its `saved_remotely` mark in one transaction: a remote save never
/// leaves an enabled schedule marked as saved on this computer.
pub(crate) fn create_marked(store: &Store, input: &ScheduleInput, remote: bool, now: i64) -> Result<TaskSchedule> {
    let transaction = store.db.unchecked_transaction().map_err(|e| e.to_string())?;
    let schedule = create(store, input, "user", None, now)?;
    mark_saved_remotely(store, &schedule.id, remote)?;
    transaction.commit().map_err(|e| e.to_string())?;
    Ok(schedule)
}

/// [`create_marked`] for an edit.
pub(crate) fn update_marked(store: &Store, schedule_id: &str, input: &ScheduleInput, remote: bool, now: i64) -> Result<TaskSchedule> {
    update_schedule(store, schedule_id, input, Some(remote), now)
}

#[tauri::command]
pub async fn schedule_update(app: tauri::AppHandle, state: State<'_, AppState>, schedule_id: String, input: ScheduleInput) -> Result<TaskSchedule> {
    save_update(&app, &state, &schedule_id, &input, false)
}

/// Edits a schedule, recording whether a remote device saved it (`remote_team_gate`).
pub(crate) fn save_update(app: &tauri::AppHandle, state: &State<'_, AppState>, schedule_id: &str, input: &ScheduleInput, remote: bool) -> Result<TaskSchedule> {
    let (before, schedule) = {
        let store = lock(state)?;
        let before = get(&store, schedule_id)?;
        let schedule = update_marked(&store, schedule_id, input, remote, crate::storage::now())?;
        (before, schedule)
    };
    // Moving a schedule to another thread changes both threads' lists.
    changed(app, (before.session_id == schedule.session_id).then_some(schedule.session_id.as_str()));
    Ok(schedule)
}

#[tauri::command]
pub async fn schedule_set_enabled(app: tauri::AppHandle, state: State<'_, AppState>, schedule_id: String, enabled: bool) -> Result<TaskSchedule> {
    let schedule = set_enabled(&*lock(&state)?, &schedule_id, enabled, crate::storage::now())?;
    changed(&app, Some(&schedule.session_id));
    Ok(schedule)
}

#[tauri::command]
pub async fn schedule_delete(app: tauri::AppHandle, state: State<'_, AppState>, schedule_id: String) -> Result<()> {
    let schedule = delete(&*lock(&state)?, &schedule_id)?;
    changed(&app, Some(&schedule.session_id));
    Ok(())
}

async fn claim_manual(
    state: &AppState,
    schedule_id: &str,
) -> Result<(TaskSchedule, tokio::sync::OwnedMutexGuard<()>)> {
    let guard = firing::lock_schedule(schedule_id).await;
    let schedule = {
        let store = lock(state)?;
        let schedule = get(&store, schedule_id)?;
        if exhausted(&schedule) {
            return Err("This schedule has used all its runs. Raise Max runs to run it again.".into());
        }
        schedule
    };
    if firing::console_only(state, &schedule.session_id) {
        return Err("This thread's harness console is open; close it, then run the schedule.".into());
    }
    let schedule = advance(&*lock(state)?, &schedule, crate::storage::now(), true)?;
    Ok((schedule, guard))
}

#[tauri::command]
pub async fn schedule_run_now(app: tauri::AppHandle, state: State<'_, AppState>, schedule_id: String) -> Result<ScheduleRun> {
    let (schedule, _claim) = claim_manual(&state, &schedule_id).await?;
    firing::deliver(&app, &schedule, true).await
}

#[tauri::command]
pub async fn schedule_snooze(app: tauri::AppHandle, state: State<'_, AppState>, schedule_id: String, minutes: i64) -> Result<TaskSchedule> {
    let schedule = snooze(&*lock(&state)?, &schedule_id, minutes, crate::storage::now())?;
    changed(&app, Some(&schedule.session_id));
    Ok(schedule)
}

#[tauri::command]
pub async fn schedule_runs(state: State<'_, AppState>, session_id: Option<String>, schedule_id: Option<String>, limit: Option<i64>) -> Result<Vec<ScheduleRun>> {
    runs(&*lock(&state)?, session_id.as_deref(), schedule_id.as_deref(), limit.unwrap_or(50))
}

#[tauri::command]
pub async fn scheduler_settings(state: State<'_, AppState>) -> Result<SchedulerSettings> {
    settings(&*lock(&state)?)
}

#[tauri::command]
pub async fn scheduler_set_settings(app: tauri::AppHandle, state: State<'_, AppState>, settings: SchedulerSettings) -> Result<SchedulerSettings> {
    let saved = set_settings(&*lock(&state)?, &settings)?;
    // This also wakes the scheduler on resume to fire what came due while paused.
    changed(&app, None);
    Ok(saved)
}

#[cfg(test)]
#[path = "schedules_loop_tests.rs"]
mod loop_tests;
