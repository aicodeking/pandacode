//! Bot schedules and check-ins. Times are computed in the computer's local time zone
//! with plain arithmetic on a fixed UTC offset sampled at scheduling time, so a run
//! lands at the wall-clock time the user chose; the next run is recomputed after
//! every run, which absorbs daylight-saving changes. Overdue runs after a restart
//! run once, not once per missed slot.

use super::{gateway, Bot};
use crate::{storage::Store, AppState, Result};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashSet;
use tauri::{Emitter, Manager, State};

const MINUTE: i64 = 60_000;
const DAY: i64 = 24 * 60 * MINUTE;
const SCHEDULE_BATCH_SIZE: i64 = 20;
/// Retry backoff when an overdue schedule or heartbeat could not be advanced (matches `schedules::TICK_SECONDS`).
const RETRY_WAIT: std::time::Duration = std::time::Duration::from_secs(15);
/// Longest wait while something is armed. On macOS `power::on_wake` wakes the loop after sleep, so
/// the 5-minute cap only absorbs wall-clock and DST shifts. Elsewhere nothing reports a wake and
/// timers pause during suspend, so the cap stays at the old 30 s tick to bound how late a run that
/// came due during suspend fires. With nothing armed the loop waits for `notify` alone.
#[cfg(target_os = "macos")]
const MAX_WAIT: std::time::Duration = std::time::Duration::from_secs(300);
#[cfg(not(target_os = "macos"))]
const MAX_WAIT: std::time::Duration = std::time::Duration::from_secs(30);
/// Woken by every bot/schedule/heartbeat mutation (`notify`), so an idle scheduler sleeps with 0 wakeups.
static BOT_SCHEDULE_WAKE: tokio::sync::Notify = tokio::sync::Notify::const_new();

