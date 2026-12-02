//! The clock loop and delivery: due schedules are advanced under the store lock, then
//! their message is queued behind a busy thread or sent as a turn through `send_prompt`.

use super::{advance, changed, due, message, note_outcome, record_run, trigger, ScheduleRun, TaskSchedule, TICK_SECONDS};
use crate::{message_queue, storage::Store, AppState, Result};
use serde_json::json;
use std::collections::HashSet;
use tauri::{Emitter, Manager};

/// What a schedule's pinned agent (#496) means for this fire: nothing, a switch of the thread's
/// harness and model before its message starts, or a skip because this thread's turns are not
/// this computer's to run.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum AgentPlan {
    Keep,
    Switch { provider: String, model: String },
    Skip(&'static str),
}

pub(crate) const AGENT_TEAM_SKIP: &str = "Skipped: this schedule picks an agent, and its thread leads a team, whose turns run on the team's own lead. Clear the schedule's agent to send to the team.";
pub(crate) const AGENT_REMOTE_SKIP: &str = "Skipped: this schedule picks an agent, and its thread runs on another computer, which has its own agents. Clear the schedule's agent to send there.";
pub(crate) const AGENT_CLOUD_SKIP: &str = "Skipped: this schedule picks an agent, and its thread runs on a cloud machine, which has its own agents. Clear the schedule's agent to send there.";
/// A pinned schedule that fires while its thread is busy queues as a schedule without a pin does;
/// the queue delivers on the thread's current agent, so say so rather than pretend.
pub(crate) const AGENT_QUEUED: &str = "Queued behind the running turn; it runs on the thread's current agent, and the schedule's agent applies from its next run";

/// The switch a schedule asks for, refused on a thread another computer or a team owns.
pub(super) fn agent_plan(schedule: &TaskSchedule, target: crate::SendTarget, cloud: bool) -> AgentPlan {
    let (Some(provider), Some(model)) = (schedule.agent_provider.as_deref(), schedule.agent_model.as_deref()) else {
        return AgentPlan::Keep;
    };
    match target {
        crate::SendTarget::Local if !cloud => AgentPlan::Switch { provider: provider.to_owned(), model: model.to_owned() },
        crate::SendTarget::Local => AgentPlan::Skip(AGENT_CLOUD_SKIP),
        crate::SendTarget::Team => AgentPlan::Skip(AGENT_TEAM_SKIP),
        crate::SendTarget::Mirror => AgentPlan::Skip(AGENT_REMOTE_SKIP),
    }
}

fn started(agent: Option<&str>) -> (&'static str, String) {
    ("started", agent.map(|agent| format!("Started a turn on {agent}")).unwrap_or_else(|| "Started a turn".to_owned()))
}

/// A team thread is busy while its architect or any worker is running.
fn team_busy(store: &Store, session_id: &str) -> Result<bool> {
    Ok(crate::architect::load(store, session_id)?.is_some_and(|team| matches!(team.status.as_str(), "running" | "waiting") || team.workers.iter().any(|worker| worker.status == "running")))
}

/// An open harness console with no agent run: nothing can send to it, the window's queue
/// included, so its schedules wait (still due, not advanced) until the console closes.
pub(super) fn console_only(state: &AppState, session_id: &str) -> bool {
    let running = crate::run_requests::lock_agents(&state.agents).map(|agents| agents.contains_key(session_id)).unwrap_or(true);
    !running && crate::terminal::harness_running(&state.terminals, session_id).unwrap_or(false)
}

/// Advances the due schedules whose thread is not `held`; they are the runs to deliver.
pub(super) fn take_due(store: &Store, now: i64, held: &HashSet<String>) -> Result<Vec<TaskSchedule>> {
    Ok(due(store, now)?.iter().filter(|schedule| !held.contains(&schedule.session_id)).filter_map(|schedule| advance(store, schedule, now, false).ok()).collect())
}

