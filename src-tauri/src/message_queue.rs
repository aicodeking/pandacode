//! Durable per-task message queues. Messages typed while an agent works are stored
//! here and delivered in order once the run finishes; the app holds a queue after a
//! restart, a failure or a stop until the user resumes it. Steering sends a message
//! into the running turn instead, where the harness supports it.

use crate::{providers::RunInput, storage::Store, turn_origin::{self, Origin}, AppState, Result};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use tauri::State;

const MAX_PER_TASK: i64 = 50;
const MAX_ATTACHMENTS: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuedMessage {
    pub id: String,
    pub session_id: String,
    pub position: i64,
    pub text: String,
    /// Attachments as the composer described them, opaque to native code.
    pub attachments: serde_json::Value,
    pub created_at: i64,
    pub updated_at: i64,
    /// Nobody at this Mac queued it (a schedule, an agent tool, Connect, a bot): its turn gets
    /// no host computer tools. Native code alone sets it; a value from the webview is ignored.
    #[serde(default)]
    pub unattended: bool,
}

fn validate(text: &str, attachments: &serde_json::Value) -> Result<String> {
    let encoded = serde_json::to_string(attachments).map_err(|e| e.to_string())?;
    if !attachments.is_array() || encoded.len() > MAX_ATTACHMENTS {
        return Err("Queued attachments are invalid or too large.".into());
    }
    if text.len() > crate::MESSAGE_LIMIT {
        return Err("Queued messages must be under 16 MiB.".into());
    }
    if text.trim().is_empty() && attachments.as_array().is_some_and(Vec::is_empty) {
        return Err("Write a message or add an attachment to queue.".into());
    }
    Ok(encoded)
}

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<QueuedMessage> {
    Ok(QueuedMessage {
        id: r.get(0)?,
        session_id: r.get(1)?,
        position: r.get(2)?,
        text: r.get(3)?,
        attachments: serde_json::from_str(&r.get::<_, String>(4)?).unwrap_or_else(|_| serde_json::json!([])),
        created_at: r.get(5)?,
        updated_at: r.get(6)?,
        unattended: r.get(7)?,
    })
}

const COLUMNS: &str = "id,session_id,position,text,attachments,created_at,updated_at,unattended";

pub(crate) fn list(store: &Store, session_id: Option<&str>) -> Result<Vec<QueuedMessage>> {
    let mut statement = store
        .db
        .prepare(&format!("SELECT {COLUMNS} FROM queued_messages WHERE ?1 IS NULL OR session_id=?1 ORDER BY session_id,position,created_at"))
        .map_err(|e| e.to_string())?;
    let rows = statement.query_map([session_id], row).map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())
}

fn get(store: &Store, id: &str) -> Result<QueuedMessage> {
    store
        .db
        .query_row(&format!("SELECT {COLUMNS} FROM queued_messages WHERE id=?1"), [id], row)
        .optional()
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "This queued message was already sent or removed.".into())
}

/// Queues a message on behalf of something other than the person at this Mac: every native
/// caller is a schedule, an agent tool, Connect or a bot, so the entry is unattended. The
/// desktop composer's own queue (`queue_add`) uses [`insert`] with its send's origin.
pub(crate) fn add(store: &Store, session_id: &str, text: &str, attachments: &serde_json::Value) -> Result<QueuedMessage> {
    insert(store, session_id, text, attachments, Origin::Unattended)
}

fn insert(store: &Store, session_id: &str, text: &str, attachments: &serde_json::Value, origin: Origin) -> Result<QueuedMessage> {
    store.session(session_id)?;
    let encoded = validate(text, attachments)?;
    let count: i64 = store.db.query_row("SELECT COUNT(*) FROM queued_messages WHERE session_id=?1", [session_id], |r| r.get(0)).map_err(|e| e.to_string())?;
    if count >= MAX_PER_TASK {
        return Err(format!("A task can queue up to {MAX_PER_TASK} messages."));
    }
    let id = crate::storage::id();
    let now = crate::storage::now();
    store
        .db
        .execute(
            "INSERT INTO queued_messages(id,session_id,position,text,attachments,created_at,updated_at,unattended) VALUES(?1,?2,(SELECT COALESCE(MAX(position),-1)+1 FROM queued_messages WHERE session_id=?2),?3,?4,?5,?5,?6)",
            params![id, session_id, text, encoded, now, origin.is_unattended()],
        )
        .map_err(|e| e.to_string())?;
    get(store, &id)
}