pub(crate) fn notify() {
    BOT_SCHEDULE_WAKE.notify_one();
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Schedule {
    pub id: String,
    pub bot_id: String,
    pub title: String,
    pub prompt: String,
    pub kind: String,
    pub interval_minutes: Option<i64>,
    pub time_of_day: Option<String>,
    pub next_run_at: Option<i64>,
    pub last_run_at: Option<i64>,
    pub enabled: bool,
    pub created_by: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ScheduleInput {
    pub title: String,
    pub prompt: String,
    pub kind: String,
    pub interval_minutes: Option<i64>,
    pub time_of_day: Option<String>,
    /// For `once`: when to run, in ms.
    pub run_at: Option<i64>,
}

/// The local UTC offset in ms at `at`, from the operating system's time zone.
pub(crate) fn local_offset_ms(at: i64) -> i64 {
    use chrono::{Offset, TimeZone};
    chrono::Local.timestamp_millis_opt(at).single().map_or(0, |time| i64::from(time.offset().fix().local_minus_utc()) * 1000)
}

fn parse_time(text: &str) -> Option<i64> {
    let (hours, minutes) = text.trim().split_once(':')?;
    let (hours, minutes): (i64, i64) = (hours.parse().ok()?, minutes.parse().ok()?);
    ((0..24).contains(&hours) && (0..60).contains(&minutes)).then_some((hours * 60 + minutes) * MINUTE)
}

/// Next run strictly after `after`, given a fixed local offset.
pub(crate) fn next_run(kind: &str, interval_minutes: Option<i64>, time_of_day: Option<&str>, after: i64, offset: i64) -> Option<i64> {
    next_run_on(kind, interval_minutes, time_of_day, &[], after, offset)
}

/// Like `next_run`, plus `weekly`: at `time_of_day` on `days` (0 = Sunday).
pub(crate) fn next_run_on(kind: &str, interval_minutes: Option<i64>, time_of_day: Option<&str>, days: &[i64], after: i64, offset: i64) -> Option<i64> {
    match kind {
        "interval" => interval_minutes.filter(|m| (5..=7 * 24 * 60).contains(m)).map(|m| after + m * MINUTE),
        "daily" | "weekdays" | "weekly" => {
            let at = parse_time(time_of_day?)?;
            let local = after + offset;
            let mut day_start = local.div_euclid(DAY) * DAY;
            for _ in 0..8 {
                let candidate = day_start + at;
                // 1970-01-01 was a Thursday, so (days + 4) % 7 counts from Sunday.
                let weekday = (candidate.div_euclid(DAY) + 4).rem_euclid(7); // 0 = Sunday
                let weekend = weekday == 0 || weekday == 6;
                let allowed = match kind {
                    "daily" => true,
                    "weekdays" => !weekend,
                    _ => days.contains(&weekday),
                };
                if candidate > local && allowed {
                    return Some(candidate - offset);
                }
                day_start += DAY;
            }
            None
        }
        _ => None,
    }
}

/// Like `next_run_on`, but reads the offset again at the chosen slot, so a slot past a
/// daylight-saving change still lands on its wall-clock time. Bots keep `next_run`.
pub(crate) fn next_run_zoned(kind: &str, interval_minutes: Option<i64>, time_of_day: Option<&str>, days: &[i64], after: i64, offset_at: impl Fn(i64) -> i64) -> Option<i64> {
    let offset = offset_at(after);
    let first = next_run_on(kind, interval_minutes, time_of_day, days, after, offset)?;
    if kind == "interval" {
        return Some(first);
    }
    let adjusted = first + offset - offset_at(first);
    Some(if adjusted > after { adjusted } else { first })
}

pub(crate) fn heartbeat_after(minutes: i64, now: i64) -> Option<i64> {
    (minutes > 0).then(|| now + minutes * MINUTE)
}

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Schedule> {
    Ok(Schedule {
        id: r.get(0)?,
        bot_id: r.get(1)?,
        title: r.get(2)?,
        prompt: r.get(3)?,
        kind: r.get(4)?,
        interval_minutes: r.get(5)?,
        time_of_day: r.get(6)?,
        next_run_at: r.get(7)?,
        last_run_at: r.get(8)?,
        enabled: r.get(9)?,
        created_by: r.get(10)?,
    })
}
const COLUMNS: &str = "id,bot_id,title,prompt,kind,interval_minutes,time_of_day,next_run_at,last_run_at,enabled,created_by";

pub(crate) fn list(store: &Store, bot_id: &str) -> Result<Vec<Schedule>> {
    let mut statement = store.db.prepare(&format!("SELECT {COLUMNS} FROM bot_schedules WHERE bot_id=?1 ORDER BY created_at")).map_err(|e| e.to_string())?;
    let rows = statement.query_map([bot_id], row).map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())
}

fn get(store: &Store, id: &str) -> Result<Schedule> {
    store
        .db
        .query_row(&format!("SELECT {COLUMNS} FROM bot_schedules WHERE id=?1"), [id], row)
        .optional()
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "This schedule no longer exists.".into())
}

pub(crate) fn create(store: &Store, bot_id: &str, input: &ScheduleInput, created_by: &str, now: i64) -> Result<Schedule> {
    super::get(store, bot_id)?;
    let title = input.title.trim().chars().take(120).collect::<String>();
    let prompt = input.prompt.trim().chars().take(8000).collect::<String>();
    if prompt.is_empty() {
        return Err("A schedule needs a prompt: what should the bot do?".into());
    }
    let count: i64 = store.db.query_row("SELECT COUNT(*) FROM bot_schedules WHERE bot_id=?1", [bot_id], |r| r.get(0)).map_err(|e| e.to_string())?;
    if count >= 50 {
        return Err("A bot can have up to 50 schedules.".into());
    }
    let next = match input.kind.as_str() {
        "once" => input.run_at.filter(|at| *at > now - MINUTE && *at < now + 366 * DAY),
        kind @ ("interval" | "daily" | "weekdays") => next_run(kind, input.interval_minutes, input.time_of_day.as_deref(), now, local_offset_ms(now)),
        _ => return Err("Choose once, every N minutes, daily, or weekdays.".into()),
    }
    .ok_or("Check the schedule's time: intervals are 5 minutes to a week, times are HH:MM, one-off runs are within a year.")?;
    let id = crate::storage::id();
    store
        .db
        .execute(
            "INSERT INTO bot_schedules(id,bot_id,title,prompt,kind,interval_minutes,time_of_day,next_run_at,enabled,created_by,created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,1,?9,?10)",
            params![id, bot_id, if title.is_empty() { prompt.chars().take(60).collect::<String>() } else { title }, prompt, input.kind, input.interval_minutes, input.time_of_day, next, created_by, now],
        )
        .map_err(|e| e.to_string())?;
    notify();
    let schedule = get(store, &id)?;
    super::log(store, bot_id, "schedule", &format!("Scheduled: {}", schedule.title), json!({"scheduleId": id, "by": created_by}))?;
    Ok(schedule)
}

