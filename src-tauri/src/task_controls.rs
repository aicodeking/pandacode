//! Task-scoped native command workflows. Remote IDs and checkouts come from saved tasks.
use super::*;
use crate::goal_state::{GoalRequest, GoalState};
use rusqlite::OptionalExtension;
use serde_json::{json, Value};
use tokio::sync::oneshot;

pub(super) struct GoalLaunch {
    pub request: GoalRequest,
    pub reply: oneshot::Sender<Result<Option<GoalState>>>,
}

fn context(state: &AppState, sid: &str) -> Result<(Session, PathBuf)> {
    let store = state.store.lock().map_err(|e| e.to_string())?;
    let task = store.session(sid)?;
    if task.provider != "codex" {
        return Err("Use the Codex harness for this command.".into());
    }
    let cwd = store.workspace_root(&task.project_id, Some(sid))?;
    Ok((task, cwd))
}

async fn live_request(state: &AppState, sid: &str, method: &str, params: Value) -> Result<Value> {
    let (task, _) = context(state, sid)?;
    task.resume_id
        .ok_or("The agent has not opened its Codex task yet.")?;
    let (tx, rx) = oneshot::channel();
    state
        .agents
        .lock()
        .map_err(|e| e.to_string())?
        .get(sid)
        .ok_or("This task has no running Codex process.")?
        .input
        .send(RunInput::CodexRequest {
            method: method.into(),
            params,
            reply: tx,
        })
        .map_err(|_| "The agent is stopping. Try again after it finishes.".to_string())?;
    tokio::time::timeout(std::time::Duration::from_secs(35), rx)
        .await
        .map_err(|_| "Codex did not acknowledge the command in time.".to_string())?
        .map_err(|_| "The Codex process stopped.".to_string())?
}

async fn live_goal(
    input: UnboundedSender<RunInput>,
    request: GoalRequest,
) -> Result<Option<GoalState>> {
    let (tx, rx) = oneshot::channel();
    input
        .send(RunInput::Goal { request, reply: tx })
        .map_err(|_| "The agent is stopping.".to_string())?;
    tokio::time::timeout(std::time::Duration::from_secs(35), rx)
        .await
        .map_err(|_| "Codex did not acknowledge the goal in time.".to_string())?
        .map_err(|_| "The agent stopped.".to_string())?
}

/// The running agent's input for a goal request, checked under the agents lock: a web tab's
/// (`attended: false`) or an unflagged change never reaches a run with computer tools; only the
/// window's (`attended: true`) does. Get always passes.
fn running_goal_input(
    state: &AppState,
    session_id: &str,
    request: &GoalRequest,
    attended: Option<bool>,
) -> Result<Option<UnboundedSender<RunInput>>> {
    let agents = crate::run_requests::lock_agents(&state.agents).map_err(|e| e.to_string())?;
    let Some(agent) = agents.get(session_id) else { return Ok(None) };
    if !matches!(request, GoalRequest::Get) {
        crate::message_queue::refuse_unattended_into_computer_run(
            session_id,
            crate::turn_origin::goal_origin(attended),
        )?;
    }
    Ok(Some(agent.input.clone()))
}

#[tauri::command]
pub(super) async fn task_goal(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    session_id: String,
    request: GoalRequest,
    attended: Option<bool>,
) -> Result<Option<GoalState>> {
    if !matches!(request, GoalRequest::Get) {
        let store = state.store.lock().map_err(|e| e.to_string())?;
        if crate::architect::load(&store, &session_id)?.is_some()
            || crate::architect::parent_of(&store, &session_id)?.is_some()
        {
            return Err(
                "Native goals cannot run inside an architect team. Use the team controls.".into(),
            );
        }
    }
    let (task, cwd) = context(&state, &session_id)?;
    if let GoalRequest::Set {
        objective,
        token_budget,
    } = &request
    {
        if objective.trim().is_empty()
            || objective.len() > 32 * 1024
            || token_budget.is_some_and(|n| n == 0 || n > 9_007_199_254_740_991)
        {
            return Err("Enter a goal under 32 KiB and an optional positive token budget.".into());
        }
    }
    if let Some(input) = running_goal_input(&state, &session_id, &request, attended)? {
        return live_goal(input, request).await;
    }
    if matches!(request, GoalRequest::Get) {
        let Some(remote) = task.resume_id.as_deref() else {
            return Ok(None);
        };
        let goal = command_operations::read_goal(&cwd, remote).await?;
        // An agent may have started or the selected harness may have changed
        // while the independent metadata process was reading its snapshot.
        let running = {
            let agents = crate::run_requests::lock_agents(&state.agents).map_err(|error| error.to_string())?;
            let store = state.store.lock().map_err(|error| error.to_string())?;
            let current = store.session(&session_id)?;
            if current.provider != "codex" || current.resume_id.as_deref() != Some(remote) {
                return Err(
                    "This task changed while its goal was being refreshed. Open the goal again."
                        .into(),
                );
            }
            if let Some(agent) = agents.get(&session_id) {
                Some(agent.input.clone())
            } else {
                store.record_goal(&session_id, goal.as_ref())?;
                let mut refreshed = event(&session_id, "goal", "");
                refreshed.data = serde_json::to_value(&goal).ok();
                let _ = app.emit("agent-event", refreshed);
                None
            }
        };
        return if let Some(input) = running {
            live_goal(input, GoalRequest::Get).await
        } else {
            Ok(goal)
        };
    }
    if !matches!(request, GoalRequest::Set { .. }) && task.resume_id.is_none() {
        return Err("This task has no native Codex conversation yet.".into());
    }
    let text = match &request {
        GoalRequest::Set { objective, .. } => objective.clone(),
        _ => "Goal control".into(),
    };
    let origin = crate::turn_origin::goal_request_origin(&session_id, &request, attended);
    let (tx, rx) = oneshot::channel();
    launch_operation(
        app,
        state,
        session_id,
        text,
        GoalLaunch { request, reply: tx },
        origin,
    )
    .await?;
    tokio::time::timeout(std::time::Duration::from_secs(45), rx)
        .await
        .map_err(|_| {
            "Codex is taking longer to open this goal. Its status will update in the task."
                .to_string()
        })?
        .map_err(|_| "The agent stopped before acknowledging the goal.".to_string())?
}

