use crate::{reconcile_listed, storage, AppState, RunningAgent};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};
use tauri::{AppHandle, Emitter, Listener, Manager, State};

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum DockStatus {
    Running,
    WaitingForApproval,
    WaitingForInput,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DockAgent {
    pub id: String,
    pub title: String,
    pub project_name: String,
    pub provider: String,
    pub model: String,
    pub status: DockStatus,
    pub elapsed_seconds: u64,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AgentsDockSnapshot {
    pub agents: Vec<DockAgent>,
}

struct Candidate {
    id: String,
    title: String,
    project_name: String,
    provider: String,
    model: String,
    status: String,
    waiting_for_input: bool,
    waiting_for_approval: bool,
    started_at_ms: i64,
}

fn shape_snapshot(candidates: Vec<Candidate>, now_ms: i64) -> AgentsDockSnapshot {
    let agents = candidates
        .into_iter()
        .filter_map(|candidate| {
            let status = match candidate.status.as_str() {
                "running" => DockStatus::Running,
                "waiting" if candidate.waiting_for_input => DockStatus::WaitingForInput,
                "waiting" if candidate.waiting_for_approval => DockStatus::WaitingForApproval,
                // Waiting with nothing pending (a team between rounds) is still working.
                "waiting" => DockStatus::Running,
                _ => return None,
            };
            Some(DockAgent {
                id: candidate.id,
                title: candidate.title,
                project_name: candidate.project_name,
                provider: candidate.provider,
                model: candidate.model,
                status,
                elapsed_seconds: now_ms.saturating_sub(candidate.started_at_ms).max(0) as u64
                    / 1_000,
            })
        })
        .take(64)
        .collect();
    AgentsDockSnapshot { agents }
}

#[tauri::command]
pub async fn agents_dock_snapshot(state: State<'_, AppState>) -> crate::Result<AgentsDockSnapshot> {
    snapshot(&state).map(|(snapshot, _)| snapshot)
}

fn snapshot(state: &AppState) -> crate::Result<(AgentsDockSnapshot, bool)> {
    let agents = crate::run_requests::lock_agents(&state.agents).map_err(|error| error.to_string())?;
    // Pending-request writers take their locks before the store lock.
    let running = running_agent_states(&agents);
    let store = state.store.lock().map_err(|error| error.to_string())?;
    let snapshot = snapshot_in_store_with_running(&store, &agents, &running)?;
    // Runs can be outside the displayed list, and teams or remote runs can be active
    // without an entry in the local process registry.
    let active = !agents.is_empty() || !snapshot.agents.is_empty();
    Ok((snapshot, active))
}

fn running_agent_states(
    agents: &HashMap<String, RunningAgent>,
) -> HashMap<&str, (bool, bool, i64)> {
    agents
        .iter()
        .map(|(id, agent)| {
            let waiting_for_approval = agent.approvals.lock().is_ok_and(|pending| !pending.is_empty());
            (
                id.as_str(),
                (
                    agent.waiting_for_input(),
                    waiting_for_approval,
                    agent.started_at_ms,
                ),
            )
        })
        .collect()
}

/// The dock listing from a locked store and agents map (`snapshot` holds both locks).
#[cfg(test)]
pub(crate) fn snapshot_in_store(
    store: &storage::Store,
    agents: &HashMap<String, RunningAgent>,
) -> crate::Result<AgentsDockSnapshot> {
    let running = running_agent_states(agents);
    snapshot_in_store_with_running(store, agents, &running)
}

fn snapshot_in_store_with_running(
    store: &storage::Store,
    agents: &HashMap<String, RunningAgent>,
    running: &HashMap<&str, (bool, bool, i64)>,
) -> crate::Result<AgentsDockSnapshot> {
    let running_ids: Vec<&str> = running.keys().copied().collect();
    let candidate_sessions = store.dock_candidate_sessions(&running_ids)?;
    let projects: HashMap<_, _> = if candidate_sessions.is_empty() {
        HashMap::new()
    } else {
        store
            .listed_projects()?
            .into_iter()
            .map(|listed| (listed.project.id, listed.project.name))
            .collect()
    };
    // Every working team is read once for the whole listing, not once per task: this runs on
    // every dock-changing agent event while both locks are held.
    let candidates = reconcile_listed(store, agents, candidate_sessions)
        .into_iter()
        .map(|task| {
            let (waiting_for_input, waiting_for_approval, started_at_ms) = running
                .get(task.id.as_str())
                .copied()
                .unwrap_or_else(|| (false, false, task.last_prompt_at.unwrap_or(task.updated_at)));
            Candidate {
                id: task.id,
                title: task.title,
                project_name: projects
                    .get(&task.project_id)
                    .cloned()
                    .unwrap_or_else(|| "Project".into()),
                provider: task.provider,
                model: task.model,
                status: task.status,
                waiting_for_input,
                waiting_for_approval,
                started_at_ms,
            }
        })
        .collect();
    Ok(shape_snapshot(candidates, storage::now()))
}

const FALLBACK_REFRESH: Duration = Duration::from_secs(15);
/// Mirrors `AgentsDockPreferences::enabled`, read on every agent event without a lock.
static DOCK_ENABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Wakes the emitter on task activity and when the widget is turned on or off.
static DOCK_WAKE: tokio::sync::Notify = tokio::sync::Notify::const_new();

fn set_dock_enabled(enabled: bool) {
    if DOCK_ENABLED.swap(enabled, std::sync::atomic::Ordering::SeqCst) != enabled {
        // A stored permit: an emitter between its check and its wait still wakes.
        DOCK_WAKE.notify_one();
    }
}

fn dock_enabled() -> bool {
    DOCK_ENABLED.load(std::sync::atomic::Ordering::SeqCst)
}

pub(crate) fn notify_activity() {
    if dock_enabled() {
        DOCK_WAKE.notify_one();
    }
}

/// Unconditionally wakes the dock emitter on shutdown, even when the widget is off.
pub(crate) fn notify_shutdown() {
    DOCK_WAKE.notify_one();
}

const COALESCE: Duration = Duration::from_millis(150);
const MIN_GAP: Duration = Duration::from_millis(500);
const SAVE_POSITION_AFTER: Duration = Duration::from_millis(400);

/// Agent events that can add, remove or change the state of a dock row. Text deltas
/// never wake the dock; tool bursts coalesce and are throttled by `MIN_GAP`.
fn changes_dock(kind: &str) -> bool {
    matches!(
        kind,
        "status"
            | "done"
            | "turn_start"
            | "turn_complete"
            | "approval"
            | "approval_cancelled"
            | "input_request"
            | "input_cancelled"
            | "task_settings"
            // The first activity after an approval or answer: waiting becomes running.
            | "tool"
            | "message_start"
    )
}

fn emit_changed(app: &AppHandle) -> Option<bool> {
    let state = app.state::<AppState>();
    let (snapshot, active) = snapshot(&state).ok()?;
    let _ = app.emit("agents-dock-changed", snapshot);
    Some(active)
}

async fn wait_for_refresh(wake: &tokio::sync::Notify, active: bool) {
    if active {
        let _ = tokio::time::timeout(FALLBACK_REFRESH, wake.notified()).await;
    } else {
        wake.notified().await;
    }
}

async fn run_emitter_loop(
    shutdown: &std::sync::atomic::AtomicU8,
    wake: &tokio::sync::Notify,
    mut is_enabled: impl FnMut() -> bool,
    mut emit: impl FnMut() -> Option<bool>,
) {
    let shutting_down = || shutdown.load(std::sync::atomic::Ordering::SeqCst) != 0;
    let mut active = false;
    loop {
        if shutting_down() {
            break;
        }
        wait_for_refresh(wake, active && is_enabled()).await;
        if shutting_down() {
            break;
        }
        if !is_enabled() {
            active = false;
            continue;
        }
        tokio::time::sleep(COALESCE).await;
        if shutting_down() {
            break;
        }
        if is_enabled() {
            active = emit().unwrap_or(active);
        }
        tokio::time::sleep(MIN_GAP - COALESCE).await;
    }
}

/// Version 1 made the widget opt-in: it turns off once for everyone, keeping the rest.
const PREFERENCES_VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AgentsDockPreferences {
    pub enabled: bool,
    pub keep_on_screen: bool,
    pub pinned: bool,
    position: Option<Position>,
    /// Missing from files saved before the widget became opt-in, which reads as 0.
    #[serde(default)]
    version: u32,
}
impl Default for AgentsDockPreferences {
    fn default() -> Self {
        Self {
            enabled: false,
            keep_on_screen: true,
            pinned: false,
            position: None,
            version: PREFERENCES_VERSION,
        }
    }
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Position {
    x: i32,
    y: i32,
}

pub struct DockState {
    path: PathBuf,
    preferences: Mutex<AgentsDockPreferences>,
    /// Bumped on every move; only the last move of a drag writes the file.
    moves: std::sync::atomic::AtomicU64,
}
impl DockState {
    fn save(&self) -> crate::Result<()> {
        let preferences = self
            .preferences
            .lock()
            .map_err(|error| error.to_string())?;
        self.write_preferences(&preferences)
    }
    fn save_preferences(&self, enabled: bool, keep_on_screen: bool) -> crate::Result<AgentsDockPreferences> {
        let mut preferences = self.preferences.lock().map_err(|error| error.to_string())?;
        let mut next = preferences.clone();
        next.enabled = enabled;
        next.keep_on_screen = keep_on_screen;
        if !enabled {
            next.pinned = false;
        }
        self.write_preferences(&next)?;
        *preferences = next;
        set_dock_enabled(preferences.enabled);
        Ok(preferences.clone())
    }
    // The caller holds the preferences lock through the write and rename.
    fn write_preferences(&self, preferences: &AgentsDockPreferences) -> crate::Result<()> {
        let bytes = serde_json::to_vec(preferences).map_err(|error| error.to_string())?;
        let temporary = self.path.with_extension("json.tmp");
        std::fs::write(&temporary, bytes).map_err(|error| error.to_string())?;
        std::fs::rename(temporary, &self.path).map_err(|error| error.to_string())
    }
    fn set_position(&self, position: Position) {
        if let Ok(mut preferences) = self.preferences.lock() {
            preferences.position = Some(position);
        }
    }
}

/// Not written back: every later save carries the new version, and until then this gives the same answer.
fn read_preferences(bytes: Option<&[u8]>) -> AgentsDockPreferences {
    let saved: AgentsDockPreferences = bytes
        .and_then(|bytes| serde_json::from_slice(bytes).ok())
        .unwrap_or_default();
    if saved.version >= PREFERENCES_VERSION {
        return saved;
    }
    AgentsDockPreferences {
        enabled: false,
        pinned: false,
        version: PREFERENCES_VERSION,
        ..saved
    }
}

pub fn setup(app: &AppHandle, app_data: &Path) -> crate::Result<()> {
    let path = app_data.join("agents-dock.json");
    let preferences = read_preferences(std::fs::read(&path).ok().as_deref());
    let pinned = preferences.enabled && preferences.pinned;
    set_dock_enabled(preferences.enabled);
    app.manage(DockState {
        path,
        preferences: Mutex::new(preferences),
        moves: std::sync::atomic::AtomicU64::new(0),
    });
    if pinned {
        create_dock_window(app.clone())?;
    }
    // Event-driven: a run starting, ending, or asking for approval/input wakes the
    // emitter; bursts coalesce, and a slow fallback catches renames during active runs.
    // Elapsed time is counted by the windows themselves from the snapshot.
    app.listen_any("agent-event", move |event| {
        #[derive(Deserialize)]
        struct Kind {
            kind: String,
        }
        // Off: no parsing of every streamed delta, and nothing to refresh.
        if !dock_enabled() {
            return;
        }
        if serde_json::from_str::<Kind>(event.payload())
            .is_ok_and(|event| changes_dock(&event.kind))
        {
            notify_activity();
        }
    });
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = handle.state::<crate::AppState>();
        run_emitter_loop(&state.shutdown, &DOCK_WAKE, dock_enabled, || emit_changed(&handle)).await;
    });
    Ok(())
}

#[tauri::command]
pub async fn agents_dock_preferences(
    state: State<'_, DockState>,
) -> crate::Result<AgentsDockPreferences> {
    state
        .preferences
        .lock()
        .map_err(|error| error.to_string())
        .map(|value| value.clone())
}

#[tauri::command]
pub async fn agents_dock_save_preferences(
    app: AppHandle,
    state: State<'_, DockState>,
    enabled: bool,
    keep_on_screen: bool,
) -> crate::Result<AgentsDockPreferences> {
    let value = state.save_preferences(enabled, keep_on_screen)?;
    let _ = app.emit("agents-dock-preferences-changed", value.clone());
    if !enabled {
        on_main_thread(app, close_dock_window).await?;
    }
    Ok(value)
}

#[tauri::command]
pub async fn agents_dock_pin(app: AppHandle, state: State<'_, DockState>) -> crate::Result<()> {
    {
        let mut preferences = state
            .preferences
            .lock()
            .map_err(|error| error.to_string())?;
        if !preferences.enabled {
            return Err("Enable the Running agents widget first.".into());
        }
        preferences.pinned = true;
    }
    state.save()?;
    on_main_thread(app, create_dock_window).await
}

#[tauri::command]
pub async fn agents_dock_unpin(app: AppHandle, state: State<'_, DockState>) -> crate::Result<()> {
    state
        .preferences
        .lock()
        .map_err(|error| error.to_string())?
        .pinned = false;
    state.save()?;
    let value = state
        .preferences
        .lock()
        .map_err(|error| error.to_string())?
        .clone();
    let _ = app.emit("agents-dock-preferences-changed", value);
    on_main_thread(app, close_dock_window).await
}

async fn on_main_thread<T: Send + 'static>(
    app: AppHandle,
    operation: impl FnOnce(AppHandle) -> crate::Result<T> + Send + 'static,
) -> crate::Result<T> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let _ = tx.send(operation(handle));
    })
    .map_err(|error| error.to_string())?;
    rx.await.map_err(|error| error.to_string())?
}