pub(crate) fn set_enabled(store: &Store, bot_id: &str, id: &str, enabled: bool, now: i64) -> Result<Schedule> {
    let schedule = get(store, id)?;
    if schedule.bot_id != bot_id {
        return Err("This schedule no longer exists.".into());
    }
    let next = if enabled && schedule.kind != "once" {
        next_run(&schedule.kind, schedule.interval_minutes, schedule.time_of_day.as_deref(), now, local_offset_ms(now))
    } else {
        schedule.next_run_at
    };
    let updated = store.db.query_row(
        &format!("UPDATE bot_schedules SET enabled=?3,next_run_at=?4 WHERE id=?1 AND bot_id=?2 RETURNING {COLUMNS}"),
        params![id, bot_id, enabled, next],
        row,
    ).optional().map_err(|e| e.to_string())?.ok_or_else(|| "This schedule no longer exists.".to_string())?;
    notify();
    Ok(updated)
}

pub(crate) fn delete(store: &Store, bot_id: &str, id: &str) -> Result<()> {
    let removed = store.db.execute("DELETE FROM bot_schedules WHERE id=?1 AND bot_id=?2", params![id, bot_id]).map_err(|e| e.to_string())?;
    if removed == 0 {
        return Err("That schedule was already removed.".into());
    }
    notify();
    super::log(store, bot_id, "schedule", "Removed a schedule", json!({"scheduleId": id}))
}

/// The first page of due schedules and all due check-ins, for unpaused bots.
pub(crate) fn due(store: &Store, now: i64) -> Result<(Vec<Schedule>, Vec<Bot>)> {
    let schedules = due_schedules(store, now, (i64::MIN, ""), SCHEDULE_BATCH_SIZE)?;
    let bots = super::list(store)?.into_iter().filter(|bot| !bot.paused && bot.heartbeat_minutes > 0 && bot.next_heartbeat_at.is_some_and(|at| at <= now)).collect();
    Ok((schedules, bots))
}

fn due_schedules(store: &Store, now: i64, after: (i64, &str), limit: i64) -> Result<Vec<Schedule>> {
    let mut statement = store
        .db
        .prepare(&format!(
            "SELECT {COLUMNS} FROM bot_schedules
             WHERE enabled=1 AND next_run_at<=?1 AND (next_run_at,id)>(?2,?3)
               AND bot_id IN (SELECT id FROM bots WHERE paused=0)
             ORDER BY next_run_at,id LIMIT ?4"
        ))
        .map_err(|e| e.to_string())?;
    let rows = statement.query_map(params![now, after.0, after.1, limit], row).map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())
}

/// Moves a schedule past this run: one-off schedules finish, recurring ones skip missed slots.
#[cfg(test)]
pub(crate) fn advance(store: &Store, schedule: &Schedule, now: i64) -> Result<()> {
    advance_returning_next(store, schedule, now).map(|_| ())
}