/// Rewrites an entry. `origin` is the editor's: an edit from anywhere but this Mac
/// (Connect) makes the entry unattended, and no edit makes an unattended entry attended.
pub(crate) fn update(store: &Store, id: &str, text: &str, attachments: &serde_json::Value, origin: Origin) -> Result<QueuedMessage> {
    let encoded = validate(text, attachments)?;
    let changed = store
        .db
        .execute("UPDATE queued_messages SET text=?2,attachments=?3,updated_at=?4,unattended=(unattended OR ?5) WHERE id=?1", params![id, text, encoded, crate::storage::now(), origin.is_unattended()])
        .map_err(|e| e.to_string())?;
    if changed == 0 {
        return Err("This queued message was already sent or removed.".into());
    }
    get(store, id)
}

pub(crate) fn remove(store: &Store, id: &str) -> Result<()> {
    store.db.execute("DELETE FROM queued_messages WHERE id=?1", [id]).map_err(|e| e.to_string())?;
    Ok(())
}

/// Reorders a task's queue to `ids`, which must name exactly its current entries.
pub(crate) fn reorder(store: &Store, session_id: &str, ids: &[String]) -> Result<Vec<QueuedMessage>> {
    let transaction = store.db.unchecked_transaction().map_err(|e| e.to_string())?;
    let mut current: Vec<String> = list(store, Some(session_id))?.into_iter().map(|entry| entry.id).collect();
    let mut requested = ids.to_vec();
    current.sort();
    requested.sort();
    if current != requested {
        return Err("The queue changed. Try reordering again.".into());
    }
    for (position, id) in ids.iter().enumerate() {
        store.db.execute("UPDATE queued_messages SET position=?2 WHERE id=?1", params![id, position as i64]).map_err(|e| e.to_string())?;
    }
    transaction.commit().map_err(|e| e.to_string())?;
    list(store, Some(session_id))
}

/// Removes and returns an entry for delivery, so it can only ever be sent once.
/// The entry's id and origin are recorded, so the `send_message` that delivers it (naming the
/// entry) keeps that origin (`turn_origin::send_origin`): the webview delivers queued entries
/// but never chooses their origin. A native drain that launches the entry itself calls
/// `turn_origin::delivered` straight after, so no record outlives it.
pub(crate) fn take(store: &Store, id: &str) -> Result<QueuedMessage> {
    let entry = withdraw(store, id)?;
    count_delivery(&entry.session_id, true);
    turn_origin::mark_taken(&entry.id, &entry.session_id, turn_origin::Origin::from_unattended(entry.unattended));
    Ok(entry)
}

/// `queue_restore`'s entry from the webview with its origin as native code recorded it.
fn with_native_origin(entry: QueuedMessage) -> QueuedMessage {
    let unattended = turn_origin::take_back(&entry.id);
    QueuedMessage { unattended, ..entry }
}

/// Removes and returns an entry without counting a queue delivery: a sender that queued an
/// entry and takes it straight back to send it itself (the run ended in between) is a direct
/// send, not the queue moving on.
pub(crate) fn withdraw(store: &Store, id: &str) -> Result<QueuedMessage> {
    let entry = get(store, id)?;
    remove(store, id)?;
    Ok(entry)
}

/// Round 22: removes an entry that left the queue for a run or on someone else's behalf (the
/// desktop's steer took it into the running turn, a shared channel stopped its assignment, an
/// agent removed it) and counts it like [`take`], so a phone's queue Undo held from before is
/// refused rather than putting an entry back into a queue that moved on. An entry already gone
/// is no error and counts nothing, as [`remove`]. The delete is one statement, so a racing
/// [`take`] and this never both count.
pub(crate) fn remove_delivered(store: &Store, id: &str) -> Result<()> {
    let session: Option<String> = store.db.query_row("DELETE FROM queued_messages WHERE id=?1 RETURNING session_id", [id], |row| row.get(0)).optional().map_err(|e| e.to_string())?;
    if let Some(session) = session {
        count_delivery(&session, true);
    }
    Ok(())
}

