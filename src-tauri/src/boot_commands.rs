//! Thread open and first-paint reads: `open_thread` and `bootstrap_state` read a thread (or the
//! whole sidebar plus the last open thread) under one lock of each registry in one IPC call.

use super::*;
use crate::storage::MessagePage;

/// A thread as the window opens it: the tail of its messages, its task row and its team, read
/// under one lock of each registry in one IPC call (instead of `get_messages`, `get_task` and
/// `architect_get`), so all three describe the same moment.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OpenThreadPayload {
    page: MessagePage,
    task: Session,
    architect: Option<architect::TeamSnapshot>,
    #[serde(flatten)]
    live: LiveSnapshot,
}

/// Everything the window's first paint needs (`bootstrap_state`), in one IPC call.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BootstrapPayload {
    projects: Vec<Project>,
    sessions: Vec<Session>,
    /// Every task's queued messages, as `queue_list` with no task.
    queues: Vec<message_queue::QueuedMessage>,
    /// The thread `active_thread` describes, when one was opened.
    active_session_id: Option<String>,
    active_thread: Option<OpenThreadPayload>,
}

/// The tail page thread open reads: the window's bounds when given, within `get_messages`' own.
pub(crate) fn open_page_bounds(limit: Option<usize>, max_bytes: Option<usize>) -> (usize, usize) {
    (
        limit.unwrap_or(storage::OPEN_PAGE_LIMIT).clamp(1, storage::PAGE_LIMIT),
        max_bytes
            .unwrap_or(storage::OPEN_PAGE_MAX_BYTES)
            .clamp(storage::MIN_PAGE_BYTES, storage::PAGE_MAX_BYTES),
    )
}

/// Read the thread and its raw team row under the caller's store lock.
fn open_thread_with(
    store: &Store,
    task: Session,
    (limit, max_bytes): (usize, usize),
    live: LiveSnapshot,
) -> Result<(OpenThreadPayload, Option<String>)> {
    let page = store.message_page_within(&task.id, None, limit, max_bytes)?;
    let content = architect::snapshot_json(store, &task.id)
        .map_err(|error| eprintln!("PandaCode: could not load team for thread {}: {error}", task.id))
        .ok()
        .flatten();
    Ok((OpenThreadPayload { page, task, architect: None, live }, content))
}

pub(crate) fn finish_open_thread(state: &AppState, (mut thread, content): (OpenThreadPayload, Option<String>)) -> OpenThreadPayload {
    thread.architect = content.as_deref().and_then(|content| {
        architect::thread_snapshot(state, content)
            .map_err(|error| eprintln!("PandaCode: could not load team for thread {}: {error}", thread.task.id))
            .ok()
    });
    thread
}

/// Agents then store, the order `get_task` and `listed_sessions` take them.
pub(crate) fn open_thread_in(state: &AppState, session_id: &str, bounds: (usize, usize)) -> Result<OpenThreadPayload> {
    let agents = lock_agents(&state.agents).map_err(|e| e.to_string())?;
    let store = state.store.lock().map_err(|e| e.to_string())?;
    let task = reconcile_inactive_task(&store, &agents, store.session_preview(session_id)?);
    let live = live_snapshot(agents.get(&task.id));
    drop(agents);
    let thread = open_thread_with(&store, task, bounds, live)?;
    drop(store);
    Ok(finish_open_thread(state, thread))
}

/// The thread boot opens: the one the window asked for while it is listed; when that one is
/// gone, the newest unarchived thread of a listed project; with none asked for, none (the
/// window may open a New task or hold back a thread that crashed it).
pub(crate) fn boot_session<'a>(sessions: &'a [Session], projects: &[Project], wanted: Option<&str>) -> Option<&'a Session> {
    let wanted = wanted.filter(|id| !id.is_empty())?;
    sessions.iter().find(|task| task.id == wanted).or_else(|| {
        sessions
            .iter()
            .find(|task| !task.archived && projects.iter().any(|project| project.id == task.project_id))
    })
}