fn advance_returning_next(store: &Store, schedule: &Schedule, now: i64) -> Result<Option<i64>> {
    let next = if schedule.kind == "once" { None } else { next_run(&schedule.kind, schedule.interval_minutes, schedule.time_of_day.as_deref(), now, local_offset_ms(now)) };
    let changed = store
        .db
        .execute(
            "UPDATE bot_schedules SET last_run_at=?3,next_run_at=?4,enabled=CASE WHEN ?5 THEN 0 ELSE enabled END
             WHERE id=?1 AND bot_id=?2 AND enabled=1 AND next_run_at=?6 AND next_run_at<=?3
               AND EXISTS (SELECT 1 FROM bots WHERE id=bot_schedules.bot_id AND paused=0)",
            params![schedule.id, schedule.bot_id, now, next, schedule.kind == "once", schedule.next_run_at],
        )
        .map_err(|e| e.to_string())?;
    if changed == 0 {
        return Err("This bot schedule is no longer due.".into());
    }
    Ok(next)
}

/// Restores a claimed bot schedule to its pre-claim state when admission was refused (e.g. shutdown),
/// only if the row was not modified externally since claim.
fn restore_unstarted(
    store: &Store,
    before: &Schedule,
    claimed_last_run_at: i64,
    claimed_next_run_at: Option<i64>,
) -> Result<bool> {
    let claimed_enabled = before.kind != "once";
    let changed = store
        .db
        .execute(
            "UPDATE bot_schedules
             SET last_run_at=?2, next_run_at=?3, enabled=?4
             WHERE id=?1 AND last_run_at IS ?5 AND next_run_at IS ?6 AND enabled=?7",
            params![
                before.id,
                before.last_run_at,
                before.next_run_at,
                before.enabled,
                claimed_last_run_at,
                claimed_next_run_at,
                claimed_enabled,
            ],
        )
        .map_err(|e| e.to_string())?;
    Ok(changed > 0)
}

fn advance_heartbeat(store: &Store, bot: &Bot, now: i64) -> Result<Option<i64>> {
    let next = heartbeat_after(bot.heartbeat_minutes, now);
    let changed = store.db.execute(
        "UPDATE bots SET next_heartbeat_at=?2
         WHERE id=?1 AND paused=0 AND heartbeat_minutes=?3 AND next_heartbeat_at=?4 AND next_heartbeat_at<=?5",
        params![bot.id, next, bot.heartbeat_minutes, bot.next_heartbeat_at, now],
    ).map_err(|e| e.to_string())?;
    if changed == 0 {
        return Err("This bot heartbeat is no longer due.".into());
    }
    Ok(next)
}

