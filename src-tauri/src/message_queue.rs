//! Durable per-task message queues. Messages typed while an agent works are stored
//! here and delivered in order at a settled team wake or once the run finishes.
//! The app holds a queue after a restart, failure or stop until the user resumes it.
//! Steering sends into the running turn where the harness supports it.

use crate::{providers::RunInput, storage::Store, turn_origin::{self, Origin}, AppState, Result};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex, PoisonError},
};
use tauri::{Emitter, State};

const MAX_PER_TASK: i64 = 50;
const MAX_ATTACHMENTS: usize = 1024 * 1024;

#[derive(Default)]
struct HoldState {
    // Allocate event sequence numbers in the same critical section as the hold change.
    seq: u64,
    holds: HashMap<String, String>,
}

static HELD_QUEUES: LazyLock<Mutex<HoldState>> = LazyLock::new(Default::default);

pub(crate) fn normalize_hold_reason(reason: Option<&str>) -> &str {
    match reason {
        Some(reason @ ("stopped" | "failed" | "limited" | "restart" | "reset")) => reason,
        _ => "stopped",
    }
}

pub fn set_queue_hold_state(session_id: &str, held: bool, reason: Option<&str>) -> u64 {
    let mut state = HELD_QUEUES.lock().unwrap_or_else(PoisonError::into_inner);
    if held {
        state.holds.insert(session_id.to_owned(), normalize_hold_reason(reason).to_owned());
    } else {
        state.holds.remove(session_id);
    }
    state.seq += 1;
    state.seq
}

pub fn transition_queue_hold_reason(session_id: &str, from: &str, to: &str) -> Option<u64> {
    let mut state = HELD_QUEUES.lock().unwrap_or_else(PoisonError::into_inner);
    let current = state.holds.get_mut(session_id)?;
    let to = normalize_hold_reason(Some(to));
    if current != from || current == to {
        return None;
    }
    *current = to.to_owned();
    state.seq += 1;
    Some(state.seq)
}

pub fn clear_queue_hold_if(session_id: &str, reasons: &[&str]) -> Option<u64> {
    let mut state = HELD_QUEUES.lock().unwrap_or_else(PoisonError::into_inner);
    let current = state.holds.get(session_id)?;
    if !reasons.contains(&current.as_str()) {
        return None;
    }
    state.holds.remove(session_id);
    state.seq += 1;
    Some(state.seq)
}

pub fn hold_queue_if_unheld(session_id: &str, reason: &str) -> Option<u64> {
    let mut state = HELD_QUEUES.lock().unwrap_or_else(PoisonError::into_inner);
    if state.holds.contains_key(session_id) {
        return None;
    }
    state.holds.insert(session_id.to_owned(), normalize_hold_reason(Some(reason)).to_owned());
    state.seq += 1;
    Some(state.seq)
}

#[allow(dead_code)]
pub fn set_queue_held(session_id: &str, held: bool) {
    set_queue_hold_state(session_id, held, None);
}

pub fn is_queue_held(session_id: &str) -> bool {
    HELD_QUEUES.lock().unwrap_or_else(PoisonError::into_inner).holds.contains_key(session_id)
}

#[allow(dead_code)]
pub fn queue_hold_reason(session_id: &str) -> Option<String> {
    HELD_QUEUES.lock().unwrap_or_else(PoisonError::into_inner).holds.get(session_id).cloned()
}

pub fn queue_holds_snapshot() -> HashMap<String, String> {
    HELD_QUEUES.lock().unwrap_or_else(PoisonError::into_inner).holds.clone()
}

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
    /// Meant for another computer, so nothing sends it here by itself ([`Store::queue_elsewhere`] when it was
    /// read). The window only shows it.
    #[serde(default)]
    pub elsewhere: bool,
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
        elsewhere: r.get(8)?,
    })
}

use crate::storage::QUEUED_COLUMNS as COLUMNS;

pub(crate) fn list(store: &Store, session_id: Option<&str>) -> Result<Vec<QueuedMessage>> {
    // One statement per shape, so a task's queue reads `queued_messages_session`.
    let filter = if session_id.is_some() { "session_id=?1" } else { "?1 IS NULL" };
    let mut statement = store
        .db
        .prepare_cached(&format!("SELECT {COLUMNS} FROM queued_messages WHERE {filter} ORDER BY session_id,position,created_at"))
        .map_err(|e| e.to_string())?;
    let rows = statement.query_map([session_id], row).map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())
}