/// How many entries each task's queue has handed out for delivery since launch. Only
/// [`take`] and [`remove_delivered`] move it up and [`restore`] (a failed delivery) back down, so a prompt sent
/// straight to the task never does; PandaConnect's queue Undo compares it to refuse putting
/// an entry back once the queue moved on.
static DELIVERIES: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, u64>>> = std::sync::LazyLock::new(Default::default);

fn count_delivery(session_id: &str, delivered: bool) {
    // A poisoned lock still holds a usable map.
    let mut counts = DELIVERIES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let count = counts.entry(session_id.to_owned()).or_default();
    *count = if delivered { count.saturating_add(1) } else { count.saturating_sub(1) };
}

/// The number of entries [`take`] has delivered from the task's queue since launch.
pub(crate) fn deliveries(session_id: &str) -> u64 {
    DELIVERIES.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(session_id).copied().unwrap_or(0)
}

/// Puts a taken entry back at the front of its queue after a failed delivery, keeping
/// its id, text, attachments and creation time. The queue limit does not apply: the
/// entry already held its place. The [`take`] it undoes no longer counts as a delivery.
pub(crate) fn restore(store: &Store, entry: &QueuedMessage) -> Result<QueuedMessage> {
    let restored = reinsert(store, entry)?;
    count_delivery(&entry.session_id, false);
    Ok(restored)
}

/// Puts a removed (never taken) entry back at the front of its queue, as [`restore`] does,
/// without touching the delivery count: PandaConnect's queue Undo.
pub(crate) fn reinsert(store: &Store, entry: &QueuedMessage) -> Result<QueuedMessage> {
    store.session(&entry.session_id)?;
    let encoded = validate(&entry.text, &entry.attachments)?;
    store
        .db
        .execute(
            "INSERT INTO queued_messages(id,session_id,position,text,attachments,created_at,updated_at,unattended) VALUES(?1,?2,(SELECT COALESCE(MIN(position),1)-1 FROM queued_messages WHERE session_id=?2),?3,?4,?5,?6,?7)",
            params![entry.id, entry.session_id, entry.text, encoded, entry.created_at, crate::storage::now(), entry.unattended],
        )
        .map_err(|e| e.to_string())?;
    get(store, &entry.id)
}

#[tauri::command]
pub async fn queue_list(
    state: State<'_, AppState>,
    session_id: Option<String>,
) -> Result<Vec<QueuedMessage>> {
    let store = state.store.lock().map_err(|e| e.to_string())?;
    list(&store, session_id.as_deref())
}

/// The session's harness and folder when `text` types a command, for the typed-command guard.
fn guard_target(
    store: &Store,
    session_id: &str,
    text: &str,
) -> Result<Option<(String, std::path::PathBuf)>> {
    if crate::skill_manager::typed_command(text).is_none() {
        return Ok(None);
    }
    let session = store.session(session_id)?;
    let cwd = match session.worktree_path {
        Some(path) => path,
        None => store.project(&session.project_id)?.path,
    };
    Ok(Some((session.provider, cwd.into())))
}

/// Refuses a steered or queued message that types a switched-off skill, with the error a new
/// turn would get: a running agent's harness expands `/name` itself, past every other switch.
/// The switches and the installed-skill scan are read off the async runtime.
async fn refuse_switched_off_skill(state: &AppState, session_id: &str, text: &str) -> Result<()> {
    let target = guard_target(
        &*state.store.lock().map_err(|e| e.to_string())?,
        session_id,
        text,
    )?;
    let Some((provider, cwd)) = target else {
        return Ok(());
    };
    let (session_id, text) = (session_id.to_owned(), text.to_owned());
    crate::blocking(move || {
        crate::skill_manager::check_session_prompt(&session_id, &provider, &cwd, &text)
    })
    .await
}

#[tauri::command]
pub async fn queue_add(
    state: State<'_, AppState>,
    session_id: String,
    text: String,
    attachments: Option<serde_json::Value>,
    follow_up: Option<bool>,
    attended: Option<bool>,
) -> Result<QueuedMessage> {
    refuse_switched_off_skill(&state, &session_id, &text).await?;
    let store = state.store.lock().map_err(|e| e.to_string())?;
    // Attended only with `attended: true` (the composer's own queue); an automatic follow-up
    // takes its run's origin.
    let origin = turn_origin::send_origin(&session_id, None, follow_up, attended);
    insert(
        &store,
        &session_id,
        &text,
        &attachments.unwrap_or_else(|| serde_json::json!([])),
        origin,
    )
}