/// Restores a claimed bot heartbeat to its pre-claim `next_heartbeat_at` when admission was refused,
/// only if the row was not modified externally since claim.
fn restore_unstarted_heartbeat(
    store: &Store,
    bot: &Bot,
    claimed_next_heartbeat_at: Option<i64>,
) -> Result<bool> {
    let changed = store
        .db
        .execute(
            "UPDATE bots SET next_heartbeat_at=?2 WHERE id=?1 AND next_heartbeat_at IS ?3",
            params![bot.id, bot.next_heartbeat_at, claimed_next_heartbeat_at],
        )
        .map_err(|e| e.to_string())?;
    Ok(changed > 0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RunOutcome {
    /// Started, durably queued, or failed for a real non-deferral error.
    Settled,
    /// Refused before starting/queueing due to shutdown, an update or console ownership; restore claim.
    Deferred,
}

pub(super) fn is_deferred_error(error: &str) -> bool {
    crate::deferred_run_error(error)
}

pub(crate) const HEARTBEAT_PROMPT: &str = "Check-in: review your standing goals and what you remember. Use read-only steps only (reading files, pages or connected data); do not send messages, change data or spend money without asking. If something needs the user's attention or a decision, say so briefly and propose the next step.";

/// Earliest upcoming run timestamp (ms) across enabled bot schedules and enabled bot heartbeats
/// for unpaused bots, or `None` when nothing is armed.
pub(crate) fn next_due_at(store: &Store) -> Result<Option<i64>> {
    store
        .db
        .query_row(
            "SELECT MIN(at) FROM (
                SELECT MIN(next_run_at) AS at FROM bot_schedules WHERE enabled=1 AND next_run_at IS NOT NULL AND bot_id IN (SELECT id FROM bots WHERE paused=0)
                UNION ALL
                SELECT MIN(next_heartbeat_at) AS at FROM bots WHERE paused=0 AND heartbeat_minutes>0 AND next_heartbeat_at IS NOT NULL
            )",
            [],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())
}

/// How long the loop may sleep after a tick. An unadvanced overdue row (`at <= now`) backs off
/// rather than spinning at 0 ms; a future run wakes when it comes due (capped at `MAX_WAIT`).
fn tick_wait(next: Option<i64>, now: i64) -> Option<std::time::Duration> {
    let at = next?;
    if at <= now {
        Some(RETRY_WAIT)
    } else {
        Some(std::time::Duration::from_millis(at.abs_diff(now)).min(MAX_WAIT))
    }
}

fn wait_for_next(next: Result<Option<i64>>, now: i64) -> Option<std::time::Duration> {
    match next {
        Ok(next) => tick_wait(next, now),
        // A failed read may have hidden an armed schedule or heartbeat. Retry on the backoff cadence.
        Err(_) => Some(RETRY_WAIT),
    }
}

async fn run_tick<FS, FH>(
    store: &std::sync::Mutex<Store>,
    shutdown: &std::sync::atomic::AtomicU8,
    claim_cleanup: &crate::schedules::ClaimCleanup,
    now: i64,
    mut run_schedule: impl FnMut(Schedule) -> FS,
    mut run_heartbeat: impl FnMut(Bot) -> FH,
    mut emit_changed: impl FnMut(),
) -> bool
where
    FS: std::future::Future<Output = RunOutcome>,
    FH: std::future::Future<Output = RunOutcome>,
{
    if shutdown.load(std::sync::atomic::Ordering::SeqCst) != 0 {
        return false;
    }
    let (mut page, bots) = {
        let Ok(store) = store.lock() else { return false };
        if shutdown.load(std::sync::atomic::Ordering::SeqCst) != 0 {
            return false;
        }
        let Ok(due) = due(&store, now) else { return false };
        due
    };
    let mut any_claimed = false;
    let mut remaining = SCHEDULE_BATCH_SIZE;
    let mut deferred_bots = HashSet::new();
    'pages: loop {
        // A deferred claim is restored at its original time. A stable cursor skips it even
        // when multiple rows share that time.
        let next_page = page.last().filter(|_| page.len() as i64 == remaining)
            .and_then(|last| Some((last.next_run_at?, last.id.clone())));
        for schedule in page {
            if shutdown.load(std::sync::atomic::Ordering::SeqCst) != 0 {
                break 'pages;
            }
            if deferred_bots.contains(&schedule.bot_id) {
                continue;
            }
            let _claim_cleanup = claim_cleanup.enter().await;
            if crate::app_updates::installing() {
                break 'pages;
            }
            let claimed_next = {
                let Ok(store) = store.lock() else { break 'pages };
                if shutdown.load(std::sync::atomic::Ordering::SeqCst) != 0 {
                    break 'pages;
                }
                match advance_returning_next(&store, &schedule, now) {
                    Ok(next) => next,
                    Err(_) => continue,
                }
            };
            match run_schedule(schedule.clone()).await {
                RunOutcome::Settled => {
                    any_claimed = true;
                    remaining -= 1;
                }
                RunOutcome::Deferred => {
                    if let Ok(store) = store.lock() {
                        let _ = restore_unstarted(&store, &schedule, now, claimed_next);
                    }
                    // Automatic runs for one bot all use the same scheduled thread.
                    deferred_bots.insert(schedule.bot_id);
                }
            }
        }
        if remaining == 0 || shutdown.load(std::sync::atomic::Ordering::SeqCst) != 0 {
            break;
        }
        let Some((at, id)) = next_page else { break };
        page = {
            let Ok(store) = store.lock() else { break };
            let Ok(page) = due_schedules(&store, now, (at, &id), remaining) else { break };
            page
        };
    }
    for bot in bots {
        if shutdown.load(std::sync::atomic::Ordering::SeqCst) != 0 {
            break;
        }
        let _claim_cleanup = claim_cleanup.enter().await;
        if crate::app_updates::installing() {
            break;
        }
        let claimed_next = {
            let Ok(store) = store.lock() else { break };
            if shutdown.load(std::sync::atomic::Ordering::SeqCst) != 0 {
                break;
            }
            match advance_heartbeat(&store, &bot, now) {
                Ok(next) => next,
                Err(_) => continue,
            }
        };
        match run_heartbeat(bot.clone()).await {
            RunOutcome::Settled => any_claimed = true,
            RunOutcome::Deferred => {
                if let Ok(store) = store.lock() {
                    let _ = restore_unstarted_heartbeat(&store, &bot, claimed_next);
                }
                if shutdown.load(std::sync::atomic::Ordering::SeqCst) != 0 {
                    break;
                }
            }
        }
    }
    if any_claimed {
        emit_changed();
    }
    any_claimed
}

async fn run_loop<FS, FH>(
    store: &std::sync::Mutex<Store>,
    shutdown: &std::sync::atomic::AtomicU8,
    claim_cleanup: &crate::schedules::ClaimCleanup,
    wake: &tokio::sync::Notify,
    mut run_schedule: impl FnMut(Schedule) -> FS,
    mut run_heartbeat: impl FnMut(Bot) -> FH,
    mut emit_changed: impl FnMut(),
) where
    FS: std::future::Future<Output = RunOutcome>,
    FH: std::future::Future<Output = RunOutcome>,
{
    loop {
        if shutdown.load(std::sync::atomic::Ordering::SeqCst) != 0 {
            break;
        }
        run_tick(store, shutdown, claim_cleanup, crate::storage::now(), &mut run_schedule, &mut run_heartbeat, &mut emit_changed).await;
        if shutdown.load(std::sync::atomic::Ordering::SeqCst) != 0 {
            break;
        }
        // Register the waiter before reading SQLite so a concurrent mutation cannot lose a wake.
        let notified = wake.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        let wait = {
            let Ok(store) = store.lock() else { break };
            wait_for_next(next_due_at(&store), crate::storage::now())
        };
        if shutdown.load(std::sync::atomic::Ordering::SeqCst) != 0 {
            break;
        }
        match wait {
            None => notified.await,
            Some(wait) => {
                tokio::select! {
                    _ = tokio::time::sleep(wait) => {}
                    _ = notified => {}
                }
            }
        }
    }
}

/// Scheduler loop: Notify-driven with zero idle wakeups; runs due schedules and check-ins as bot
/// turns and emits `bots-changed` only when work actually fired.
pub(crate) fn start(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        run_loop(
            &state.store,
            &state.shutdown,
            crate::schedules::claim_cleanup(),
            &BOT_SCHEDULE_WAKE,
            |schedule| {
                let app = app.clone();
                async move {
                    let state = app.state::<AppState>();
                    if state.shutdown.load(std::sync::atomic::Ordering::SeqCst) != 0 {
                        return RunOutcome::Deferred;
                    }
                    let label = format!("Scheduled: {}", schedule.title);
                    match gateway::run_scheduled(&app, &schedule.bot_id, &label, &schedule.prompt).await {
                        Ok(()) => RunOutcome::Settled,
                        Err(error) if is_deferred_error(&error) => RunOutcome::Deferred,
                        Err(error) => {
                            super::note(&app, &schedule.bot_id, "error", &format!("{label} could not start: {error}"), json!({"scheduleId": schedule.id}));
                            RunOutcome::Settled
                        }
                    }
                }
            },
            |bot| {
                let app = app.clone();
                async move {
                    let state = app.state::<AppState>();
                    if state.shutdown.load(std::sync::atomic::Ordering::SeqCst) != 0 {
                        return RunOutcome::Deferred;
                    }
                    match gateway::run_scheduled(&app, &bot.id, "Check-in", HEARTBEAT_PROMPT).await {
                        Ok(()) => RunOutcome::Settled,
                        Err(error) if is_deferred_error(&error) => RunOutcome::Deferred,
                        Err(_) => RunOutcome::Settled,
                    }
                }
            },
            || {
                let _ = app.emit("bots-changed", ());
            },
        )
        .await;
    });
}