#[tauri::command]
pub(super) async fn codex_command(
    state: State<'_, AppState>,
    session_id: String,
    request: command_operations::Request,
    attended: Option<bool>,
) -> Result<Value> {
    crate::tab_scoped(attended, async {
        let (_, cwd) = context(&state, &session_id)?;
        if matches!(request, command_operations::Request::Logout)
            && !crate::run_requests::lock_agents(&state.agents).map_err(|e| e.to_string())?.is_empty()
        {
            return Err("Stop running tasks before signing out.".into());
        }
        command_operations::execute(&cwd, request).await
    })
    .await
}

#[tauri::command]
pub(super) async fn codex_jobs(
    state: State<'_, AppState>,
    session_id: String,
    stop_id: Option<String>,
) -> Result<Value> {
    context(&state, &session_id)?;
    if !state
        .agents
        .lock()
        .map_err(|e| e.to_string())?
        .contains_key(&session_id)
    {
        if stop_id.is_some() {
            return Err("This task has no running background commands.".into());
        }
        return Ok(
            json!({"kind":"jobs","jobs":[],"notes":["Background commands exist only while this task's agent process is running."]}),
        );
    }
    let response = live_request(
        &state,
        &session_id,
        "thread/backgroundTerminals/list",
        json!({"limit":100}),
    )
    .await?;
    let rows = response["data"]
        .as_array()
        .ok_or("Codex returned an invalid process list.")?;
    if let Some(id) = stop_id {
        if !rows
            .iter()
            .any(|row| row["processId"].as_str() == Some(&id))
        {
            return Err("That background command has already ended. Refresh the list.".into());
        }
        live_request(
            &state,
            &session_id,
            "thread/backgroundTerminals/terminate",
            json!({"processId":id}),
        )
        .await?;
        return Ok(
            json!({"kind":"result","title":"Command stopped","description":"The selected background command was stopped."}),
        );
    }
    let jobs:Vec<_>=rows.iter().take(100).filter_map(|row|Some(json!({"id":row["processId"].as_str()?,"title":row["command"].as_str().unwrap_or("Background command").chars().take(500).collect::<String>(),"status":"Running","canStop":true}))).collect();
    Ok(json!({"kind":"jobs","jobs":jobs}))
}

#[derive(serde::Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub(super) enum TaskPreference {
    Plan { enabled: bool },
    Fast { enabled: bool },
    /// A speed tier from the model's catalog; None is the standard speed.
    Speed { tier: Option<String> },
}
#[tauri::command]
pub(super) async fn set_task_preference(
    state: State<'_, AppState>,
    session_id: String,
    request: TaskPreference,
) -> Result<Session> {
    {
        let store = state.store.lock().map_err(|e| e.to_string())?;
        crate::architect::check_manual(&store, &session_id)?;
    }
    let gate = preference_gate(&session_id)?;
    let _preference = gate.lock().await;
    if state.shutdown.load(Ordering::SeqCst) != 0 {
        return Err("PandaCode is shutting down.".into());
    }
    if terminal::harness_running(&state.terminals, &session_id)? {
        return Err("Close this task's harness console before changing its settings here.".into());
    }
    if state.store.lock().map_err(|e| e.to_string())?.session(&session_id)?.provider == "claude" {
        // Claude reads fast mode at launch, so the choice applies from the next turn.
        let delta = json!({"serviceTier": claude_tier(request)?});
        let session = {
            let store = state.store.lock().map_err(|e| e.to_string())?;
            save_preference(&store, &session_id, &delta)?
        };
        crate::providers::discard_warm_agent(&session_id);
        return Ok(session);
    }
    let running = state
        .agents
        .lock()
        .map_err(|e| e.to_string())?
        .contains_key(&session_id);
    // An idle task is reserved through catalog discovery and persistence. Live
    // tasks already reject model changes and receive only the selected delta.
    let _lease = if running {
        None
    } else {
        Some(TaskLease::acquire(&state, &session_id)?)
    };
    let (task, cwd) = context(&state, &session_id)?;
    let delta = match request {
        TaskPreference::Plan { enabled } => {
            let model = command_operations::resolved_model(&cwd, &task.model).await?;
            json!({"collaborationMode":{"mode":if enabled {"plan"} else {"default"},"settings":{"model":model,"reasoning_effort":task.reasoning_effort,"developer_instructions":null}}})
        }
        TaskPreference::Fast { enabled } => {
            let tier = if enabled {
                json!(command_operations::service_tier(&cwd, &task.model, "fast").await?)
            } else {
                Value::Null
            };
            json!({"serviceTier":tier})
        }
        TaskPreference::Speed { tier } => {
            let tier = match tier {
                Some(tier) if !crate::providers::valid_service_tier(&tier) => return Err("Choose a valid speed.".into()),
                Some(tier) => json!(command_operations::service_tier(&cwd, &task.model, &tier).await?),
                None => Value::Null,
            };
            json!({"serviceTier":tier})
        }
    };
    if running {
        live_request(&state, &session_id, "thread/settings/update", delta.clone()).await?;
    }
    let store = state.store.lock().map_err(|e| e.to_string())?;
    let current = store.session(&session_id)?;
    if current.provider != task.provider
        || current.model != task.model
        || current.reasoning_effort != task.reasoning_effort
    {
        return Err("The task's model changed. Open its settings again.".into());
    }
    save_preference(&store, &session_id, &delta)
}

fn save_preference(store: &Store, sid: &str, delta: &Value) -> Result<Session> {
    let settings = merge_preference(store.session(sid)?.codex_settings, delta)?;
    store
        .db
        .prepare_cached("UPDATE sessions SET codex_settings=?2 WHERE id=?1")
        .and_then(|mut update| update.execute(rusqlite::params![sid, settings.to_string()]))
        .map_err(|e| e.to_string())?;
    store.session(sid)
}

/// Claude Code has one switch, fast mode, stored as the `fast` tier.
fn claude_tier(request: TaskPreference) -> Result<Option<String>> {
    let tier = match request {
        TaskPreference::Fast { enabled } => enabled.then(|| "fast".to_string()),
        TaskPreference::Speed { tier } => tier,
        TaskPreference::Plan { .. } => return Err("Use the Codex harness for this command.".into()),
    };
    if tier.as_deref().is_some_and(|tier| tier != "fast") {
        return Err("Claude Code offers only the standard and Fast speeds.".into());
    }
    Ok(tier)
}