fn get(store: &Store, id: &str) -> Result<QueuedMessage> {
    store
        .db
        .prepare_cached(&format!("SELECT {COLUMNS} FROM queued_messages WHERE id=?1"))
        .and_then(|mut query| query.query_row([id], row).optional())
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "This queued message was already sent or removed.".into())
}

/// Queues a message on behalf of something other than the person at this Mac: every native
/// caller is a schedule, an agent tool, Connect or a bot, so the entry is unattended. The
/// desktop composer's own queue (`queue_add`) uses [`insert`] with its send's origin.
pub(crate) fn add(store: &Store, session_id: &str, text: &str, attachments: &serde_json::Value) -> Result<QueuedMessage> {
    insert(store, session_id, text, attachments, Origin::Unattended)
}

pub(crate) fn insert(store: &Store, session_id: &str, text: &str, attachments: &serde_json::Value, origin: Origin) -> Result<QueuedMessage> {
    store.require_session(session_id)?;
    let encoded = validate(text, attachments)?;
    let count: i64 = store.db.prepare_cached("SELECT COUNT(*) FROM queued_messages WHERE session_id=?1").and_then(|mut query| query.query_row([session_id], |r| r.get(0))).map_err(|e| e.to_string())?;
    if count >= MAX_PER_TASK {
        return Err(format!("A task can queue up to {MAX_PER_TASK} messages."));
    }
    let id = crate::storage::id();
    let now = crate::storage::now();
    store
        .db
        .prepare_cached(
            "INSERT INTO queued_messages(id,session_id,position,text,attachments,created_at,updated_at,unattended) VALUES(?1,?2,(SELECT COALESCE(MAX(position),-1)+1 FROM queued_messages WHERE session_id=?2),?3,?4,?5,?5,?6)",
        )
        .and_then(|mut insert| insert.execute(params![id, session_id, text, encoded, now, origin.is_unattended()]))
        .map_err(|e| e.to_string())?;
    get(store, &id)
}

/// Rewrites an entry. `origin` is the editor's: an edit from anywhere but this Mac
/// (Connect) makes the entry unattended, and no edit makes an unattended entry attended.
/// An edit's origin: only the window's own (`attended: true`) is attended; a web tab's
/// (`attended: false`) or a caller that sends no flag is not, as at every other entry point.
fn edit_origin(attended: Option<bool>) -> Origin {
    Origin::from_unattended(attended != Some(true))
}

pub(crate) fn update(store: &Store, id: &str, text: &str, attachments: &serde_json::Value, origin: Origin) -> Result<QueuedMessage> {
    let encoded = validate(text, attachments)?;
    let changed = store
        .db
        .prepare_cached("UPDATE queued_messages SET text=?2,attachments=?3,updated_at=?4,unattended=(unattended OR ?5) WHERE id=?1")
        .and_then(|mut update| update.execute(params![id, text, encoded, crate::storage::now(), origin.is_unattended()]))
        .map_err(|e| e.to_string())?;
    if changed == 0 {
        return Err("This queued message was already sent or removed.".into());
    }
    get(store, id)
}

pub(crate) fn remove(store: &Store, id: &str) -> Result<()> {
    store.db.prepare_cached("DELETE FROM queued_messages WHERE id=?1").and_then(|mut delete| delete.execute([id])).map_err(|e| e.to_string())?;
    Ok(())
}

/// Reorders a task's queue to `ids`, which must name exactly its current entries.
pub(crate) fn reorder(store: &Store, session_id: &str, ids: &[String]) -> Result<Vec<QueuedMessage>> {
    // The membership check reads before the updates write, so take the write lock up front.
    store.in_transaction_immediate(|| {
        let mut current: Vec<String> = list(store, Some(session_id))?.into_iter().map(|entry| entry.id).collect();
        let mut requested = ids.to_vec();
        current.sort();
        requested.sort();
        if current != requested {
            return Err("The queue changed. Try reordering again.".into());
        }
        let mut update = store.db.prepare_cached("UPDATE queued_messages SET position=?2 WHERE id=?1").map_err(|e| e.to_string())?;
        for (position, id) in ids.iter().enumerate() {
            update.execute(params![id, position as i64]).map_err(|e| e.to_string())?;
        }
        Ok(())
    })?;
    list(store, Some(session_id))
}