#[tauri::command]
pub async fn bot_schedule_create(app: tauri::AppHandle, state: State<'_, AppState>, bot_id: String, input: ScheduleInput) -> Result<Schedule> {
    let schedule = create(&*state.store.lock().map_err(|e| e.to_string())?, &bot_id, &input, "user", crate::storage::now())?;
    let _ = app.emit("bots-changed", ());
    Ok(schedule)
}

#[tauri::command]
pub async fn bot_schedule_set_enabled(app: tauri::AppHandle, state: State<'_, AppState>, bot_id: Option<String>, schedule_id: String, enabled: bool) -> Result<Schedule> {
    let schedule = {
        let store = state.store.lock().map_err(|e| e.to_string())?;
        // Desktop callers that only hold a schedule ID use its stored owner.
        let bot_id = match bot_id {
            Some(bot_id) => bot_id,
            None => get(&store, &schedule_id)?.bot_id,
        };
        set_enabled(&store, &bot_id, &schedule_id, enabled, crate::storage::now())?
    };
    let _ = app.emit("bots-changed", ());
    Ok(schedule)
}

#[tauri::command]
pub async fn bot_schedule_delete(app: tauri::AppHandle, state: State<'_, AppState>, bot_id: String, schedule_id: String) -> Result<()> {
    delete(&*state.store.lock().map_err(|e| e.to_string())?, &bot_id, &schedule_id)?;
    let _ = app.emit("bots-changed", ());
    Ok(())
}