#[tauri::command]
pub async fn queue_update(
    state: State<'_, AppState>,
    id: String,
    text: String,
    attachments: Option<serde_json::Value>,
) -> Result<QueuedMessage> {
    if crate::skill_manager::typed_command(&text).is_some() {
        let session_id = get(&*state.store.lock().map_err(|e| e.to_string())?, &id)?.session_id;
        refuse_switched_off_skill(&state, &session_id, &text).await?;
    }
    let store = state.store.lock().map_err(|e| e.to_string())?;
    update(
        &store,
        &id,
        &text,
        &attachments.unwrap_or_else(|| serde_json::json!([])),
        Origin::Attended,
    )
}

#[tauri::command]
pub async fn queue_remove(state: State<'_, AppState>, id: String) -> Result<()> {
    let store = state.store.lock().map_err(|e| e.to_string())?;
    remove(&store, &id)
}

/// The desktop composer's steer of a queued entry: once the running turn took it, the entry
/// leaves the queue as a delivery ([`remove_delivered`]); otherwise like `queue_remove`.
#[tauri::command]
pub async fn queue_take_steered(state: State<'_, AppState>, id: String) -> Result<()> {
    let store = state.store.lock().map_err(|e| e.to_string())?;
    remove_delivered(&store, &id)
}

#[tauri::command]
pub async fn queue_reorder(state: State<'_, AppState>, session_id: String, ids: Vec<String>) -> Result<Vec<QueuedMessage>> {
    let store = state.store.lock().map_err(|e| e.to_string())?;
    reorder(&store, &session_id, &ids)
}

#[tauri::command]
pub async fn queue_take(state: State<'_, AppState>, id: String) -> Result<QueuedMessage> {
    let store = state.store.lock().map_err(|e| e.to_string())?;
    take(&store, &id)
}

#[tauri::command]
pub async fn queue_restore(state: State<'_, AppState>, entry: QueuedMessage) -> Result<QueuedMessage> {
    let store = state.store.lock().map_err(|e| e.to_string())?;
    restore(&store, &with_native_origin(entry))
}

/// Sends a message to the running agent without stopping it: into the current turn
/// where the harness allows (`mode: "live"`), otherwise as the next turn of the same
/// run (`"next-turn"`). Returns `{"steered":true,"id","mode"}`; `steer` agent events
/// with that id report `delivered`, or `failed` if the run ends first. On an error the
/// message should stay queued.
#[tauri::command]
pub async fn steer_task(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    session_id: String,
    text: String,
    queue_entry_id: Option<String>,
    attended: Option<bool>,
) -> Result<serde_json::Value> {
    let unattended = steer_unattended(&*state.store.lock().map_err(|e| e.to_string())?, &session_id, queue_entry_id.as_deref(), attended)?;
    steer_task_from(app, state, session_id, text, Origin::from_unattended(unattended)).await
}

/// A webview steer's origin: a queued entry's steer takes the entry's recorded origin, and is
/// unattended when steered into another task than the entry's; anything else is attended only
/// with `attended: true` (the desktop composer's own steer).
pub(crate) fn steer_unattended(store: &Store, session_id: &str, queue_entry_id: Option<&str>, attended: Option<bool>) -> Result<bool> {
    Ok(match queue_entry_id {
        Some(id) => {
            let entry = get(store, id)?;
            entry.unattended || entry.session_id != session_id
        }
        None => attended != Some(true),
    })
}