/// Gives `to` everything `from` has queued, after its own entries, so each is in exactly one queue
/// whatever fails. They become unattended: `to` runs on another computer, where nothing sent from here
/// may count as typed at this one. Call it inside a transaction.
pub(crate) fn move_entries(db: &rusqlite::Connection, from: &str, to: &str) -> Result<()> {
    if from == to {
        return Ok(());
    }
    let position = |sql: &str, id: &str| db.query_row(sql, [id], |r| r.get::<_, i64>(0)).map_err(|e| e.to_string());
    let next = position("SELECT COALESCE(MAX(position),-1)+1 FROM queued_messages WHERE session_id=?1", to)?;
    let first = position("SELECT COALESCE(MIN(position),0) FROM queued_messages WHERE session_id=?1", from)?;
    db.execute("UPDATE queued_messages SET session_id=?2,position=position+?3,unattended=1 WHERE session_id=?1", params![from, to, next - first]).map_err(|e| e.to_string())?;
    Ok(())
}

/// [`move_entries`] for the window: only to a task on another computer, and only when native state
/// proves `from` is the draft linked to `to` (either a persisted link with no local user messages,
/// or `pending_link` from an active pending start). `to`'s queue afterwards.
pub(crate) fn move_to_mirror_with(store: &Store, from: &str, to: &str, pending_link: bool) -> Result<Vec<QueuedMessage>> {
    store.in_transaction_immediate(|| {
        if store.session(to)?.remote_device.is_none() {
            return Err("Queued messages only move to a task on another computer.".into());
        }
        if from != to {
            let linked = store.draft_linked_to_mirror(from, to)? || (pending_link && store.draft_pending_for_mirror(from, to)?);
            if !linked {
                return Err("Queued messages only move from the draft that started that remote task.".into());
            }
        }
        move_entries(&store.db, from, to)?;
        list(store, Some(to))
    })
}

/// [`move_to_mirror_with`] for persisted draft-to-mirror links (no in-flight start required).
#[cfg(test)]
pub(crate) fn move_to_mirror(store: &Store, from: &str, to: &str) -> Result<Vec<QueuedMessage>> {
    move_to_mirror_with(store, from, to, false)
}

/// The id another computer knows this entry's message by, the same on every retry. An edit makes it
/// another message: the host may have run the old one already.
pub(crate) fn send_id(id: &str, digest: turn_origin::Digest) -> String {
    let digest: String = digest.iter().take(8).map(|byte| format!("{byte:02x}")).collect();
    format!("{id}.{digest}")
}

pub(crate) fn entry_send_id(entry: &QueuedMessage) -> String {
    send_id(&entry.id, turn_origin::entry_digest(&entry.text, &entry.attachments))
}

/// Removes and returns an entry for delivery, so it can only ever be sent once.
/// The entry's id and origin are recorded, so the `send_message` that delivers it (naming the
/// entry) keeps that origin (`turn_origin::send_origin`): the webview delivers queued entries
/// but never chooses their origin. A native drain that launches the entry itself calls
/// `turn_origin::delivered` straight after, so no record outlives it.
pub(crate) fn take(store: &Store, id: &str) -> Result<QueuedMessage> {
    let entry = withdraw(store, id)?;
    record_deliveries(&entry.session_id, 1);
    let digest = turn_origin::entry_digest(&entry.text, &entry.attachments);
    turn_origin::mark_taken(&entry.id, &entry.session_id, digest, turn_origin::Origin::from_unattended(entry.unattended));
    Ok(entry)
}

const STARTING_ELSEWHERE: &str = "This task is still starting on another computer; the message stays queued.";