pub(crate) fn bootstrap_in(state: &AppState, wanted: Option<&str>, bounds: (usize, usize)) -> Result<BootstrapPayload> {
    let agents = lock_agents(&state.agents).map_err(|e| e.to_string())?;
    let store = state.store.lock().map_err(|e| e.to_string())?;
    let projects = store.projects()?;
    let sessions: Vec<Session> = store
        .sessions()?
        .into_iter()
        .map(|task| reconcile_inactive_task(&store, &agents, task))
        .collect();
    let live = live_snapshot(boot_session(&sessions, &projects, wanted).and_then(|task| agents.get(&task.id)));
    drop(agents);
    let queues = message_queue::list(&store, None)?;
    // A thread that cannot be read leaves the lists usable: the window opens it the usual way.
    let active_thread = boot_session(&sessions, &projects, wanted).and_then(|task| {
        let read_thread = || {
            let (mut limit, max_bytes) = bounds;
            if limit == storage::OPEN_PAGE_LIMIT && store.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM bots WHERE project_id=?1)",
                [&task.project_id],
                |row| row.get::<_, bool>(0),
            ).map_err(|error| error.to_string())? {
                limit = storage::PAGE_LIMIT;
            }
            open_thread_with(&store, task.clone(), (limit, max_bytes), live)
        };
        read_thread()
            .map_err(|error| eprintln!("PandaCode: could not open thread {} at startup: {error}", task.id))
            .ok()
    });
    drop(store);
    let active_thread = active_thread.map(|thread| finish_open_thread(state, thread));
    Ok(BootstrapPayload {
        projects,
        sessions,
        queues,
        active_session_id: active_thread.as_ref().map(|thread| thread.task.id.clone()),
        active_thread,
    })
}

/// `get_messages` (a tighter tail: `storage::OPEN_PAGE_LIMIT` rows within
/// `storage::OPEN_PAGE_MAX_BYTES` unless asked otherwise), `get_task` and `architect_get` in
/// one call. Agents then store, on the blocking pool.
#[tauri::command]
pub(crate) async fn open_thread(
    app: tauri::AppHandle,
    session_id: String,
    limit: Option<usize>,
    max_bytes: Option<usize>,
) -> Result<OpenThreadPayload> {
    let bounds = open_page_bounds(limit, max_bytes);
    blocking(move || open_thread_in(&app.state::<AppState>(), &session_id, bounds)).await
}

/// `list_projects`, `list_sessions`, `queue_list` and, for the thread the window last had open
/// (`initial_session_id`, see `boot_session`), `open_thread`, in one call before first paint.
#[tauri::command]
pub(crate) async fn bootstrap_state(
    app: tauri::AppHandle,
    initial_session_id: Option<String>,
    message_limit: Option<usize>,
    message_max_bytes: Option<usize>,
) -> Result<BootstrapPayload> {
    boot_mark("bootstrap-asked");
    let bounds = open_page_bounds(message_limit, message_max_bytes);
    let payload = blocking(move || bootstrap_in(&app.state::<AppState>(), initial_session_id.as_deref(), bounds)).await;
    boot_mark("bootstrap-read");
    payload
}

/// Reads the editor without transferring ownership. Only the desktop main window
/// can call this; web_server excludes these commands before replaying any IPC.
#[cfg(target_os = "macos")]
#[tauri::command]
pub(crate) async fn native_boot_read(
    window: tauri::WebviewWindow,
    preferences: Option<boot_composer::Preferences>,
) -> Result<Option<boot_composer::Snapshot>> {
    if window.label() != "main" {
        return Ok(None);
    }
    let (send, receive) = tokio::sync::oneshot::channel();
    window.with_webview(move |platform| {
        let _ = send.send(boot_composer::read(platform, preferences));
    }).map_err(|error| error.to_string())?;
    receive.await.map_err(|error| error.to_string())
}

#[cfg(not(target_os = "macos"))]
#[tauri::command]
pub(crate) fn native_boot_read() -> Option<()> { None }

/// Atomically transfers keyboard ownership only if the page painted the latest revision.
#[cfg(target_os = "macos")]
#[tauri::command]
pub(crate) async fn native_boot_commit(
    window: tauri::WebviewWindow,
    token: String,
    revision: u64,
) -> Result<boot_composer::Commit> {
    if window.label() != "main" {
        return Err("The launch composer belongs to the main window.".into());
    }
    let (send, receive) = tokio::sync::oneshot::channel();
    window.with_webview(move |platform| {
        let _ = send.send(boot_composer::commit(platform, &token, revision));
    }).map_err(|error| error.to_string())?;
    receive.await.map_err(|error| error.to_string())
}

#[cfg(not(target_os = "macos"))]
#[tauri::command]
pub(crate) fn native_boot_commit() -> bool { true }

#[cfg(test)]
mod tests;