// Per-task gates serialize acknowledgements and writes without blocking other
// running agents or holding a native mutex across network work. Weak entries
// disappear on the next lookup once the last operation releases its guard.
fn preference_gate(sid: &str) -> Result<Arc<tokio::sync::Mutex<()>>> {
    type Gates = Mutex<HashMap<String, std::sync::Weak<tokio::sync::Mutex<()>>>>;
    static GATES: std::sync::OnceLock<Gates> = std::sync::OnceLock::new();
    let mut gates = GATES
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .map_err(|_| "Preference controls are unavailable")?;
    gates.retain(|_, gate| gate.strong_count() > 0);
    if let Some(gate) = gates.get(sid).and_then(std::sync::Weak::upgrade) {
        return Ok(gate);
    }
    let gate = Arc::new(tokio::sync::Mutex::new(()));
    gates.insert(sid.into(), Arc::downgrade(&gate));
    Ok(gate)
}
fn merge_preference(current: Option<Value>, delta: &Value) -> Result<Value> {
    let mut settings = current.unwrap_or_else(|| json!({}));
    let target = settings
        .as_object_mut()
        .ok_or("The saved Codex settings are invalid.")?;
    let patch = delta.as_object().ok_or("Invalid Codex preference change")?;
    for (key, value) in patch {
        if !matches!(key.as_str(), "collaborationMode" | "serviceTier") {
            return Err("Unknown task preference.".into());
        }
        target.insert(key.clone(), value.clone());
    }
    Ok(settings)
}

// Reserve the task across a remote mutation without holding a mutex across await.
struct TaskLease {
    agents: Agents,
    sid: String,
    run_id: String,
}
impl TaskLease {
    fn acquire(state: &AppState, sid: &str) -> Result<Self> {
        let mut agents = crate::run_requests::lock_agents(&state.agents).map_err(|e| e.to_string())?;
        crate::agent_updates::ensure_not_installing()?;
        if state.shutdown.load(Ordering::SeqCst) != 0 {
            return Err("PandaCode is shutting down.".into());
        }
        if agents.contains_key(sid) || terminal::harness_running(&state.terminals, sid)? {
            return Err(
                "Stop this task and close its harness console before changing its conversation."
                    .into(),
            );
        }
        crate::refuse_worktree_op(sid)?;
        {
            let store = state.store.lock().map_err(|e| e.to_string())?;
            crate::architect::check_manual(&store, sid)?;
        }
        let (tx, _rx) = unbounded_channel();
        let agent = RunningAgent::new(tx, Arc::new(AtomicBool::new(false)));
        let lease = Self {
            agents: state.agents.clone(),
            sid: sid.into(),
            run_id: agent.run_id.clone(),
        };
        agents.insert(sid.into(), agent);
        Ok(lease)
    }
}
impl Drop for TaskLease {
    fn drop(&mut self) {
        if let Ok(mut agents) = crate::run_requests::lock_agents(&self.agents) {
            if agents
                .get(&self.sid)
                .is_some_and(|a| a.run_id == self.run_id)
            {
                agents.remove(&self.sid);
            }
        }
    }
}

pub(crate) fn fork_saved_task(
    store: &std::sync::Mutex<Store>,
    session_id: &str,
    message_id: i64,
    exclusive: bool,
) -> Result<Session> {
    let _mode_gate = crate::task_mode_gate::write();
    let paths = {
        let store = store.lock().map_err(|error| error.to_string())?;
        let source = store.session(session_id)?;
        store.message_content(session_id, message_id)?;
        store.workspace_paths(&source.project_id, Some(session_id))?
    };
    Store::resolve_workspace_paths(paths)?;
    let store = store.lock().map_err(|error| error.to_string())?;
    crate::conversation_fork::copy(&store, session_id, message_id, exclusive)
}

#[tauri::command]
pub(super) async fn fork_session_at_message(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    session_id: String,
    message_id: i64,
    exclusive: Option<bool>,
) -> Result<Session> {
    let store = state.store.clone();
    let task = blocking(move || {
        fork_saved_task(&store, &session_id, message_id, exclusive.unwrap_or(false))
    })
    .await?;
    let _ = app.emit("sessions-changed", ());
    Ok(task)
}

#[tauri::command]
pub(super) async fn get_message_content(
    state: State<'_, AppState>,
    session_id: String,
    message_id: i64,
) -> Result<String> {
    let store = state.store.clone();
    blocking(move || {
        let store = store.lock().map_err(|e| e.to_string())?;
        store.message_content(&session_id, message_id)
    })
    .await
}

#[tauri::command]
pub(super) async fn fork_codex_task(
    state: State<'_, AppState>,
    session_id: String,
    remote_id: Option<String>,
    attended: Option<bool>,
) -> Result<Session> {
    crate::tab_scoped(attended, fork_codex(&state, session_id, remote_id)).await
}