fn elsewhere_error(store: &Store, session_id: &str) -> Result<String> {
    // Its task was made there: the window's Run on this computer is refused too, a message in the task is not.
    Ok(if store.queue_linked(session_id)? {
        "This message was meant for a task on another computer and was not sent. Send a message in this task to run it here, or remove it."
    } else {
        "This message was meant for another computer and was not sent. Choose Run on this computer, or remove it."
    }.into())
}

/// [`take`] for the window, unless its start is pending (`is_starting`) or the entry is for another
/// computer ([`Store::queue_elsewhere`]), all checked and deleted in one write transaction. `resume`:
/// the user asked for it to run here (Resume, Send now).
pub(crate) fn take_here_if(store: &Store, id: &str, resume: bool, is_starting: impl FnOnce(&str) -> bool) -> Result<QueuedMessage> {
    let entry = store.in_transaction_immediate(|| {
        let entry = get(store, id)?;
        if is_starting(&entry.session_id) {
            return Err(STARTING_ELSEWHERE.into());
        }
        if resume {
            store.run_queue_here(&entry.session_id)?;
        }
        if store.queue_elsewhere(&entry.session_id)? {
            return Err(elsewhere_error(store, &entry.session_id)?);
        }
        store
            .db
            .prepare_cached(&format!("DELETE FROM queued_messages WHERE id=?1 RETURNING {COLUMNS}"))
            .and_then(|mut delete| delete_returning(&mut delete, id, row))
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "This queued message was already sent or removed.".into())
    })?;
    record_deliveries(&entry.session_id, 1);
    let digest = turn_origin::entry_digest(&entry.text, &entry.attachments);
    turn_origin::mark_taken(&entry.id, &entry.session_id, digest, turn_origin::Origin::from_unattended(entry.unattended));
    Ok(entry)
}

/// [`take_here_if`] when no in-memory start guard applies.
#[cfg(test)]
pub(crate) fn take_here(store: &Store, id: &str, resume: bool) -> Result<QueuedMessage> {
    take_here_if(store, id, resume, |_| false)
}

/// [`remove_delivered`] for `queue_take_steered`: refuses entries belonging to a pending remote
/// start or a queue meant for another computer, atomically inside one write transaction.
pub(crate) fn remove_steered_here(store: &Store, id: &str, is_starting: impl FnOnce(&str) -> bool) -> Result<Option<String>> {
    let session: Option<String> = store.in_transaction_immediate(|| {
        let Some(entry) = store
            .db
            .prepare_cached(&format!("SELECT {COLUMNS} FROM queued_messages WHERE id=?1"))
            .and_then(|mut query| query.query_row([id], row).optional())
            .map_err(|e| e.to_string())?
        else {
            return Ok(None);
        };
        if is_starting(&entry.session_id) {
            return Err(STARTING_ELSEWHERE.into());
        }
        if entry.elsewhere {
            return Err(elsewhere_error(store, &entry.session_id)?);
        }
        store
            .db
            .prepare_cached("DELETE FROM queued_messages WHERE id=?1 RETURNING session_id")
            .and_then(|mut delete| delete_returning(&mut delete, id, |row| row.get(0)))
            .map_err(|e| e.to_string())
    })?;
    if let Some(session) = &session {
        record_deliveries(session, 1);
    }
    Ok(session)
}

/// `queue_restore`'s entry from the webview with its origin as native code recorded it: an
/// entry restored to another task or with other text or attachments than [`take`] handed out,
/// or from a web access tab (`attended: false`), is unattended.
fn with_native_origin(entry: QueuedMessage, attended: Option<bool>) -> QueuedMessage {
    let digest = turn_origin::entry_digest(&entry.text, &entry.attachments);
    let unattended = turn_origin::take_back(&entry.id, &entry.session_id, digest) || attended == Some(false);
    QueuedMessage { unattended, ..entry }
}