/// Sends an advanced schedule's message: queued behind a running turn or team, or started as a turn.
pub(crate) async fn deliver(app: &tauri::AppHandle, schedule: &TaskSchedule, manual: bool) -> Result<ScheduleRun> {
    let state = app.state::<AppState>();
    let now = crate::storage::now();
    // Read before the store lock: the remote state is never locked while the store is.
    // (A manual run was checked by whoever ran it.)
    let remote_full_access = manual || crate::remote::full_access_for_remote_tasks(app);
    let (team, plan) = {
        let store = crate::run_requests::lock_store(&state.store)?;
        let session = store.session(&schedule.session_id).map_err(|_| String::from("The thread was deleted."))?;
        if session.archived {
            let run = record_run(&store, schedule, now, "skipped", "Thread is archived", manual)?;
            drop(store);
            changed(app, Some(&schedule.session_id));
            return Ok(run);
        }
        // Saved from a remote device: its team gate holds when it fires too, not only at save.
        if let Some(reason) = super::remote_team_gate(&store, schedule, remote_full_access)? {
            let run = record_run(&store, schedule, now, "skipped", reason, manual)?;
            drop(store);
            changed(app, Some(&schedule.session_id));
            return Ok(run);
        }
        // A schedule pinned to an agent cannot switch a thread a team, another computer or a
        // cloud machine runs: those own their harness, so say why instead of sending anyway.
        let plan = agent_plan(schedule, crate::send_target(&store, &schedule.session_id)?, crate::cloud_agents::transport::is_cloud(&schedule.session_id));
        if let AgentPlan::Skip(reason) = plan {
            let run = record_run(&store, schedule, now, "skipped", reason, manual)?;
            drop(store);
            changed(app, Some(&schedule.session_id));
            return Ok(run);
        }
        (team_busy(&store, &schedule.session_id)?, plan)
    };
    let text = message(schedule, manual, now);
    let busy = team || crate::run_requests::lock_agents(&state.agents).map_err(|e| e.to_string())?.contains_key(&schedule.session_id);
    // A busy thread keeps its current harness: the running turn owns it until it ends, so the
    // queued message cannot be switched (the detail says so).
    let mut agent: Option<String> = None;
    if let (AgentPlan::Switch { provider, model }, false) = (&plan, busy) {
        match state.store.lock().map_err(|e| e.to_string())?.configure(&schedule.session_id, provider, model, None) {
            Ok(_) => {
                // The old harness's usage limit does not apply to the new one, and a set
                // limit keeps the queue from draining.
                state.store.lock().map_err(|e| e.to_string())?.clear_usage_limit(&schedule.session_id)?;
                agent = Some(format!("{provider} · {model}"));
            }
            Err(error) => {
                let detail = format!("Skipped: could not switch this thread to {provider} · {model}: {error}");
                let store = state.store.lock().map_err(|e| e.to_string())?;
                let run = record_run(&store, schedule, now, "skipped", &detail, manual)?;
                drop(store);
                changed(app, Some(&schedule.session_id));
                return Ok(run);
            }
        }
    }
    let result = if busy {
        let queued = message_queue::add(&*state.store.lock().map_err(|e| e.to_string())?, &schedule.session_id, &text, &json!([]));
        if queued.is_ok() {
            let _ = app.emit("queue-changed", json!({"sessionId": schedule.session_id}));
        }
        queued.map(|_| ("queued", if matches!(plan, AgentPlan::Switch { .. }) { AGENT_QUEUED.to_owned() } else { "Queued behind the running turn".to_owned() }))
    } else {
        crate::send_prompt(app.clone(), state.clone(), schedule.session_id.clone(), text, None).await.map(|_| started(agent.as_deref()))
    };
    let run = {
        let store = state.store.lock().map_err(|e| e.to_string())?;
        match result {
            Ok((outcome, detail)) => {
                note_outcome(&store, schedule, None)?;
                record_run(&store, schedule, now, outcome, &detail, manual)?
            }
            Err(error) => {
                let detail = note_outcome(&store, schedule, Some(&error))?;
                record_run(&store, schedule, now, "failed", &detail, manual)?
            }
        }
    };
    changed(app, Some(&schedule.session_id));
    Ok(run)
}

pub(super) async fn tick(app: &tauri::AppHandle) {
    let now = crate::storage::now();
    let state = app.state::<AppState>();
    // Read the due threads first: the agents map is never locked while the store is.
    let threads: Vec<String> = match state.store.lock() {
        Ok(store) => due(&store, now).unwrap_or_default().into_iter().map(|schedule| schedule.session_id).collect(),
        Err(_) => return,
    };
    if threads.is_empty() {
        return;
    }
    let held: HashSet<String> = threads.into_iter().filter(|id| console_only(&state, id)).collect();
    let fired = match state.store.lock() {
        Ok(store) => take_due(&store, now, &held).unwrap_or_default(),
        Err(_) => return,
    };
    for schedule in fired {
        if let Err(error) = deliver(app, &schedule, false).await {
            eprintln!("Schedule {} could not run: {error}", schedule.id);
        }
    }
}

/// Scheduler loop: one tick at startup (overdue runs fire once), then every 15 seconds.
pub(crate) fn start(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(TICK_SECONDS));
        loop {
            interval.tick().await;
            tick(&app).await;
        }
    });
}

/// Called when any thread's run ends (local or mirror): marks the `after` schedules watching it due.
pub(crate) fn run_finished(app: &tauri::AppHandle, session_id: &str, successful: bool) {
    let marked = {
        let state = app.state::<AppState>();
        let Ok(store) = state.store.lock() else { return };
        trigger(&store, session_id, successful, crate::storage::now()).unwrap_or_default()
    };
    if marked > 0 {
        changed(app, None);
        let app = app.clone();
        tauri::async_runtime::spawn(async move { tick(&app).await });
    }
}