/// `/fork`: the task lease refuses a team worker's session, and so does this explicitly, so a
/// worker's full access can never reach a task the user then runs.
async fn fork_codex(state: &AppState, session_id: String, remote_id: Option<String>) -> Result<Session> {
    let _lease = TaskLease::acquire(state, &session_id)?;
    crate::architect::refuse_worker(&*state.store.lock().map_err(|e| e.to_string())?, &session_id)?;
    let (source, cwd) = context(state, &session_id)?;
    let adopting = remote_id.is_some();
    if !adopting {
        let store = state.store.lock().map_err(|e| e.to_string())?;
        if crate::context_recovery::pending(&store, &source)? {
            return Err(crate::context_recovery::RECOVERY_REQUIRED.into());
        }
    }
    let remote = remote_id
        .or(source.resume_id.clone())
        .ok_or("Start the conversation before forking it.")?;
    let fork = if adopting {
        command_operations::validate_conversation(&cwd, &remote).await?
    } else {
        command_operations::fork_thread(&cwd, &remote).await?
    };
    let history = if adopting {
        command_operations::conversation_messages(&cwd, &fork.id).await?
    } else {
        Vec::new()
    };
    let store = crate::task_mode_gate::write_then_lock(&state.store)?;
    if adopting {
        if let Some(existing) = existing_codex_task(&store, &fork.id)? {
            return store.session(&existing);
        }
    }
    let current = store.session(&session_id)?;
    if current.project_id != source.project_id
        || current.worktree_path != source.worktree_path
        || current.provider != source.provider
    {
        return Err("The source task changed projects. Open its commands again.".into());
    }
    let tx = store
        .db
        .unchecked_transaction()
        .map_err(|e| e.to_string())?;
    // Never a worker's full access (refused above in any case): a worker's fork takes its lead's mode.
    let mode = crate::architect::fork_mode(&store, &source);
    let task = store.create_session(
        &source.project_id,
        "codex",
        fork.model.as_deref().unwrap_or(&source.model),
        &mode,
    )?;
    store.db.execute("UPDATE sessions SET resume_id=?2,worktree_path=?3,reasoning_effort=?4,title=?5,codex_settings=?6,task_stage='in_progress' WHERE id=?1",rusqlite::params![task.id,fork.id,source.worktree_path,fork.reasoning_effort.or(source.reasoning_effort),if adopting {"Resumed Codex task".into()}else{format!("{} (fork)",source.title).chars().take(200).collect::<String>()},source.codex_settings.map(|v|v.to_string())]).map_err(|e|e.to_string())?;
    for (role, content) in &history {
        store.message(&task.id, role, content)?;
    }
    if !adopting {
        copy_task_messages(&store, &source.id, &task.id)?;
        crate::session_titles::inherit(&store, &source.id, &task.id)?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    store.session(&task.id)
}

/// A fork has no team provenance. Preserve recognized historical app turns as
/// typed records while their original team IDs and cutoff are still available.
pub(crate) fn copy_task_messages(store: &Store, source: &str, target: &str) -> Result<()> {
    if source == target {
        return Err("A task cannot be forked into itself.".into());
    }
    // One transaction for the whole copy, unless the caller already holds one.
    store.in_transaction(|| copy_task_message_rows(store, source, target))
}

fn copy_task_message_rows(store: &Store, source: &str, target: &str) -> Result<()> {
    let mut query = store.db.prepare_cached("SELECT id,role,content,created_at,turn_duration_ms FROM messages WHERE session_id=?1 ORDER BY id").map_err(|e|e.to_string())?;
    let mut insert = store.db.prepare_cached("INSERT INTO messages(session_id,role,content,created_at,turn_duration_ms) VALUES(?1,?2,?3,?4,?5)").map_err(|e|e.to_string())?;
    let messages = query
        .query_map([source], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, Option<i64>>(4)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    // Team facts for legacy prompts are read at most once for the whole copy, as in a fork.
    let mut legacy = crate::architect::internal_turns::LegacyScan::new(&store.db, source);
    for message in messages {
        let (id, mut role, mut content, created_at, duration) =
            message.map_err(|e| e.to_string())?;
        if role == "user" {
            if let Some(kind) = legacy.kind(id, &content)? {
                content = crate::architect::internal_turns::encode(kind, &content)?;
                role = "coordination".into();
            }
        }
        insert.execute(rusqlite::params![target,role,content,created_at,duration]).map_err(|e|e.to_string())?;
    }
    Ok(())
}

fn existing_codex_task(store: &Store, remote_id: &str) -> Result<Option<String>> {
    store.db.prepare_cached("SELECT id FROM sessions WHERE provider='codex' AND resume_id=?1 ORDER BY updated_at DESC LIMIT 1").and_then(|mut query|query.query_row([remote_id],|row|row.get(0)).optional()).map_err(|e|e.to_string())
}

#[tauri::command]
pub(super) async fn archive_codex_task(
    state: State<'_, AppState>,
    session_id: String,
    attended: Option<bool>,
) -> Result<()> {
    crate::tab_scoped(attended, async {
        let _lease = TaskLease::acquire(&state, &session_id)?;
        let (task, cwd) = context(&state, &session_id)?;
        if let Some(remote) = task.resume_id {
            command_operations::mutate_thread(&cwd, &remote, command_operations::ThreadMutation::Archive).await?;
        }
        mark_archived(&state.store, &session_id)
    })
    .await
}

fn mark_archived(store: &Mutex<Store>, session_id: &str) -> Result<()> {
    let _gate = crate::task_mode_gate::write();
    store
        .lock()
        .map_err(|e| e.to_string())?
        .update(session_id, None, Some(true), None, None)
}

#[tauri::command]
pub(super) async fn export_task(state: State<'_, AppState>, session_id: String) -> Result<String> {
    let store = state.store.lock().map_err(|e| e.to_string())?;
    export_task_text(&store, &session_id)
}

/// The raw error text of a saved `turn_failure` envelope (version 1, lib.rs
/// `turn_failure_content`), or `None` for anything else: plain rows, malformed JSON, another
/// version. Mirrors the window's reader (src/thread-errors.ts `parseTurnFailure`).
fn turn_failure_text(content: &str) -> Option<&str> {
    let trimmed = content.trim();
    if !trimmed.starts_with('{') {
        return None;
    }
    #[derive(serde::Deserialize)]
    struct Envelope<'a> {
        #[serde(rename = "type")]
        kind: &'a str,
        version: u32,
        text: &'a str,
    }
    let envelope = serde_json::from_str::<Envelope>(trimmed).ok()?;
    (envelope.kind == "turn_failure" && envelope.version == 1).then_some(envelope.text)
}

fn export_task_text(store: &Store, session_id: &str) -> Result<String> {
    const MAX_EXPORT: usize = 8 * 1024 * 1024;
    let task = store.session(session_id)?;
    let mut output = format!("# {}\n\n", task.title);
    let mut query = store
        .db
        .prepare_cached("SELECT id,role,content FROM messages WHERE session_id=?1 ORDER BY id")
        .map_err(|e| e.to_string())?;
    let rows = query
        .query_map([session_id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    for row in rows {
        let (id, role, content) = row.map_err(|e| e.to_string())?;
        let (role, content, _) = crate::architect::internal_turns::project_text(
            store,
            session_id,
            id,
            &role,
            &content,
        )?;
        // A classified failure's error row saves the `turn_failure` envelope (lib.rs
        // `turn_failure_content`); the export carries its raw text — what the window reads off
        // the row (src/thread-errors.ts `parseTurnFailure`) — not the one-line JSON.
        let content = if role == "error" {
            turn_failure_text(&content).unwrap_or(&content)
        } else {
            &content
        };
        let section = format!("## {role}\n\n{content}\n\n");
        if output.len() + section.len() > MAX_EXPORT {
            return Err("This transcript exceeds the 8 MiB export limit.".into());
        }
        output.push_str(&section);
    }
    store.append_model_export(session_id, &mut output, MAX_EXPORT)?;
    Ok(output)
}

#[cfg(test)]
mod model_export_tests {
    use super::*;

    #[test]
    fn export_separates_requested_and_reported_models_for_this_task_and_its_workers() {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let project = store.add_project(&std::env::temp_dir()).unwrap();
        let lead = store.create_session(&project.id, "claude", "sonnet", "auto").unwrap();
        let worker = store.create_session(&project.id, "codex", "default", "auto").unwrap();
        let unrelated = store.create_session(&project.id, "claude", "another-model", "auto").unwrap();
        store.db.execute(
            "INSERT INTO architect_workers(parent_session_id,worker_id,session_id) VALUES (?1,'reviewer',?2)",
            [&lead.id, &worker.id],
        ).unwrap();
        let turn = store.insert_message(&lead.id, "user", "Lead prompt").unwrap();
        let review = store.insert_message(&worker.id, "coordination", "Review request").unwrap();
        let other = store.insert_message(&unrelated.id, "user", "Unrelated prompt").unwrap();
        store.record_requested_model(turn, "claude", "sonnet", Some("high")).unwrap();
        store.record_reported_model(turn, "claude-sonnet-5-5").unwrap();
        store.record_requested_model(review, "codex", "default", None).unwrap();
        store.record_requested_model(other, "claude", "another-model", None).unwrap();
        let export = export_task_text(&store, &lead.id).unwrap();
        assert!(export.contains("## Model selections"));
        assert!(export.contains("Lead · `claude` · requested `sonnet` · reported `claude-sonnet-5-5` · effort `high`"));
        assert!(export.contains("Worker `reviewer` · `codex` · requested `default` · model unreported"));
        assert!(!export.contains("another-model"));
        assert!(!export.contains("Review request"));
        assert!(export_task_text(&store, &worker.id).unwrap().contains("Worker `reviewer`"));
        store.db.execute("DELETE FROM messages WHERE id=?1", [review]).unwrap();
        assert!(!export_task_text(&store, &lead.id).unwrap().contains("reviewer"));
    }

    #[test]
    fn export_unwraps_a_failed_turns_envelope_and_keeps_plain_rows() {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let project = store.add_project(&std::env::temp_dir()).unwrap();
        let task = store.create_session(&project.id, "claude", "sonnet", "auto").unwrap();
        let text = "API Error: 529 Overloaded";
        let envelope = serde_json::json!({
            "type": "turn_failure",
            "version": 1,
            "failure": "transient",
            "text": text,
        })
        .to_string();
        store.insert_message(&task.id, "error", &envelope).unwrap();
        store.insert_message(&task.id, "error", "prompt is too long").unwrap();
        store.insert_message(&task.id, "assistant", "Working on it").unwrap();
        let export = export_task_text(&store, &task.id).unwrap();
        assert!(export.contains(text), "a classified failure exports its raw text");
        assert!(!export.contains("turn_failure"), "the envelope JSON must not leak into the export");
        assert!(export.contains("prompt is too long"), "a plain error row exports as itself");
        assert!(export.contains("Working on it"), "other rows are unchanged");
    }
}

#[tauri::command]
pub(super) async fn save_task_export(
    state: State<'_, AppState>,
    session_id: String,
    path: String,
) -> Result<()> {
    let path = PathBuf::from(path);
    if !path.is_absolute()
        || !matches!(
            path.extension().and_then(|s| s.to_str()),
            Some("md" | "txt")
        )
    {
        return Err("Choose a Markdown or text file for the export.".into());
    }
    if std::fs::symlink_metadata(&path).is_ok_and(|m| !m.is_file() || m.file_type().is_symlink()) {
        return Err("Choose a regular file for the export.".into());
    }
    let text = export_task(state, session_id).await?;
    blocking(move || std::fs::write(path, text).map_err(|e| e.to_string())).await
}

#[tauri::command]
pub(super) async fn export_debug_bundle(
    state: State<'_, AppState>,
    session_id: String,
    note: Option<String>,
    include_output: Option<bool>,
    include_changes: Option<bool>,
) -> Result<String> {
    let store = state.store.lock().map_err(|e| e.to_string())?;
    let options = crate::debug_bundle::Options {
        note,
        include_output: include_output.unwrap_or(true),
        include_changes: include_changes.unwrap_or(true),
    };
    crate::debug_bundle::build(&store, &session_id, &options)
}

#[tauri::command]
pub(super) async fn save_debug_bundle(
    state: State<'_, AppState>,
    session_id: String,
    note: Option<String>,
    include_output: Option<bool>,
    include_changes: Option<bool>,
    path: String,
) -> Result<()> {
    let path = PathBuf::from(path);
    if !path.is_absolute()
        || !matches!(
            path.extension().and_then(|s| s.to_str()),
            Some("md" | "txt")
        )
    {
        return Err("Choose a Markdown or text file for the export.".into());
    }
    if std::fs::symlink_metadata(&path).is_ok_and(|m| !m.is_file() || m.file_type().is_symlink()) {
        return Err("Choose a regular file for the export.".into());
    }
    let text = export_debug_bundle(state, session_id, note, include_output, include_changes).await?;
    blocking(move || std::fs::write(path, text).map_err(|e| e.to_string())).await
}

pub(super) async fn rename_task(state: &AppState, sid: &str, title: &str) -> Result<()> {
    if title.trim().is_empty() || title.len() > 200 || title.chars().any(char::is_control) {
        return Err("Choose a task name of 1–200 characters.".into());
    }
    let _lease = TaskLease::acquire(state, sid)?;
    let (task, cwd) = context(state, sid)?;
    if let Some(remote) = task.resume_id {
        command_operations::mutate_thread(
            &cwd,
            &remote,
            command_operations::ThreadMutation::Rename(title.into()),
        )
        .await?;
    }
    state
        .store
        .lock()
        .map_err(|e| e.to_string())?
        .update(sid, Some(title.into()), None, None, None)
}

/// A harness console for `origin`: one a web tab opened (unattended) starts isolated while
/// computer use is on, or is refused (`disclaim::launching_as`).
pub(super) async fn start_harness_terminal_as(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    session_id: String,
    cols: u16,
    rows: u16,
    origin: crate::turn_origin::Origin,
) -> Result<String> {
    let (lease, task, cwd) = console_task(&state, &session_id)?;
    let store = state.store.clone();
    let terms = state.terminals.clone();
    if task.provider == "codex" {
        if let Some(remote) = task.resume_id.as_deref() {
            // A native CLI can change the persisted goal while PandaCode is idle.
            // Read it without loading the thread: opening /vim must not restart
            // a goal whose active state was absent from the local UI cache.
            let goal = command_operations::read_goal(&cwd, remote).await?;
            let db = store.lock().map_err(|error| error.to_string())?;
            verify_console_task(&db, &task)?;
            db.record_goal(&session_id, goal.as_ref())?;
            ensure_console_goal_inactive(goal.as_ref())?;
        }
    }
    // Stop any lingering ACP process (e.g. `agy acp`) before opening an interactive console so
    // the resumed CLI does not contend on the harness's SQLite/conversation store.
    crate::providers::end_lingering(&session_id).await;
    blocking(move || {
        // Prepare the checkout pin and harness command before acquiring any global lock.
        let expected_paths = {
            let db = store.lock().map_err(|error| error.to_string())?;
            let current = verify_console_task(&db, &task)?;
            ensure_console_goal_inactive(current.goal_state.as_ref())?;
            db.workspace_paths(&current.project_id, Some(&session_id))?
        };
        if Store::resolve_workspace_paths(expected_paths.clone())? != cwd {
            return Err(
                "This task changed checkout while its console was opening. Try again.".into(),
            );
        }
        let pinned = crate::checkout::open_checkout_dir(&cwd)?;
        let context = terminal::HarnessContext {
            session_id: &session_id,
            provider: &task.provider,
            resume_id: task.resume_id.as_deref(),
            model: Some(&task.model),
            reasoning_effort: task.reasoning_effort.as_deref(),
            mode: &task.mode,
        };
        let cmd = crate::disclaim::launching_as(origin.is_unattended(), || terminal::prepare_harness_command(&context, &cwd))?;
        // Register the pending live harness under a brief `agents` -> `task_mode_gate::write`
        // -> `store` -> `terms` -> `LIVE_HARNESSES` critical section so Connect fail-closes
        // immediately with zero TOCTOU window, then drop every global lock before spawning
        // the PTY or verifying the child's cwd.
        let reserved = {
            let active = crate::run_requests::lock_agents(&lease.agents)
                .map_err(|error| error.to_string())?;
            if app.state::<AppState>().shutdown.load(Ordering::SeqCst) != 0 {
                return Err("PandaCode is shutting down.".into());
            }
            if active
                .get(&session_id)
                .is_none_or(|agent| agent.run_id != lease.run_id)
            {
                return Err(
                    "This task changed ownership while its console was opening. Try again.".into(),
                );
            }
            crate::refuse_worktree_op(&session_id)?;
            let _mode_gate = crate::task_mode_gate::write();
            let current = {
                let db = store.lock().map_err(|error| error.to_string())?;
                let current = verify_console_task(&db, &task)?;
                ensure_console_goal_inactive(current.goal_state.as_ref())?;
                let paths = db.workspace_paths(&current.project_id, Some(&session_id))?;
                if paths != expected_paths {
                    return Err(
                        "This task changed checkout while its console was opening. Try again."
                            .into(),
                    );
                }
                current
            };
            terminal::reserve_live_harness(&terms, &session_id, &current.mode, &cwd, pinned)?
        };
        // Keep the task lease alive until the terminal is in the registry, with no global
        // locks held across PTY spawn, `verify_child_cwd`, or error-path kill/reap.
        terminal::start_reserved_harness(app, terms, &cwd, cmd, reserved, cols, rows)
    })
    .await
}

pub async fn start_muse_login_terminal(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    session_id: String,
    cols: u16,
    rows: u16,
) -> Result<String> {
    let (task, cwd) = {
        let store = state.store.lock().map_err(|e| e.to_string())?;
        let task = store.session(&session_id)?;
        if task.provider != "muse" {
            return Err("This task is not a Muse Code task.".into());
        }
        let cwd = store.workspace_root(&task.project_id, Some(&session_id))?;
        (task, cwd)
    };
    let _ = task;
    let connection = crate::connections::for_task(&session_id, "muse")
        .map(|connection| crate::connections::launch(&connection))
        .transpose()?;
    let executable = connection
        .as_ref()
        .and_then(|connection| connection.executable.clone())
        .or_else(|| crate::providers::executable("muse"))
        .ok_or_else(|| "Muse Code is not installed or is not on PATH".to_owned())?;
    let terms = state.terminals.clone();
    crate::blocking(move || {
        crate::agent_updates::ensure_not_installing()?;
        terminal::start_muse_login(
            app.clone(),
            terms,
            &cwd,
            &executable,
            connection.as_ref(),
            cols,
            rows,
        )
    })
    .await
}

/// The console's opening checks. A team worker's session is refused (by the task lease and
/// explicitly here): its console would run the harness in the worker's full access.
fn console_task(state: &AppState, session_id: &str) -> Result<(TaskLease, Session, PathBuf)> {
    let lease = TaskLease::acquire(state, session_id)?;
    let db = state.store.lock().map_err(|error| error.to_string())?;
    crate::architect::refuse_worker(&db, session_id)?;
    let task = db.session(session_id)?;
    if crate::context_recovery::pending(&db, &task)? {
        return Err(crate::context_recovery::RECOVERY_REQUIRED.into());
    }
    let paths = db.workspace_paths(&task.project_id, Some(session_id))?;
    drop(db);
    let cwd = Store::resolve_workspace_paths(paths)?;
    // The lease already owns this conversation. Retire its spare before the console can resume it.
    crate::providers::discard_warm_agent(session_id);
    Ok((lease, task, cwd))
}

fn verify_console_task(store: &Store, expected: &Session) -> Result<Session> {
    // Checked again right before the console starts.
    crate::architect::refuse_worker(store, &expected.id)?;
    let current = store.session(&expected.id)?;
    if current.provider != expected.provider
        || current.resume_id != expected.resume_id
        || current.project_id != expected.project_id
        || current.worktree_path != expected.worktree_path
        || current.model != expected.model
        || current.mode != expected.mode
        || current.reasoning_effort != expected.reasoning_effort
    {
        return Err("This task changed while its console was opening. Try again.".into());
    }
    Ok(current)
}
fn ensure_console_goal_inactive(goal: Option<&GoalState>) -> Result<()> {
    if goal.is_some_and(|goal| goal.status == "active") {
        return Err("Pause the goal before opening its harness console.".into());
    }
    Ok(())
}

#[cfg(test)]
mod command_tests {
    use super::*;
    use std::path::Path;

    fn state() -> AppState {
        AppState {
            store: Arc::new(Mutex::new(Store::open(Path::new(":memory:")).unwrap())),
            agents: Arc::new(Mutex::new(HashMap::new())),
            terminals: Arc::new(Mutex::new(HashMap::new())),
            shutdown: AtomicU8::new(0),
        }
    }
    #[test]
    fn a_web_tab_goal_change_never_reaches_a_live_computer_run() {
        let state = state();
        let task = uuid::Uuid::new_v4().to_string();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        state.agents.lock().unwrap().insert(task.clone(), RunningAgent::new(tx, Arc::new(AtomicBool::new(false))));
        let _run = crate::turn_origin::computer_run(&task, true);
        let set = GoalRequest::Set { objective: "Ship".into(), token_budget: None };
        for request in [set.clone(), GoalRequest::Pause, GoalRequest::Resume, GoalRequest::Clear] {
            let refused = running_goal_input(&state, &task, &request, Some(false)).err().unwrap();
            assert!(refused.starts_with("Not delivered"), "{refused}");
        }
        assert!(rx.try_recv().is_err(), "nothing reached the agent");
        assert!(running_goal_input(&state, &task, &set, None).unwrap_err().starts_with("Not delivered"), "a missing flag is unattended");
        assert!(running_goal_input(&state, &task, &set, Some(true)).unwrap().is_some());
        assert!(running_goal_input(&state, &task, &GoalRequest::Get, Some(false)).unwrap().is_some());
        let input = running_goal_input(&state, &task, &set, Some(true)).unwrap().unwrap();
        let (reply, _) = oneshot::channel();
        input.send(RunInput::Goal { request: set, reply }).unwrap();
        assert!(matches!(rx.try_recv(), Ok(RunInput::Goal { request: GoalRequest::Set { .. }, .. })));
        drop(_run);
        crate::turn_origin::forget_session(&task);
    }

    #[test]
    fn archive_waits_for_design_mutation_authorization() {
        let state = state();
        let task = {
            let store = state.store.lock().unwrap();
            let project = store.add_project(&std::env::temp_dir()).unwrap();
            store
                .create_session(&project.id, "codex", "default", "ask")
                .unwrap()
        };
        std::thread::scope(|scope| {
            let gate = crate::task_mode_gate::read();
            let (started, ready) = std::sync::mpsc::channel();
            let (finished, result) = std::sync::mpsc::channel();
            let store = &state.store;
            let session_id = &task.id;
            let worker = scope.spawn(move || {
                started.send(()).unwrap();
                finished.send(mark_archived(store, session_id)).unwrap();
            });
            ready.recv().unwrap();
            assert!(matches!(
                result.recv_timeout(std::time::Duration::from_millis(20)),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            ));
            assert!(
                !state
                    .store
                    .lock()
                    .unwrap()
                    .session(&task.id)
                    .unwrap()
                    .archived
            );
            drop(gate);
            worker.join().unwrap();
            result.recv().unwrap().unwrap();
        });
        assert!(
            state
                .store
                .lock()
                .unwrap()
                .session(&task.id)
                .unwrap()
                .archived
        );
    }

    /// A team with one worker session in full access under an "ask" lead.
    fn worker_state() -> (AppState, String, String) {
        let state = state();
        let (lead, worker) = {
            let store = state.store.lock().unwrap();
            let project = store.add_project(&std::env::temp_dir()).unwrap();
            let lead = store.create_session(&project.id, "codex", "default", "ask").unwrap();
            let worker = store.create_session(&project.id, "codex", "default", "full").unwrap();
            store.resume(&worker.id, &uuid::Uuid::new_v4().to_string()).unwrap();
            store.db.execute("INSERT INTO architect_workers(parent_session_id,worker_id,session_id) VALUES(?1,'w1',?2)", rusqlite::params![lead.id, worker.id]).unwrap();
            (lead.id, worker.id)
        };
        (state, lead, worker)
    }

    #[test]
    fn the_task_lease_both_fork_and_console_take_first_refuses_a_worker() {
        let (state, _lead, worker) = worker_state();
        let error = TaskLease::acquire(&state, &worker).err().unwrap();
        assert!(error.contains("managed by its architect"), "{error}");
    }

    #[test]
    fn a_worker_session_gets_no_console() {
        let (state, _lead, worker) = worker_state();
        let error = console_task(&state, &worker).err().unwrap();
        assert!(error.contains("managed by its architect"), "{error}");
        // Checked again right before the console starts.
        let store = state.store.lock().unwrap();
        let session = store.session(&worker).unwrap();
        let error = verify_console_task(&store, &session).err().unwrap();
        assert!(error.contains("managed by its architect"), "{error}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn taking_console_ownership_discards_the_warm_spare_and_pending_prewarm() {
        let state = state();
        let task = {
            let store = state.store.lock().unwrap();
            let project = store.add_project(&std::env::temp_dir()).unwrap();
            store.create_session(&project.id, "claude", "default", "ask").unwrap()
        };
        crate::providers::test_archive_discards_warm_spare(&task.id, || {
            let (_lease, leased, _) = console_task(&state, &task.id).unwrap();
            assert_eq!(leased.id, task.id);
        }).await;
    }

    #[tokio::test]
    async fn a_worker_session_cannot_be_forked_into_a_users_task() {
        let (state, _lead, worker) = worker_state();
        let error = fork_codex(&state, worker.clone(), None).await.err().unwrap();
        assert!(error.contains("managed by its architect"), "{error}");
        let tasks: i64 = state.store.lock().unwrap().db.query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0)).unwrap();
        assert_eq!(tasks, 2, "no new task was created");
    }

    #[test]
    fn live_full_console_refuses_a_mode_change_or_worktree_attach() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let project = store.add_project(&std::env::temp_dir()).unwrap();
        let task = store
            .create_session(&project.id, "codex", "default", "full")
            .unwrap();
        let live = terminal::register_test_harness(&task.id, "full", Path::new(&project.path));
        let mode = || store.update(&task.id, None, None, None, Some("ask".into()));
        {
            let _gate = crate::task_mode_gate::write();
            assert!(mode().unwrap_err().contains("Close the harness console"));
            assert!(store
                .attach_canonical_worktree(&task.id, Path::new(&project.path), "test")
                .unwrap_err()
                .contains("Close the harness console"));
            assert_eq!(store.session(&task.id).unwrap().mode, "full");
        }
        drop(live);
        let _gate = crate::task_mode_gate::write();
        mode().unwrap();
        assert_eq!(store.session(&task.id).unwrap().mode, "ask");
    }

    #[test]
    fn console_uses_refreshed_goal_and_rejects_changes_to_its_native_session() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let project = store.add_project(&std::env::temp_dir()).unwrap();
        let task = store
            .create_session(&project.id, "codex", "default", "ask")
            .unwrap();
        let remote = uuid::Uuid::new_v4().to_string();
        store.resume(&task.id, &remote).unwrap();
        let expected = store.session(&task.id).unwrap();
        let mut goal = GoalState {
            thread_id: remote,
            objective: "Finish work".into(),
            status: "paused".into(),
            token_budget: None,
            tokens_used: 1,
            time_used_seconds: 1,
            created_at: 1,
            updated_at: 2,
        };
        store.record_goal(&task.id, Some(&goal)).unwrap();
        assert!(
            ensure_console_goal_inactive(store.session(&task.id).unwrap().goal_state.as_ref())
                .is_ok()
        );
        goal.status = "active".into();
        verify_console_task(&store, &expected).unwrap();
        store.record_goal(&task.id, Some(&goal)).unwrap();
        assert!(
            ensure_console_goal_inactive(store.session(&task.id).unwrap().goal_state.as_ref())
                .is_err()
        );
        store.record_goal(&task.id, None).unwrap();
        assert!(
            ensure_console_goal_inactive(store.session(&task.id).unwrap().goal_state.as_ref())
                .is_ok()
        );
        store
            .resume(&task.id, &uuid::Uuid::new_v4().to_string())
            .unwrap();
        assert!(verify_console_task(&store, &expected).is_err());
    }
    #[test]
    fn independent_preference_changes_preserve_other_settings() {
        let saved = json!({"serviceTier":"fast","personality":"friendly"});
        let plan = json!({"collaborationMode":{"mode":"plan","settings":{"model":"actual-model"}}});
        let updated = merge_preference(Some(saved), &plan).unwrap();
        assert_eq!(updated["serviceTier"], "fast");
        assert_eq!(updated["personality"], "friendly");
        let updated = merge_preference(Some(updated), &json!({"serviceTier":null})).unwrap();
        assert_eq!(updated["collaborationMode"]["mode"], "plan");
        assert!(updated["serviceTier"].is_null());
        assert!(merge_preference(None, &json!({"approvalPolicy":"never"})).is_err());
    }
    #[test]
    fn speed_preferences_parse_and_claude_accepts_only_fast() {
        let parse = |value: Value| serde_json::from_value::<TaskPreference>(value);
        assert!(matches!(parse(json!({"action":"speed","tier":"ultrafast"})), Ok(TaskPreference::Speed { tier: Some(tier) }) if tier == "ultrafast"));
        assert!(matches!(parse(json!({"action":"speed","tier":null})), Ok(TaskPreference::Speed { tier: None })));
        assert!(parse(json!({"action":"speed","tier":"fast","extra":1})).is_err());
        assert_eq!(claude_tier(TaskPreference::Fast { enabled: true }).unwrap().as_deref(), Some("fast"));
        assert_eq!(claude_tier(TaskPreference::Fast { enabled: false }).unwrap(), None);
        assert_eq!(claude_tier(TaskPreference::Speed { tier: Some("fast".into()) }).unwrap().as_deref(), Some("fast"));
        assert_eq!(claude_tier(TaskPreference::Speed { tier: None }).unwrap(), None);
        assert!(claude_tier(TaskPreference::Speed { tier: Some("priority".into()) }).is_err());
        assert!(claude_tier(TaskPreference::Plan { enabled: true }).is_err());
    }
    #[test]
    fn imported_task_lookup_includes_history_outside_the_sidebar_limit() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let project = store.add_project(&std::env::temp_dir()).unwrap();
        let task = store
            .create_session(&project.id, "codex", "default", "ask")
            .unwrap();
        store.db.execute("UPDATE sessions SET resume_id='remote-existing',created_at=0,updated_at=0,archived=1 WHERE id=?1",[&task.id]).unwrap();
        for _ in 0..501 {
            store
                .create_session(&project.id, "codex", "default", "ask")
                .unwrap();
        }
        assert!(!store
            .sessions()
            .unwrap()
            .iter()
            .any(|entry| entry.id == task.id));
        assert_eq!(
            existing_codex_task(&store, "remote-existing").unwrap(),
            Some(task.id)
        );
    }
    #[tokio::test]
    async fn preference_serialization_is_per_task_and_releases_on_cancellation() {
        let sid = uuid::Uuid::new_v4().to_string();
        let first = preference_gate(&sid).unwrap();
        let same = preference_gate(&sid).unwrap();
        let other = preference_gate("other-task").unwrap();
        assert!(Arc::ptr_eq(&first, &same));
        let held = first.lock().await;
        assert!(same.try_lock().is_err());
        assert!(other.try_lock().is_ok());
        drop(held);
        assert!(same.try_lock().is_ok());
    }
    #[test]
    fn task_lease_preserves_other_owners_and_rejects_shutdown() {
        let state = state();
        let lease = TaskLease::acquire(&state, "one").unwrap();
        assert!(TaskLease::acquire(&state, "one").is_err());
        let (tx, _rx) = unbounded_channel();
        let replacement = RunningAgent::new(tx, Arc::new(AtomicBool::new(false)));
        let replacement_id = replacement.run_id.clone();
        state
            .agents
            .lock()
            .unwrap()
            .insert("one".into(), replacement);
        drop(lease);
        assert_eq!(state.agents.lock().unwrap()["one"].run_id, replacement_id);
        state.shutdown.store(1, Ordering::SeqCst);
        assert!(TaskLease::acquire(&state, "two").is_err());
        assert!(!state.agents.lock().unwrap().contains_key("two"));
    }
}