#[tauri::command]
pub async fn bot_run_schedule_now(app: tauri::AppHandle, state: State<'_, AppState>, schedule_id: String) -> Result<()> {
    let schedule = get(&*state.store.lock().map_err(|e| e.to_string())?, &schedule_id)?;
    gateway::run_scheduled(&app, &schedule.bot_id, &format!("Run now: {}", schedule.title), &schedule.prompt).await
}

#[cfg(test)]
#[path = "schedule_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "schedules_loop_tests.rs"]
mod schedules_loop_tests;

#[cfg(test)]
mod ownership_tests {
    use super::*;

    #[test]
    fn schedule_updates_require_the_owning_bot() {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let root = std::env::temp_dir().join(format!("pandacode-schedule-{}", crate::storage::id()));
        std::fs::create_dir_all(&root).unwrap();
        let bot = |name: &str| {
            super::super::create(&store, &super::super::BotInput {
                name: name.into(),
                provider: "claude".into(),
                model: "default".into(),
                mode: "ask".into(),
                ..Default::default()
            }, &root).unwrap()
        };
        let owner = bot("Owner");
        let other = bot("Other");
        std::fs::remove_dir_all(root).unwrap();
        let input = ScheduleInput {
            prompt: "Check the inbox".into(),
            kind: "interval".into(),
            interval_minutes: Some(10),
            ..Default::default()
        };
        let schedule = create(&store, &owner.id, &input, "user", 0).unwrap();

        assert!(set_enabled(&store, &other.id, &schedule.id, false, MINUTE).is_err());
        assert!(set_enabled(&store, &other.id, &schedule.id, true, MINUTE).is_err());
        let mut mismatched = schedule.clone();
        mismatched.bot_id = other.id;
        assert!(advance(&store, &mismatched, MINUTE).is_err());
        assert_eq!(get(&store, &schedule.id).unwrap(), schedule);

        let disabled = set_enabled(&store, &owner.id, &schedule.id, false, MINUTE).unwrap();
        assert!(!disabled.enabled);
        assert_eq!(disabled.next_run_at, schedule.next_run_at);
    }
}