/// [`steer_task`] for any sender. Unattended text (an agent's `pandacode_steer_task`,
/// Connect's `task.steer`) is refused into a run whose host has computer tools, so it
/// can't ride an attended turn's computer access; the sender queues it instead.
pub(crate) async fn steer_task_from(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    session_id: String,
    text: String,
    origin: Origin,
) -> Result<serde_json::Value> {
    let text = text.trim().to_owned();
    if text.is_empty() {
        return Err("Write a message to steer with.".into());
    }
    // A task on another computer steers there and saves the message in its own history.
    if let Some(reply) = crate::remote::route(
        &app,
        &state,
        &session_id,
        "task.steer",
        serde_json::json!({"text": text}),
    )
    .await?
    {
        return Ok(reply);
    }
    refuse_switched_off_skill(&state, &session_id, &text).await?;
    let (id, reply) = {
        let agents = crate::run_requests::lock_agents(&state.agents).map_err(|e| e.to_string())?;
        let agent = agents
            .get(&session_id)
            .ok_or("The agent is not running; the message stays queued.")?;
        // Under the agents lock the run's computer mark was set under (at admission), so a
        // run being registered can't take the steer before its mark exists.
        refuse_unattended_into_computer_run(&session_id, origin)?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        let id = uuid::Uuid::new_v4().to_string();
        if origin.is_unattended() {
            turn_origin::steer_sent(&id, &session_id);
        }
        agent
            .send(RunInput::Steer {
                id: id.clone(),
                text: text.clone(),
                reply: tx,
            })
            .map_err(|_| {
                turn_origin::steer_abandoned(&id);
                "The agent has stopped.".to_string()
            })?;
        (id, rx)
    };
    let reply = await_steer(&id, reply, STEER_TIMEOUT).await?;
    // ponytail: saved on acceptance; a steer later reported `failed` stays in the transcript.
    state.store.lock().map_err(|e| e.to_string())?.message(&session_id, "user", &text)?;
    Ok(reply)
}

const STEER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// The run's answer to steer `id`. On a timeout or an error the sender keeps or re-queues its
/// own copy, so the steer is forgotten: a later `failed` must not queue it a second time.
async fn await_steer(id: &str, reply: tokio::sync::oneshot::Receiver<Result<serde_json::Value>>, timeout: std::time::Duration) -> Result<serde_json::Value> {
    let reply = tokio::time::timeout(timeout, reply)
        .await
        .map_err(|_| "The agent did not accept the message in time; it stays queued.".to_owned())
        .and_then(|reply| reply.map_err(|_| "The agent stopped before taking the message.".to_owned()))
        .and_then(|reply| reply);
    reply.inspect_err(|_| turn_origin::steer_abandoned(id))
}

const UNATTENDED_INTO_COMPUTER_RUN: &str = "Not delivered: this task can use computer tools, so unattended text can't be steered into it; use queue_message instead.";

pub(crate) fn refuse_unattended_into_computer_run(session_id: &str, origin: Origin) -> Result<()> {
    if origin.is_unattended() && turn_origin::has_computer_run(session_id) {
        return Err(UNATTENDED_INTO_COMPUTER_RUN.into());
    }
    Ok(())
}

/// Settles a run's `steer` event: an unattended steer the run did not take goes back to its
/// queue unattended here, and the event says `requeued: true` so the webview does not queue
/// it again (attended), or `lost: true` when the queue refused it. Returns whether it was queued.
pub(crate) fn settle_steer(store: &Store, event: &mut crate::providers::AgentEvent) -> bool {
    let Some(data) = event.data.as_mut().filter(|_| event.kind == "steer") else { return false };
    let (Some(id), Some(status)) = (data["id"].as_str(), data["status"].as_str()) else { return false };
    if status == "pending" {
        return false;
    }
    if !turn_origin::steer_settled(id) || status != "failed" {
        return false;
    }
    match add(store, &event.session_id, &event.text, &serde_json::json!([])) {
        Ok(_) => {
            data["requeued"] = true.into();
            true
        }
        Err(error) => {
            // The webview's own re-queue would make it attended, so it is reported lost instead.
            eprintln!("PandaCode: could not re-queue an unattended steer: {error}");
            data["lost"] = true.into();
            false
        }
    }
}

/// A refused steer as an agent reads it. The "stays queued" wording is the composer's, whose
/// message really does stay queued; an agent's message went nowhere, whichever host refused it.
pub(crate) fn steer_refusal(error: &str, instead: &str) -> String {
    if error.starts_with("Not delivered:") {
        return error.to_owned();
    }
    let error = error.trim_end_matches('.');
    let reason = error.strip_suffix("; the message stays queued").or_else(|| error.strip_suffix("; it stays queued")).unwrap_or(error);
    format!("Not delivered: {reason}. {instead}")
}

#[cfg(test)]
mod tests;