fn create_dock_window(app: AppHandle) -> crate::Result<()> {
    if let Some(window) = app.get_webview_window("agents-dock") {
        window.show().map_err(|error| error.to_string())?;
        return Ok(());
    }
    let window = tauri::WebviewWindowBuilder::new(
        &app,
        "agents-dock",
        tauri::WebviewUrl::App("agents-dock.html".into()),
    )
    .title("Running agents")
    .inner_size(92.0, 92.0)
    .resizable(false)
    .decorations(false)
    .transparent(true)
    .shadow(false)
    .always_on_top(true)
    .visible_on_all_workspaces(true)
    .skip_taskbar(true)
    .visible(true)
    .on_navigation(|url| {
        let local = (url.scheme() == "tauri" && url.host_str() == Some("localhost"))
            || (url.scheme() == "http" && url.host_str() == Some("tauri.localhost"))
            || (cfg!(debug_assertions)
                && url.scheme() == "http"
                && url.host_str() == Some("127.0.0.1")
                && url.port() == Some(1420));
        local && matches!(url.path(), "/agents-dock.html" | "/")
    })
    .build()
    .map_err(|error| error.to_string())?;
    crate::appearance::setup(&window)?;

    let saved_position = app
        .state::<DockState>()
        .preferences
        .lock()
        .map_err(|error| error.to_string())?
        .position;
    if let Some(position) = saved_position {
        let position = tauri::PhysicalPosition::new(position.x, position.y);
        let position = if app
            .state::<DockState>()
            .preferences
            .lock()
            .is_ok_and(|preferences| preferences.keep_on_screen)
        {
            clamp_position(&app, &window, position).unwrap_or(position)
        } else {
            position
        };
        window
            .set_position(position)
            .map_err(|error| error.to_string())?;
    } else if let Some(monitor) = app.primary_monitor().ok().flatten() {
        let area = monitor.work_area();
        let scale = monitor.scale_factor();
        let edge = (92.0 * scale) as u32;
        window
            .set_position(tauri::PhysicalPosition::new(
                area.position.x
                    + area.size.width.saturating_sub(edge + (24.0 * scale) as u32) as i32,
                area.position.y + (48.0 * scale) as i32,
            ))
            .map_err(|error| error.to_string())?;
    }

    let handle = app.clone();
    let dock_window = window.clone();
    window.on_window_event(move |event| {
        if let tauri::WindowEvent::Moved(position) = event {
            let position = if handle
                .state::<DockState>()
                .preferences
                .lock()
                .is_ok_and(|preferences| preferences.keep_on_screen)
            {
                clamp_position(&handle, &dock_window, *position).unwrap_or(*position)
            } else {
                *position
            };
            if let Ok(current) = dock_window.outer_position() {
                if current.x != position.x || current.y != position.y {
                    let _ = dock_window.set_position(position);
                }
            }
            let state = handle.state::<DockState>();
            state.set_position(Position {
                x: position.x,
                y: position.y,
            });
            let generation = state.moves.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            let saver = handle.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(SAVE_POSITION_AFTER).await;
                let state = saver.state::<DockState>();
                if state.moves.load(std::sync::atomic::Ordering::SeqCst) == generation {
                    let _ = state.save();
                }
            });
        }
    });
    Ok(())
}