/// Takes the ready prefix in queue order. The caller records the delivery in the same
/// transaction and updates the in-memory delivery count once the transaction commits.
pub(crate) fn take_all_ready(
    transaction: &rusqlite::Transaction<'_>,
    session_id: &str,
    mut ready: impl FnMut(&QueuedMessage) -> bool,
) -> Result<Vec<QueuedMessage>> {
    if is_queue_held(session_id) {
        return Ok(Vec::new());
    }
    let blocked: bool = transaction.query_row(
        "SELECT archived OR (limited_at IS NOT NULL AND COALESCE(limited_until > ?2, 1)) FROM sessions WHERE id=?1",
        params![session_id, crate::storage::now()],
        |row| row.get(0),
    ).map_err(|e| e.to_string())?;
    if blocked {
        return Ok(Vec::new());
    }
    let mut entries = Vec::new();
    {
        let mut statement = transaction.prepare(&format!("SELECT {COLUMNS} FROM queued_messages WHERE session_id=?1 ORDER BY position,created_at")).map_err(|e| e.to_string())?;
        let rows = statement.query_map([session_id], row).map_err(|e| e.to_string())?;
        for entry in rows {
            let entry = entry.map_err(|e| e.to_string())?;
            // Meant for another computer: a wake here never takes it ([`Store::queue_elsewhere`]).
            if entry.elsewhere || !ready(&entry) {
                break;
            }
            entries.push(entry);
        }
    }
    let mut delete = transaction.prepare_cached("DELETE FROM queued_messages WHERE id=?1").map_err(|e| e.to_string())?;
    for entry in &entries {
        delete.execute([&entry.id]).map_err(|e| e.to_string())?;
    }
    Ok(entries)
}

/// Removes and returns an entry without counting a queue delivery: a sender that queued an
/// entry and takes it straight back to send it itself (the run ended in between) is a direct
/// send, not the queue moving on.
pub(crate) fn withdraw(store: &Store, id: &str) -> Result<QueuedMessage> {
    store.in_transaction_immediate(|| {
        store
            .db
            .prepare_cached(&format!("DELETE FROM queued_messages WHERE id=?1 RETURNING {COLUMNS}"))
            .and_then(|mut delete| delete_returning(&mut delete, id, row))
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "This queued message was already sent or removed.".into())
    })
}

/// Round 22: removes an entry that left the queue for a run or on someone else's behalf (the
/// desktop's steer took it into the running turn, a shared channel stopped its assignment, an
/// agent removed it) and counts it like [`take`], so a phone's queue Undo held from before is
/// refused rather than putting an entry back into a queue that moved on. An entry already gone
/// is no error and counts nothing, as [`remove`]. The delete is one statement, so a racing
/// [`take`] and this never both count.
pub(crate) fn remove_delivered(store: &Store, id: &str) -> Result<()> {
    let session: Option<String> = store.in_transaction_immediate(|| {
        store
            .db
            .prepare_cached("DELETE FROM queued_messages WHERE id=?1 RETURNING session_id")
            .and_then(|mut delete| delete_returning(&mut delete, id, |row| row.get(0)))
            .map_err(|e| e.to_string())
    })?;
    if let Some(session) = session {
        record_deliveries(&session, 1);
    }
    Ok(())
}

fn delete_returning<T>(
    delete: &mut rusqlite::Statement<'_>,
    id: &str,
    read: impl FnOnce(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> rusqlite::Result<Option<T>> {
    let mut rows = delete.query([id])?;
    let entry = rows.next()?.map(read).transpose()?;
    // Finish the statement and propagate any error before committing the transaction.
    while rows.next()?.is_some() {}
    Ok(entry)
}

/// How many entries each task's queue has handed out for delivery since launch. Taking queued
/// entries for delivery moves it up and [`restore`] (a failed delivery) moves it back down, so a prompt sent
/// straight to the task never does; PandaConnect's queue Undo compares it to refuse putting
/// an entry back once the queue moved on.
static DELIVERIES: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, u64>>> = std::sync::LazyLock::new(Default::default);

pub(crate) fn record_deliveries(session_id: &str, change: i64) {
    // A poisoned lock still holds a usable map.
    let mut counts = DELIVERIES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let count = counts.entry(session_id.to_owned()).or_default();
    *count = count.saturating_add_signed(change);
}

/// The number of entries delivered from the task's queue since launch.
pub(crate) fn deliveries(session_id: &str) -> u64 {
    DELIVERIES.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(session_id).copied().unwrap_or(0)
}

/// Puts a taken entry back at the front of its queue after a failed delivery, keeping
/// its id, text, attachments and creation time. The queue limit does not apply: the
/// entry already held its place. The [`take`] it undoes no longer counts as a delivery.
pub(crate) fn restore(store: &Store, entry: &QueuedMessage) -> Result<QueuedMessage> {
    let restored = reinsert(store, entry)?;
    record_deliveries(&entry.session_id, -1);
    Ok(restored)
}

/// Puts a removed (never taken) entry back at the front of its queue, as [`restore`] does,
/// without touching the delivery count: PandaConnect's queue Undo.
pub(crate) fn reinsert(store: &Store, entry: &QueuedMessage) -> Result<QueuedMessage> {
    store.require_session(&entry.session_id)?;
    let encoded = validate(&entry.text, &entry.attachments)?;
    store
        .db
        .prepare_cached(
            "INSERT INTO queued_messages(id,session_id,position,text,attachments,created_at,updated_at,unattended) VALUES(?1,?2,(SELECT COALESCE(MIN(position),1)-1 FROM queued_messages WHERE session_id=?2),?3,?4,?5,?6,?7)",
        )
        .and_then(|mut insert| insert.execute(params![entry.id, entry.session_id, entry.text, encoded, entry.created_at, crate::storage::now(), entry.unattended]))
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

#[tauri::command]
pub async fn queue_holds() -> Result<HashMap<String, String>> {
    Ok(queue_holds_snapshot())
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
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    session_id: String,
    text: String,
    attachments: Option<serde_json::Value>,
    follow_up: Option<bool>,
    attended: Option<bool>,
) -> Result<QueuedMessage> {
    refuse_switched_off_skill(&state, &session_id, &text).await?;
    let entry = {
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
        )?
    };
    let _ = app.emit("queue-changed", serde_json::json!({ "sessionId": session_id }));
    crate::headless::queue_changed(&app, &session_id);
    Ok(entry)
}

#[tauri::command]
pub async fn queue_update(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: String,
    text: String,
    attachments: Option<serde_json::Value>,
    attended: Option<bool>,
) -> Result<QueuedMessage> {
    if crate::skill_manager::typed_command(&text).is_some() {
        let session_id = get(&*state.store.lock().map_err(|e| e.to_string())?, &id)?.session_id;
        refuse_switched_off_skill(&state, &session_id, &text).await?;
    }
    let entry = {
        let store = state.store.lock().map_err(|e| e.to_string())?;
        update(&store, &id, &text, &attachments.unwrap_or_else(|| serde_json::json!([])), edit_origin(attended))?
    };
    let _ = app.emit("queue-changed", serde_json::json!({ "sessionId": entry.session_id }));
    Ok(entry)
}

#[tauri::command]
pub async fn queue_remove(app: tauri::AppHandle, state: State<'_, AppState>, id: String) -> Result<()> {
    let session_id = {
        let store = state.store.lock().map_err(|e| e.to_string())?;
        let session_id = get(&store, &id).ok().map(|e| e.session_id);
        remove(&store, &id)?;
        session_id
    };
    if let Some(session_id) = session_id {
        let _ = app.emit("queue-changed", serde_json::json!({ "sessionId": session_id }));
    }
    Ok(())
}

/// The desktop composer's steer of a queued entry: once the running turn took it, the entry
/// leaves the queue as a delivery ([`remove_steered_here`]); otherwise like `queue_remove`.
#[tauri::command]
pub async fn queue_take_steered(app: tauri::AppHandle, state: State<'_, AppState>, id: String) -> Result<()> {
    let session_id = crate::remote::mirror::starts::with_viewer(&app, |viewer| {
        let store = state.store.lock().map_err(|e| e.to_string())?;
        remove_steered_here(&store, &id, |session_id| viewer.starting(session_id))
    })?;
    if let Some(session_id) = session_id {
        let _ = app.emit("queue-changed", serde_json::json!({ "sessionId": session_id }));
    }
    Ok(())
}

#[tauri::command]
pub async fn queue_reorder(app: tauri::AppHandle, state: State<'_, AppState>, session_id: String, ids: Vec<String>) -> Result<Vec<QueuedMessage>> {
    let entries = {
        let store = state.store.lock().map_err(|e| e.to_string())?;
        reorder(&store, &session_id, &ids)?
    };
    let _ = app.emit("queue-changed", serde_json::json!({ "sessionId": session_id }));
    Ok(entries)
}

/// Moves the follow-ups typed while a start ran to the row it made, in one transaction.
#[tauri::command]
pub async fn queue_move(app: tauri::AppHandle, state: State<'_, AppState>, from: String, to: String) -> Result<Vec<QueuedMessage>> {
    let entries = crate::remote::mirror::starts::with_viewer(&app, |viewer| {
        let pending_link = viewer.links(&from, &to);
        let store = state.store.lock().map_err(|e| e.to_string())?;
        move_to_mirror_with(&store, &from, &to, pending_link)
    })?;
    for id in [&from, &to] {
        let _ = app.emit("queue-changed", serde_json::json!({ "sessionId": id }));
    }
    crate::headless::queue_changed(&app, &to);
    Ok(entries)
}

#[tauri::command]
pub async fn queue_take(app: tauri::AppHandle, state: State<'_, AppState>, id: String, resume: Option<bool>) -> Result<QueuedMessage> {
    // Another page may not know the start: its follow-ups are for the other computer.
    let entry = crate::remote::mirror::starts::with_viewer(&app, |viewer| {
        let store = state.store.lock().map_err(|e| e.to_string())?;
        take_here_if(&store, &id, resume == Some(true), |session_id| viewer.starting(session_id))
    })?;
    let _ = app.emit("queue-changed", serde_json::json!({ "sessionId": entry.session_id }));
    Ok(entry)
}

#[tauri::command]
pub async fn queue_restore(app: tauri::AppHandle, state: State<'_, AppState>, entry: QueuedMessage, attended: Option<bool>) -> Result<QueuedMessage> {
    let restored = {
        let store = state.store.lock().map_err(|e| e.to_string())?;
        restore(&store, &with_native_origin(entry, attended))?
    };
    let _ = app.emit("queue-changed", serde_json::json!({ "sessionId": restored.session_id }));
    Ok(restored)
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
    if crate::remote::mirror::starts::starting(&app, &session_id) {
        return Err(STARTING_ELSEWHERE.into());
    }
    let unattended = steer_unattended(&*state.store.lock().map_err(|e| e.to_string())?, &session_id, queue_entry_id.as_deref(), attended)?;
    if let Some(reply) = steer_entry_there(&app, &state, &session_id, &text, queue_entry_id.as_deref()).await? {
        return Ok(reply);
    }
    steer_task_from(app, state, session_id, text, Origin::from_unattended(unattended)).await
}

/// Validates that queued entry `id` belongs to `session_id` and returns its host send id.
pub(crate) fn steer_entry_send_id(store: &Store, session_id: &str, id: &str) -> Result<String> {
    let entry = get(store, id)?;
    if entry.session_id != session_id {
        return Err("This queued message belongs to another task.".into());
    }
    Ok(entry_send_id(&entry))
}

/// Steers a queued entry into a task on another computer under the entry's own send id: if the reply is
/// lost and the entry is sent later, the host still runs it once. None for a task that runs here.
async fn steer_entry_there(app: &tauri::AppHandle, state: &AppState, session_id: &str, text: &str, queue_entry_id: Option<&str>) -> Result<Option<serde_json::Value>> {
    let (Some(id), text) = (queue_entry_id, text.trim()) else { return Ok(None) };
    if text.is_empty() {
        return Ok(None);
    }
    let queued = steer_entry_send_id(&*state.store.lock().map_err(|e| e.to_string())?, session_id, id)?;
    crate::remote::mirror::sends::route_once(app, state, session_id, "task.steer", serde_json::json!({"text": text}), Some(&queued)).await
}

/// A webview steer's origin: a queued entry's steer takes the entry's recorded origin, and is
/// unattended when steered into another task than the entry's; anything else is attended only
/// with `attended: true` (the desktop composer's own steer). `attended: false` (a web tab's) is
/// always unattended.
pub(crate) fn steer_unattended(store: &Store, session_id: &str, queue_entry_id: Option<&str>, attended: Option<bool>) -> Result<bool> {
    Ok(attended == Some(false) || match queue_entry_id {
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
    let _mode_gate = crate::task_mode_gate::write();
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
#[cfg(test)]
mod origin_tests;