fn clamp_position(
    app: &AppHandle,
    window: &tauri::WebviewWindow,
    position: tauri::PhysicalPosition<i32>,
) -> crate::Result<tauri::PhysicalPosition<i32>> {
    let size = window.outer_size().map_err(|error| error.to_string())?;
    let monitor = app
        .monitor_from_point(
            position.x as f64 + size.width as f64 / 2.0,
            position.y as f64 + size.height as f64 / 2.0,
        )
        .ok()
        .flatten()
        .or_else(|| window.current_monitor().ok().flatten())
        .or_else(|| app.primary_monitor().ok().flatten());
    let Some(monitor) = monitor else {
        return Ok(position);
    };
    let area = monitor.work_area();
    let min_x = area.position.x;
    let min_y = area.position.y;
    let max_x = (area.position.x + area.size.width.saturating_sub(size.width) as i32).max(min_x);
    let max_y = (area.position.y + area.size.height.saturating_sub(size.height) as i32).max(min_y);
    Ok(tauri::PhysicalPosition::new(
        position.x.clamp(min_x, max_x),
        position.y.clamp(min_y, max_y),
    ))
}

fn close_dock_window(app: AppHandle) -> crate::Result<()> {
    if let Some(window) = app.get_webview_window("agents-dock") {
        window.close().map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub async fn agents_dock_set_expanded(app: AppHandle, expanded: bool) -> crate::Result<()> {
    on_main_thread(app, move |app| {
        let Some(window) = app.get_webview_window("agents-dock") else {
            return Ok(());
        };
        let (width, height) = if expanded {
            (360.0, 430.0)
        } else {
            (92.0, 92.0)
        };
        window
            .set_size(tauri::LogicalSize::new(width, height))
            .map_err(|error| error.to_string())?;
        let keep_on_screen = app
            .state::<DockState>()
            .preferences
            .lock()
            .map_err(|error| error.to_string())?
            .keep_on_screen;
        if keep_on_screen {
            let position = window.outer_position().map_err(|error| error.to_string())?;
            let point = clamp_position(&app, &window, position)?;
            window
                .set_position(point)
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn agents_dock_open_task(
    app: AppHandle,
    state: State<'_, AppState>,
    session_id: String,
) -> crate::Result<()> {
    {
        let store = state.store.lock().map_err(|error| error.to_string())?;
        store.session(&session_id)?;
    }
    on_main_thread(app, move |app| {
        // browser-guest can be a second child, so main may not be a WebviewWindow.
        let main = app
            .get_webview("main")
            .ok_or("Workspace window is unavailable.")?;
        let window = main.window();
        window.unminimize().map_err(|error| error.to_string())?;
        window.show().map_err(|error| error.to_string())?;
        window.set_focus().map_err(|error| error.to_string())?;
        crate::tray::clear_pending_open();
        main.emit(
            "overlay-open-task",
            serde_json::json!({ "sessionId": session_id }),
        )
        .map_err(|error| error.to_string())
    })
    .await
}

#[cfg(test)]
#[path = "agents_dock_tests.rs"]
mod tests;
