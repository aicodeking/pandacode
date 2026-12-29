//! Durable per-task message queues. Messages typed while an agent works are stored
//! here and delivered in order at a settled team wake or once the run finishes.
//! The app holds a queue after a restart, failure or stop until the user resumes it.
//! Steering sends into the running turn where the harness supports it.

use crate::{providers::RunInput, storage::Store, turn_origin::{self, Origin}, AppState, Result};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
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
    /// Queues held only because entries were given back (`hold_returned`), until their hold changes.
    returned: HashSet<String>,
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
    state.returned.remove(session_id);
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
    state.returned.remove(session_id);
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
    state.returned.remove(session_id);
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

/// Entries of `restored_queue` this process has held its queue for.
static RETURNED: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

#[cfg(test)]
pub(crate) fn forget_returned(id: &str) {
    RETURNED.lock().unwrap().remove(id);
}

/// Holds the queue of an entry a killed process or a restored copy left (`restored_queue`).
/// The hold's seq when this holds it now.
pub(crate) fn hold_returned(id: &str, session_id: &str) -> Option<u64> {
    RETURNED.lock().unwrap_or_else(PoisonError::into_inner).insert(id.to_owned());
    let mut state = HELD_QUEUES.lock().unwrap_or_else(PoisonError::into_inner);
    // A queue held for another reason (the user stopped it) stays theirs to resume. The desktop
    // page's "restart" is no such reason: it goes by itself with the entries the page knew.
    if state.holds.get(session_id).is_some_and(|reason| reason != "restart") {
        return None;
    }
    state.holds.insert(session_id.to_owned(), "stopped".to_owned());
    state.returned.insert(session_id.to_owned());
    state.seq += 1;
    Some(state.seq)
}

/// The page's own release of its "restart" hold (`set_queue_hold`): `Ok` with the release's seq, or
/// `Err` with a new seq for the hold of a queue held for given-back entries, which stays. Checked and
/// freed under one lock: a phone's Undo in between would lose the hold it just made.
pub(crate) fn release_settled(session_id: &str) -> std::result::Result<u64, u64> {
    let mut state = HELD_QUEUES.lock().unwrap_or_else(PoisonError::into_inner);
    state.seq += 1;
    if state.returned.contains(session_id) {
        return Err(state.seq);
    }
    state.holds.remove(session_id);
    Ok(state.seq)
}

/// Whether `id` is listed in `restored_queue`. Ask before removing it, which takes the row along.
pub(crate) fn is_returned(store: &Store, id: &str) -> bool {
    !steering(id) && store.db.prepare_cached("SELECT EXISTS(SELECT 1 FROM restored_queue WHERE id=?1)")
        .and_then(|mut query| query.query_row([id], |row| row.get(0)))
        .unwrap_or(false)
}

/// Lists a given-back entry that a phone's Undo put back as given back again. The caller holds
/// its queue again ([`hold_returned`]).
pub(crate) fn mark_returned(store: &Store, id: &str) -> Result<()> {
    store.db.execute_batch(crate::storage::backup::RESTORED_QUEUE).map_err(|e| e.to_string())?;
    store.db.execute("INSERT OR IGNORE INTO restored_queue VALUES(?1)", [id]).map(drop).map_err(|e| e.to_string())
}

/// Entries this process listed in `restored_queue` itself, for the time a running agent may have
/// them before the queue knows ([`mark_steered`]). Here they are ordinary entries; only the next
/// start, after a kill, finds them given back.
static STEERING: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

pub(crate) fn steering(id: &str) -> bool {
    STEERING.lock().unwrap_or_else(PoisonError::into_inner).contains(id)
}

// A steer can also use an entry that already had a recovery mark, or has no tracker.
static IN_FLIGHT: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

struct SteerGuard(String);

impl SteerGuard {
    fn start(id: String) -> Result<Self> {
        if !IN_FLIGHT
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id.clone())
        {
            return Err("This message is already being steered.".into());
        }
        Ok(Self(id))
    }
}

impl Drop for SteerGuard {
    fn drop(&mut self) {
        STEERING.lock().unwrap_or_else(PoisonError::into_inner).remove(&self.0);
        IN_FLIGHT
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.0);
    }
}

// Both steer checks need an attachment-free entry. Normalize legacy empty JSON values.
fn steer_entry(store: &Store, id: &str) -> Result<Option<(String, bool)>> {
    store.db.query_row(
        "SELECT text, COALESCE(json(attachments),'[]') NOT IN ('[]','null') FROM queued_messages WHERE id=?1",
        [id], |row| Ok((row.get(0)?, row.get(1)?)),
    ).optional().map_err(|e| e.to_string())
}

/// Lists an entry in `restored_queue` before an agent gets it as a steer. [`save_steer`] deletes the
/// entry and the mark with it; a kill in between leaves both, so the message comes back held and
/// is not sent again. False when it was listed already, or cannot be (a newer schema gets no table).
fn mark_steered(store: &Store, id: &str, text: &str) -> Result<bool> {
    // The page may still have the text from before a phone edit. SteerGuard blocks
    // further edits from this check until the agent accepts or refuses the steer.
    let (current, attached) = steer_entry(store, id)?.ok_or("This queued message was already sent or removed.")?;
    if current.trim() != text || attached {
        return Err("This queued message was changed. Check it and steer it again.".into());
    }
    if !store.trackers_usable {
        return Ok(false);
    }
    store.db.execute_batch(crate::storage::backup::RESTORED_QUEUE).map_err(|e| e.to_string())?;
    let marked = store.db.execute("INSERT OR IGNORE INTO restored_queue SELECT id FROM queued_messages WHERE id=?1", [id]).map_err(|e| e.to_string())? > 0;
    if marked {
        STEERING.lock().unwrap_or_else(PoisonError::into_inner).insert(id.to_owned());
    }
    Ok(marked)
}

/// Undoes [`mark_steered`] for a steer that did not go: the entry is an ordinary one again.
fn unmark_steered(store: &Store, id: &str) -> Result<()> {
    store.db.execute("DELETE FROM restored_queue WHERE id=?1", [id]).map_err(|e| e.to_string())?;
    STEERING.lock().unwrap_or_else(PoisonError::into_inner).remove(id);
    Ok(())
}

/// `serve` only, which has no page to resume a queue (the desktop's page decides itself): frees a
/// queue held for returned entries once none of them is left in it. Ordinary entries may then go.
pub(crate) fn release_returned_on_remove(store: &Store, session_id: &str, serve: bool) -> Option<u64> {
    if !serve {
        return None;
    }
    // One that is still on its way back counts as well.
    if !crate::live_checkpoint::stranded(&store.db, session_id).is_ok_and(|ids| ids.is_empty()) {
        return None;
    }
    let left = store.db.prepare_cached("SELECT r.id FROM restored_queue r JOIN queued_messages q ON q.id=r.id WHERE q.session_id=?1")
        .and_then(|mut query| query.query_map([session_id], |row| row.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>());
    if left.map_or(true, |ids| ids.iter().any(|id| !steering(id))) { None } else { release_returned(session_id) }
}

/// `serve` only: a person's own send in the thread frees a queue held for returned entries, as
/// the desktop page does, so they follow its run. Unattended sends never call this.
pub(crate) fn release_returned_on_send(session_id: &str, serve: bool) -> Option<u64> {
    serve.then(|| release_returned(session_id)).flatten()
}

pub(crate) fn release_returned(session_id: &str) -> Option<u64> {
    let mut state = HELD_QUEUES.lock().unwrap_or_else(PoisonError::into_inner);
    if !state.returned.remove(session_id) {
        return None;
    }
    state.holds.remove(session_id);
    state.seq += 1;
    Some(state.seq)
}

/// A person's own message on `serve` (a phone's `task.send`, `recipes.run` or `bot.message`, sent
/// or queued): frees a queue held only for given-back entries, which then follow, as on the
/// desktop page.
pub(crate) fn person_sent(app: &tauri::AppHandle, session_id: &str) {
    if let Some(seq) = release_returned_on_send(session_id, crate::headless::active()) {
        emit_released(app, session_id, seq);
        // The run may have ended before the queue was free; a running task is skipped. Each
        // leaves the other's threads alone: a bot's drains only through its gateway.
        crate::headless::queue_changed(app, session_id);
        crate::bots::gateway::queue_released(app, session_id);
    }
}

/// Tells windows and web tabs that a queue is no longer held.
pub(crate) fn emit_released(app: &tauri::AppHandle, session_id: &str, seq: u64) {
    let _ = app.emit("queue-changed", serde_json::json!({ "sessionId": session_id, "held": false, "holdSeq": seq }));
}

/// Another process on this data folder can give an entry back while this one runs, whose queue is
/// not held. The first take here holds it instead; the user's own next one goes through.
/// Ask before deleting the entry, which takes its `restored_queue` row along.
fn newly_returned(db: &rusqlite::Connection, id: &str) -> bool {
    // The table does not exist until something was given back.
    let session = db.prepare_cached("SELECT q.session_id FROM restored_queue r JOIN queued_messages q ON q.id=r.id WHERE r.id=?1")
        .and_then(|mut query| query.query_row([id], |row| row.get::<_, String>(0)));
    let Ok(session) = session else { return false };
    if steering(id) {
        return false;
    }
    let new = !RETURNED.lock().unwrap_or_else(PoisonError::into_inner).contains(id);
    if new {
        hold_returned(id, &session);
    }
    new
}

/// As [`newly_returned`], for an earlier entry of the queue that a process took before it died and
/// that is not given back yet (`live_checkpoint::stranded`): the entries behind it wait for the user.
fn newly_stranded(db: &rusqlite::Connection, session_id: &str) -> Result<bool> {
    let mut new = false;
    for id in crate::live_checkpoint::stranded(db, session_id)? {
        if !RETURNED.lock().unwrap_or_else(PoisonError::into_inner).contains(&id) {
            hold_returned(&id, session_id);
            new = true;
        }
    }
    Ok(new)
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
    add_as(store, QUEUE_ID.try_with(std::cell::Cell::take).ok().flatten().as_deref(), session_id, text, attachments)
}

/// [`add`] under an id the caller chose ([`entry_id`]).
pub(crate) fn add_as(store: &Store, id: Option<&str>, session_id: &str, text: &str, attachments: &serde_json::Value) -> Result<QueuedMessage> {
    insert_as(store, id, session_id, text, attachments, Origin::Unattended)
}

/// The id of the entry a remote message with a `sendId` is queued as. The same in every process:
/// after a restart, which forgets the `sendId`s, a retry still finds its message ([`queued_session`]).
pub(crate) fn entry_id(key: &str) -> String {
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&Sha256::digest(key)[..16]);
    uuid::Builder::from_random_bytes(bytes).into_uuid().to_string()
}

tokio::task_local! {
    /// The id of the first entry the current send adds ([`queueing_as`]).
    static QUEUE_ID: std::cell::Cell<Option<String>>;
}

/// Runs `send`, which queues its message somewhere inside a bot's gateway, under entry id `id`.
pub(crate) async fn queueing_as<T>(id: Option<String>, send: impl std::future::Future<Output = T>) -> T {
    QUEUE_ID.scope(std::cell::Cell::new(id), Box::pin(send)).await
}

/// The thread whose queue holds entry `id`, also while the entry is on its way to the agent
/// (`queue_deliveries`): that message is not to be sent again.
pub(crate) fn queued_session(store: &Store, id: &str) -> Result<Option<String>> {
    // A newer schema may lack the deliveries.
    let sql = if store.trackers_usable {
        "SELECT session_id FROM queued_messages WHERE id=?1 UNION SELECT session_id FROM queue_deliveries WHERE id=?1"
    } else {
        "SELECT session_id FROM queued_messages WHERE id=?1"
    };
    store.db.prepare_cached(sql).and_then(|mut query| query.query_row([id], |row| row.get(0)).optional()).map_err(|e| e.to_string())
}

/// How many steps of a recipe, whose entries are `ids` in order, an earlier run already sent and
/// still has queued; None when none is queued. Steps go in order, so one before a queued step went.
pub(crate) fn earlier_steps(store: &Store, ids: &[String]) -> Result<Option<(usize, usize)>> {
    let queued = ids.iter().map(|id| Ok(queued_session(store, id)?.is_some())).collect::<Result<Vec<bool>>>()?;
    let Some(last) = queued.iter().rposition(|queued| *queued) else { return Ok(None) };
    let waiting = queued.iter().filter(|queued| **queued).count();
    Ok(Some((last + 1 - waiting, waiting)))
}

pub(crate) fn insert(store: &Store, session_id: &str, text: &str, attachments: &serde_json::Value, origin: Origin) -> Result<QueuedMessage> {
    insert_as(store, None, session_id, text, attachments, origin)
}

fn insert_as(store: &Store, id: Option<&str>, session_id: &str, text: &str, attachments: &serde_json::Value, origin: Origin) -> Result<QueuedMessage> {
    store.require_session(session_id)?;
    let encoded = validate(text, attachments)?;
    store.in_transaction_immediate(|| {
        let count: i64 = store.db.prepare_cached("SELECT COUNT(*) FROM queued_messages WHERE session_id=?1").and_then(|mut query| query.query_row([session_id], |r| r.get(0))).map_err(|e| e.to_string())?;
        if count >= MAX_PER_TASK {
            return Err(format!("A task can queue up to {MAX_PER_TASK} messages."));
        }
        let id = id.map_or_else(crate::storage::id, str::to_owned);
        let now = crate::storage::now();
        store
            .db
            .prepare_cached(
                "INSERT INTO queued_messages(id,session_id,position,text,attachments,created_at,updated_at,unattended) VALUES(?1,?2,(SELECT COALESCE(MAX(position),-1)+1 FROM queued_messages WHERE session_id=?2),?3,?4,?5,?5,?6)",
            )
            .and_then(|mut insert| insert.execute(params![id, session_id, text, encoded, now, origin.is_unattended()]))
            .map_err(|e| e.to_string())?;
        publish_queued_task(store, session_id)?;
        get(store, &id)
    })
}

// Older versions sweep drafts without messages, even during delivery of the
// first prompt. Publish in the same transaction as every queue insertion.
pub(crate) fn publish_queued_task(store: &Store, session_id: &str) -> Result<()> {
    store.db.prepare_cached("UPDATE sessions SET draft=0 WHERE id=?1 AND draft=1")
        .and_then(|mut publish| publish.execute([session_id]))
        .map_err(|e| e.to_string())?;
    Ok(())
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
    store.in_transaction_immediate(|| {
        if IN_FLIGHT.lock().unwrap_or_else(PoisonError::into_inner).contains(id) {
            return Err("This message is being steered. Wait for the agent to respond before editing it.".into());
        }
        let previous = get(store, id)?;
        // Bot recovery uses equal timestamps to recognize an untouched request, even
        // across versions. An identical save still carries the editor's origin.
        let changed = previous.text != text || previous.attachments != *attachments;
        let updated_at = if changed {
            crate::storage::now().max(previous.created_at.saturating_add(1))
        } else {
            previous.updated_at
        };
        store.db
            .prepare_cached("UPDATE queued_messages SET text=?2,attachments=?3,updated_at=?4,unattended=(unattended OR ?5) WHERE id=?1")
            .and_then(|mut update| update.execute(params![id, text, encoded, updated_at, origin.is_unattended()]))
            .map_err(|e| e.to_string())?;
        if changed {
            crate::bots::shared_channels::fail_edited_entry(store, &previous.session_id, id)?;
        }
        get(store, id)
    })
}

pub(crate) fn remove(store: &Store, id: &str) -> Result<()> {
    store.in_transaction_immediate(|| {
        check_removal(id)?;
        let removed = store.db.prepare_cached(&format!("DELETE FROM queued_messages WHERE id=?1 RETURNING {COLUMNS}"))
            .and_then(|mut delete| delete_returning(&mut delete, id, row)).map_err(|e| e.to_string())?;
        if let Some(entry) = removed {
            crate::bots::shared_channels::remove_entry(store, &entry)?;
        }
        Ok(())
    })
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

/// Removes and returns an entry for delivery, so it can only ever be sent once.
/// The entry's id and origin are recorded, so the `send_message` that delivers it (naming the
/// entry) keeps that origin (`turn_origin::send_origin`): the webview delivers queued entries
/// but never chooses their origin. A native drain that launches the entry itself calls
/// `turn_origin::delivered` straight after, so no record outlives it.
/// Until the prompt is saved (or [`restore`] undoes the take) `live_checkpoint` keeps the entry,
/// so a kill in between gives it back.
pub(crate) fn take(store: &Store, id: &str) -> Result<QueuedMessage> {
    take_for_delivery(store, id, false)?.ok_or_else(|| "The queue is held.".into())
}

/// A held automatic take leaves the entry in place. Send now can still take it.
fn take_for_delivery(store: &Store, id: &str, automatic: bool) -> Result<Option<QueuedMessage>> {
    take_checked(store, id, automatic, None)
}

#[derive(Deserialize)]
pub struct ExpectedMessage {
    text: String,
    attachments: serde_json::Value,
}

// An entry with an older recovery mark (or no tracker) is protected by the guard alone.
fn being_steered(id: &str) -> bool {
    steering(id) || IN_FLIGHT.lock().unwrap_or_else(PoisonError::into_inner).contains(id)
}

fn take_checked(store: &Store, id: &str, automatic: bool, expected: Option<ExpectedMessage>) -> Result<Option<QueuedMessage>> {
    let entry = store.in_transaction_immediate(|| {
        if being_steered(id) {
            return Ok(None);
        }
        if newly_returned(&store.db, id) {
            return Err("PandaCode stopped before this message was sent. Check the thread, then resume the queue.".into());
        }
        let entry = get(store, id)?;
        if newly_stranded(&store.db, &entry.session_id)? {
            return Err("PandaCode stopped before an earlier message of this queue was sent. Check the thread, then resume the queue.".into());
        }
        if automatic && is_queue_held(&entry.session_id) {
            return Ok(None);
        }
        // The host and bot drains use take() without an expected message. Only an
        // explicit click may skip a steer earlier in the queue.
        if (automatic || expected.is_none()) && (!IN_FLIGHT.lock().unwrap_or_else(PoisonError::into_inner).is_empty()
            || !STEERING.lock().unwrap_or_else(PoisonError::into_inner).is_empty()) {
            let mut earlier = store.db.prepare_cached("SELECT id FROM queued_messages WHERE session_id=?1 AND position<=?2")
                .map_err(|e| e.to_string())?;
            let ids = earlier.query_map(params![entry.session_id, entry.position], |row| row.get::<_, String>(0)).map_err(|e| e.to_string())?;
            for id in ids {
                if being_steered(&id.map_err(|e| e.to_string())?) { return Ok(None); }
            }
        }
        if expected.is_some_and(|seen| seen.text != entry.text || seen.attachments != entry.attachments) {
            return Err("This queued message was changed. Check it and try again.".into());
        }
        withdraw(store, id).map(Some)
    })?;
    let Some(entry) = entry else { return Ok(None) };
    record_deliveries(&entry.session_id, 1);
    let digest = turn_origin::entry_digest(&entry.text, &entry.attachments);
    turn_origin::mark_taken(&entry.id, &entry.session_id, digest, turn_origin::Origin::from_unattended(entry.unattended));
    Ok(Some(entry))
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
    if blocked || newly_stranded(transaction, session_id)? {
        return Ok(Vec::new());
    }
    let mut entries = Vec::new();
    {
        let mut statement = transaction.prepare(&format!("SELECT {COLUMNS} FROM queued_messages WHERE session_id=?1 ORDER BY position,created_at")).map_err(|e| e.to_string())?;
        let rows = statement.query_map([session_id], row).map_err(|e| e.to_string())?;
        for entry in rows {
            let entry = entry.map_err(|e| e.to_string())?;
            if being_steered(&entry.id) || newly_returned(transaction, &entry.id) || !ready(&entry) {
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
///
/// `live_checkpoint` keeps the entry until its prompt is saved, so a kill in between gives it
/// back: send it with [`send_withdrawn`].
pub(crate) fn withdraw(store: &Store, id: &str) -> Result<QueuedMessage> {
    store.in_transaction_immediate(|| {
        let entry = store
            .db
            .prepare_cached(&format!("DELETE FROM queued_messages WHERE id=?1 RETURNING {COLUMNS}"))
            .and_then(|mut delete| delete_returning(&mut delete, id, row))
            .map_err(|e| e.to_string())?
            .ok_or("This queued message was already sent or removed.")?;
        crate::live_checkpoint::record_delivery(store, &entry)?;
        Ok(entry)
    })
}

/// Sends the entry `withdrawn` from its queue, if any. A failure goes to the sender, who still has
/// the text, so the entry does not come back at the next start as well.
pub(crate) async fn send_withdrawn(state: &AppState, withdrawn: Option<String>, send: impl std::future::Future<Output = Result<()>>) -> Result<()> {
    let sent = crate::live_checkpoint::delivering(withdrawn.clone(), send).await;
    if let (Err(_), Some(id)) = (&sent, &withdrawn) {
        if let Err(error) = state.store.lock().map_err(|e| e.to_string()).and_then(|store| crate::live_checkpoint::forget_delivery(&store, id)) {
            eprintln!("PandaCode: could not settle a message that was not sent: {error}");
        }
    }
    sent
}

/// Round 22: removes an entry that left the queue for a run or on someone else's behalf (the
/// desktop's steer took it into the running turn, a shared channel stopped its assignment, an
/// agent removed it) and counts it like [`take`], so a phone's queue Undo held from before is
/// refused rather than putting an entry back into a queue that moved on. An entry already gone
/// is no error and counts nothing, as [`remove`]. The delete is one statement, so a racing
/// [`take`] and this never both count.
pub(crate) fn remove_delivered(store: &Store, id: &str) -> Result<()> {
    remove_delivered_checked(store, id, None).map(drop)
}

fn check_removal(id: &str) -> Result<()> {
    if being_steered(id) {
        return Err("This message is being steered. Wait for the agent to respond before removing it.".into());
    }
    Ok(())
}

pub(crate) fn remove_by_agent(store: &Store, id: &str) -> Result<()> {
    check_removal(id)?;
    remove_delivered(store, id)
}

pub(crate) fn take_steered(store: &Store, id: &str, text: Option<&str>) -> Result<bool> {
    let taken = remove_delivered_checked(store, id, text)?;
    STEERING.lock().unwrap_or_else(PoisonError::into_inner).remove(id);
    Ok(taken)
}

fn remove_delivered_checked(store: &Store, id: &str, text: Option<&str>) -> Result<bool> {
    let (session, taken) = store.in_transaction_immediate(|| {
        if let Some(text) = text {
            if steer_entry(store, id)?.is_some_and(|(current, attached)| current != text || attached) {
                // The edit was never delivered. Drop only this steer's crash mark,
                // preserving a hold the entry already had before the steer.
                if steering(id) {
                    store.db.execute("DELETE FROM restored_queue WHERE id=?1", [id]).map_err(|e| e.to_string())?;
                }
                return Ok((None, false));
            }
        }
        let session: Option<String> = store
            .db
            .prepare_cached("DELETE FROM queued_messages WHERE id=?1 RETURNING session_id")
            .and_then(|mut delete| delete_returning(&mut delete, id, |row| row.get(0)))
            .map_err(|e| e.to_string())?;
        if let Some(session) = session.as_deref() {
            crate::bots::shared_channels::fail_edited_entry(store, session, id)?;
        }
        Ok((session, true))
    })?;
    if let Some(session) = session {
        record_deliveries(&session, 1);
    }
    Ok(taken)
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
    store.in_transaction_immediate(|| {
        store.db.prepare_cached(
            "INSERT INTO queued_messages(id,session_id,position,text,attachments,created_at,updated_at,unattended) VALUES(?1,?2,(SELECT COALESCE(MIN(position),1)-1 FROM queued_messages WHERE session_id=?2),?3,?4,?5,?6,?7)",
        )
        .and_then(|mut insert| insert.execute(params![entry.id, entry.session_id, entry.text, encoded, entry.created_at, entry.updated_at, entry.unattended]))
        .map_err(|e| e.to_string())?;
        publish_queued_task(store, &entry.session_id)?;
        crate::live_checkpoint::restore_delivery(store, entry, &encoded)?;
        crate::bots::shared_channels::undo_remove(store, entry)
    })?;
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
        session_id.map(|session_id| {
            let released = release_returned_on_remove(&store, &session_id, crate::headless::active());
            (session_id, released)
        })
    };
    if let Some((session_id, released)) = session_id {
        if let Some(seq) = released {
            emit_released(&app, &session_id, seq);
        }
        let _ = app.emit("queue-changed", serde_json::json!({ "sessionId": session_id }));
        if released.is_some() {
            crate::headless::queue_changed(&app, &session_id);
            crate::bots::gateway::queue_released(&app, &session_id);
        }
    }
    Ok(())
}

// Older hosts may still leave cleanup to the page. Repeating a completed take is harmless.
#[tauri::command]
pub async fn queue_take_steered(app: tauri::AppHandle, state: State<'_, AppState>, id: String, text: Option<String>) -> Result<bool> {
    let (session_id, taken) = {
        let store = state.store.lock().map_err(|e| e.to_string())?;
        let session_id = get(&store, &id).ok().map(|e| e.session_id);
        let taken = take_steered(&store, &id, text.as_deref())?;
        (session_id, taken)
    };
    if let Some(session_id) = session_id {
        let _ = app.emit("queue-changed", serde_json::json!({ "sessionId": session_id }));
    }
    Ok(taken)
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

#[tauri::command]
pub async fn queue_take(app: tauri::AppHandle, state: State<'_, AppState>, id: String, automatic: Option<bool>, expected: Option<ExpectedMessage>) -> Result<Option<QueuedMessage>> {
    let entry = {
        let store = state.store.lock().map_err(|e| e.to_string())?;
        take_checked(&store, &id, automatic.unwrap_or(false), expected)?
    };
    if let Some(entry) = &entry {
        let _ = app.emit("queue-changed", serde_json::json!({ "sessionId": entry.session_id }));
    }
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
    let unattended = steer_unattended(&*state.store.lock().map_err(|e| e.to_string())?, &session_id, queue_entry_id.as_deref(), attended)?;
    // The entry leaves its queue with the steer that carries it (`save_steer`).
    crate::live_checkpoint::delivering(queue_entry_id, steer_task_from(app, state, session_id, text, Origin::from_unattended(unattended))).await
}

/// Saves a steer the run took and, when it carries a queued entry, takes that entry out of the
/// queue in the same transaction, so a kill cannot leave it both sent and queued. Counts like
/// [`remove_delivered`], which the page still calls: a steer on another computer is saved there.
fn save_steer(store: &Store, session_id: &str, text: &str) -> Result<bool> {
    let entry = crate::live_checkpoint::delivered_entry();
    let taken = store.in_transaction_immediate(|| {
        store.message(session_id, "user", text)?;
        let Some(id) = &entry else { return Ok(false) };
        let gone = store.db.execute("DELETE FROM queued_messages WHERE id=?1 AND session_id=?2", [id.as_str(), session_id]).map_err(|e| e.to_string())?;
        if gone > 0 { crate::bots::shared_channels::fail_edited_entry(store, session_id, id)?; }
        Ok(gone > 0)
    })?;
    if taken {
        record_deliveries(session_id, 1);
    }
    Ok(taken)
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

async fn claim_steer<T>(state: &AppState, route: impl std::future::Future<Output = Result<T>>) -> Result<T> {
    // Serialize with begin_install. Only the claim lives through the RPC.
    let _claim = {
        let _agents = crate::run_requests::lock_agents(&state.agents).map_err(|e| e.to_string())?;
        crate::app_updates::mirror_send().ok_or(crate::APP_INSTALL_ERROR)?
    };
    route.await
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
    let queued_text = text;
    let text = queued_text.trim().to_owned();
    if text.is_empty() {
        return Err("Write a message to steer with.".into());
    }
    // Register under the store lock so no take can slip between validation and marking.
    let (guard, marked) = match crate::live_checkpoint::delivered_entry() {
        Some(id) => {
            let store = state.store.lock().map_err(|e| e.to_string())?;
            let guard = SteerGuard::start(id)?;
            let marked = mark_steered(&store, &guard.0, &text)?;
            (Some(guard), marked)
        }
        None => (None, false),
    };
    let mut routed = false;
    let sent = async {
        // The other computer saves the message. This host owns the queue entry.
        if let Some(reply) = claim_steer(&state, crate::remote::route(
            &app,
            &state,
            &session_id,
            "task.steer",
            serde_json::json!({"text": text}),
        ))
        .await?
        {
            routed = true;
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
            steer_boundary(&*state.store.lock().map_err(|e| e.to_string())?, &session_id, &id);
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
                    refused_steer(&id);
                    turn_origin::steer_abandoned(&id);
                    "The agent has stopped.".to_string()
                })?;
            (id, rx)
        };
        await_steer(&id, reply, STEER_TIMEOUT).await
    }
    .await;
    // Refused, never handed over, or not answered in time (it may have gone after all): the entry
    // stays queued and goes later, as the error says.
    if let (Err(_), true, Some(SteerGuard(id))) = (&sent, marked, &guard) {
        if let Err(error) = state.store.lock().map_err(|e| e.to_string()).and_then(|store| unmark_steered(&store, id)) {
            eprintln!("PandaCode: could not settle a steer that did not go: {error}");
        }
    }
    let mut reply = sent;
    let mut failed_hold = None;
    if let Ok(accepted) = &mut reply {
        // Acceptance is final even if the store lock, transcript or queue cleanup fails.
        let saved = if accepted.get("unsaved").and_then(|v| v.as_bool()) == Some(true) {
            // The other host accepted it but could not save it. Preserve our recovery copy.
            Ok(false)
        } else if routed {
            match &guard {
                Some(SteerGuard(id)) => state.store.lock().map_err(|e| e.to_string())
                    .and_then(|store| take_steered(&store, id, Some(&queued_text))),
                None => Ok(false),
            }
        } else {
            let _mode_gate = crate::task_mode_gate::write();
            state.store.lock().map_err(|e| e.to_string()).and_then(|store| save_steer(&store, &session_id, &text))
        };
        failed_hold = settle_accepted(accepted, saved, &session_id, guard.as_ref());
    }
    if guard.is_some() {
        drop(guard);
        if let Some(seq) = failed_hold {
            let _ = app.emit("queue-changed", serde_json::json!({ "sessionId": session_id, "held": true, "reason": "failed", "holdSeq": seq }));
        } else {
            // Run end may have skipped the entry while the steer was in flight.
            let _ = app.emit("queue-changed", serde_json::json!({ "sessionId": session_id }));
            crate::headless::queue_changed(&app, &session_id);
            crate::bots::gateway::queue_released(&app, &session_id);
        }
    }
    reply
}

fn settle_accepted(reply: &mut serde_json::Value, saved: Result<bool>, session: &str, queued: Option<&SteerGuard>) -> Option<u64> {
    if let Err(error) = saved {
        eprintln!("PandaCode: could not save an accepted steer: {error}");
        if !reply.is_object() { *reply = serde_json::json!({ "steered": true }); }
        reply["unsaved"] = true.into();
    }
    let guard = queued?;
    if reply.get("unsaved").and_then(|v| v.as_bool()) != Some(true) { return None; }
    // This process already knows about the mark. A deliberate Resume need not discover it again.
    RETURNED.lock().unwrap_or_else(PoisonError::into_inner).insert(guard.0.clone());
    Some(set_queue_hold_state(session, true, Some("failed")))
}

const STEER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

// A run can answer before save_steer, even after the sender times out. Keep each
// cutoff until run end so a refusal only removes that steer, even out of order.
type SteerBoundaries = HashMap<String, (String, i64)>;
static STEER_BOUNDARIES: LazyLock<Mutex<SteerBoundaries>> = LazyLock::new(Default::default);

pub(crate) fn steer_boundary(store: &Store, session: &str, id: &str) {
    let last = store.db.query_row("SELECT max(id) FROM messages WHERE session_id=?1", [session], |r| r.get(0)).unwrap_or(0);
    STEER_BOUNDARIES.lock().unwrap_or_else(PoisonError::into_inner).insert(id.to_owned(), (session.to_owned(), last));
}

fn refused_steer(id: &str) {
    STEER_BOUNDARIES.lock().unwrap_or_else(PoisonError::into_inner).remove(id);
}

pub(crate) fn public_reply_end(session: &str) -> i64 {
    STEER_BOUNDARIES.lock().unwrap_or_else(PoisonError::into_inner).values()
        .filter_map(|(sid, last)| (sid == session).then_some(*last)).min().unwrap_or(i64::MAX)
}

pub(crate) fn clear_steer_boundaries(session: &str) {
    STEER_BOUNDARIES.lock().unwrap_or_else(PoisonError::into_inner).retain(|_, (sid, _)| sid != session);
}

/// The run's answer to steer `id`. On a timeout or an error the sender keeps or re-queues its
/// own copy, so the steer is forgotten: a later `failed` must not queue it a second time.
pub(crate) async fn await_steer(id: &str, reply: tokio::sync::oneshot::Receiver<Result<serde_json::Value>>, timeout: std::time::Duration) -> Result<serde_json::Value> {
    let reply = tokio::time::timeout(timeout, reply)
        .await
        .map_err(|_| "The agent did not accept the message in time; it stays queued.".to_owned())
        .and_then(|reply| reply.map_err(|_| "The agent stopped before taking the message.".to_owned()))
        .and_then(|reply| reply.inspect_err(|_| refused_steer(id)));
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

#[cfg(test)]
pub(crate) fn pending_steer(store: &Store, entry: &QueuedMessage) -> impl Drop {
    let guard = SteerGuard::start(entry.id.clone()).unwrap();
    assert!(mark_steered(store, &entry.id, &entry.text).unwrap());
    guard
}

#[cfg(test)]
mod returned_hold_tests {
    use super::*;
    use serde_json::json;

    /// A queue with two entries a killed process or a restored copy gave back, and an ordinary one.
    fn returned() -> (Store, String, [QueuedMessage; 3]) {
        let (store, task) = super::tests::store();
        let entries = ["one", "two", "new"].map(|text| add(&store, &task, text, &json!([])).unwrap());
        store.db.execute_batch(crate::storage::backup::RESTORED_QUEUE).unwrap();
        for entry in &entries[..2] {
            store.db.execute("INSERT INTO restored_queue VALUES(?1)", [&entry.id]).unwrap();
        }
        crate::storage::backup::hold_restored(&store);
        assert_eq!(queue_hold_reason(&task).as_deref(), Some("stopped"));
        (store, task, entries)
    }

    #[test]
    fn on_serve_a_returned_hold_goes_with_the_last_returned_entry() {
        let (store, task, [one, two, _]) = returned();
        remove(&store, &one.id).unwrap();
        assert_eq!(release_returned_on_remove(&store, &task, true), None, "one is still there");
        assert!(is_queue_held(&task));
        remove(&store, &two.id).unwrap();
        assert_eq!(release_returned_on_remove(&store, &task, false), None, "the desktop page decides there");
        assert!(is_queue_held(&task));
        assert!(release_returned_on_remove(&store, &task, true).is_some());
        assert!(!is_queue_held(&task));
        assert_eq!(list(&store, Some(&task)).unwrap().len(), 1, "the ordinary entry stays and may go");
    }

    #[test]
    fn on_serve_a_hand_send_frees_a_returned_hold_and_unattended_work_does_not() {
        let (store, task, _) = returned();
        // A schedule, a bot or a wake queues behind it, and the native drains still find it held.
        add(&store, &task, "from a schedule", &json!([])).unwrap();
        let drain = store.db.unchecked_transaction().unwrap();
        assert!(take_all_ready(&drain, &task, |_| true).unwrap().is_empty());
        drop(drain);
        assert!(is_queue_held(&task));
        assert_eq!(release_returned_on_send(&task, false), None, "the desktop page decides there");
        assert!(release_returned_on_send(&task, true).is_some());
        assert!(!is_queue_held(&task));
        // Only a person's message from a phone frees it: `person_sent` in `remote/host.rs`, for a
        // task's send (queued behind a run or sent) and for a message to a bot, and for a recipe's
        // in `remote/methods/tools.rs`. Channels, schedules, check-ins and wakes never do.
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut callers = Vec::new();
        let mut dirs = vec![src.clone()];
        while let Some(dir) = dirs.pop() {
            for path in std::fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().path()) {
                if path.is_dir() {
                    dirs.push(path);
                } else if path.extension().is_some_and(|ext| ext == "rs") && path.file_name().is_some_and(|name| name != "message_queue.rs") {
                    let source = std::fs::read_to_string(&path).unwrap();
                    if source.contains("release_returned_on_send(") || source.contains("person_sent(") {
                        callers.push((path.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/"), source));
                    }
                }
            }
        }
        callers.sort();
        assert_eq!(callers.iter().map(|(path, _)| path.as_str()).collect::<Vec<_>>(), ["remote/host.rs", "remote/methods/tools.rs"]);
        assert!(callers.iter().all(|(_, source)| !source.contains("release_returned_on_send(")));
        let recipe = &callers[1].1[callers[1].1.find("async fn run_recipe(").unwrap()..];
        let recipe = &recipe[..recipe.find("\n}\n").unwrap()];
        assert_eq!((callers[1].1.matches("person_sent(").count(), recipe.matches("person_sent(").count()), (1, 1));
        assert!(recipe.find("if sent + queued > 0 {").unwrap() < recipe.find("person_sent(").unwrap(), "only when a step went");
        let source = &callers[0].1;
        let body = |start: &str, end: &str| { let at = &source[source.find(start).unwrap()..]; at[..at.find(end).unwrap()].to_owned() };
        let deliver = body("async fn deliver_prompt(", "\n}\n");
        let queued = body("    if busy()? {\n", "\n    }\n");
        let bot = body("Call::BotMessage { bot_id, text, send_id } => {", "\n        Call::");
        assert_eq!((source.matches("person_sent(").count(), deliver.matches("person_sent(").count(), bot.matches("person_sent(").count()), (3, 2, 1));
        assert!(deliver.contains(&queued) && queued.find("message_queue::person_sent(app, &session_id);").unwrap() < queued.find("return Ok(json!({\"queued\": true}));").unwrap(), "a message queued behind the run");
        assert!(deliver.find("crate::send_prompt(").unwrap() < deliver.rfind("message_queue::person_sent(app, &session_id);").unwrap(), "after a send that started");
        // Stop, help, a fresh conversation or an approval is no message to the agent.
        assert!(bot.find("crate::bots::person_bot_message(").unwrap() < bot.find("if message {\n                    message_queue::person_sent(app, &session_id);").unwrap(), "after the bot took it");
        // A run that ended before the release left the queue: each host drain looks again.
        let queue = include_str!("message_queue.rs");
        let sent = &queue[queue.find("pub(crate) fn person_sent(").unwrap()..];
        let sent = &sent[..sent.find("\n}\n").unwrap()];
        assert!(sent.contains("crate::headless::queue_changed(app, session_id);") && sent.contains("crate::bots::gateway::queue_released(app, session_id);"));
    }

    #[test]
    fn a_queue_held_for_another_reason_is_not_released_by_these() {
        let (store, task) = super::tests::store();
        let entry = add(&store, &task, "one", &json!([])).unwrap();
        // Stopped by the user, then an entry comes back from another process.
        set_queue_hold_state(&task, true, Some("stopped"));
        store.db.execute_batch(crate::storage::backup::RESTORED_QUEUE).unwrap();
        store.db.execute("INSERT INTO restored_queue VALUES(?1)", [&entry.id]).unwrap();
        crate::storage::backup::hold_restored(&store);
        assert_eq!(release_returned_on_send(&task, true), None);
        remove(&store, &entry.id).unwrap();
        assert_eq!(release_returned_on_remove(&store, &task, true), None);
        assert!(is_queue_held(&task));
        set_queue_hold_state(&task, false, None);

        // Held for a returned entry, then stopped or failed: that hold is no longer this one.
        let (store, task, [one, two, _]) = returned();
        set_queue_hold_state(&task, true, Some("stopped"));
        assert_eq!(release_returned_on_send(&task, true), None);
        [one, two].iter().for_each(|entry| remove(&store, &entry.id).unwrap());
        assert_eq!(release_returned_on_remove(&store, &task, true), None);
        assert!(is_queue_held(&task));
        set_queue_hold_state(&task, false, None);
    }
}

#[cfg(test)]
mod kill_tests {
    use super::*;
    use serde_json::json;
    use std::path::PathBuf;

    /// A data folder: dropping its store is the kill, [`Data::open`] the next start.
    struct Data(PathBuf);
    impl Data {
        fn new() -> (Self, Store, String) {
            let data = Self(std::env::temp_dir().join(format!("pandacode-queue-kill-{}", uuid::Uuid::new_v4())));
            std::fs::create_dir_all(&data.0).unwrap();
            let store = data.open();
            let project = store.add_project(&data.0).unwrap();
            let task = store.create_session(&project.id, "claude", "sonnet", "full").unwrap().id;
            (data, store, task)
        }
        fn open(&self) -> Store { crate::early_startup::open_store(&self.0.join("kingcode.sqlite3")).unwrap() }
    }
    impl Drop for Data {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }
    fn texts(store: &Store, task: &str) -> Vec<String> {
        list(store, Some(task)).unwrap().into_iter().map(|entry| entry.text).collect()
    }

    /// The page frees its "restart" hold while a phone's Undo makes a new one: whichever comes
    /// first, the queue is held afterwards.
    #[test]
    fn a_hold_made_while_the_page_frees_its_own_always_stays() {
        let task = format!("settled-{}", uuid::Uuid::new_v4());
        let (start, done) = (std::sync::Barrier::new(2), std::sync::Barrier::new(2));
        std::thread::scope(|scope| {
            let undo = scope.spawn(|| {
                (0..50_000).map(|_| {
                    start.wait();
                    let seq = hold_returned("undone", &task).expect("nothing else holds it");
                    done.wait();
                    seq
                }).collect::<Vec<_>>()
            });
            let freed: Vec<_> = (0..50_000).map(|_| {
                set_queue_hold_state(&task, true, Some("restart"));
                start.wait();
                let freed = release_settled(&task);
                done.wait();
                (freed, is_queue_held(&task))
            }).collect();
            for (undone, (freed, held)) in undo.join().unwrap().into_iter().zip(freed) {
                assert!(held, "the page ended the Undo's hold: {undone} {freed:?}");
                assert!(match freed { Ok(seq) => seq < undone, Err(seq) => seq > undone }, "{undone} {freed:?}");
            }
        });
        set_queue_hold_state(&task, true, Some("restart"));
        assert!(release_settled(&task).is_ok() && !is_queue_held(&task), "its own hold alone goes");
        let lib = include_str!("lib.rs");
        let command = &lib[lib.find("fn set_queue_hold(").unwrap()..];
        assert!(command[..command.find("\n}\n").unwrap()].contains("message_queue::release_settled(&session_id)"));
    }

    /// `serve` is killed between taking a phone's message back to send it and saving its prompt.
    #[test]
    fn a_phones_retry_after_a_restart_finds_its_message_in_the_queue() {
        let (data, store, task) = Data::new();
        let id = entry_id("phone\ntask\nsend-1");
        assert_eq!(id, entry_id("phone\ntask\nsend-1"), "the same in every process");
        assert!(uuid::Uuid::parse_str(&id).is_ok());
        let image = json!([{ "kind": "image", "id": "i" }]);
        let entry = add_as(&store, Some(&id), &task, "once", &image).unwrap();
        assert_eq!((entry.id.as_str(), entry.unattended), (id.as_str(), true));
        assert_eq!(queued_session(&store, &id).unwrap().as_deref(), Some(task.as_str()));
        withdraw(&store, &id).unwrap();
        assert_eq!(queued_session(&store, &id).unwrap().as_deref(), Some(task.as_str()), "on its way counts too");
        drop(store);

        let store = data.open();
        assert_eq!(queued_session(&store, &id).unwrap().as_deref(), Some(task.as_str()), "so the retry is answered, not sent");
        assert!(is_queue_held(&task));
        assert_eq!(list(&store, Some(&task)).unwrap()[0].attachments, image);
        // Another message is another entry. One that was sent or removed blocks nothing.
        assert_eq!(queued_session(&store, &entry_id("phone\ntask\nsend-2")).unwrap(), None);
        remove(&store, &id).unwrap();
        assert_eq!(queued_session(&store, &id).unwrap(), None);
        assert_eq!(add_as(&store, Some(&id), &task, "once", &image).unwrap().id, id);
        set_queue_held(&task, false);

        // The retry is answered before it claims an image, sends, or frees the queue.
        let host = include_str!("remote/host.rs");
        let send = &host[host.find("async fn send_prompt(").unwrap()..];
        let send = &send[..send.find("\n}\n").unwrap()];
        let known = send.find("message_queue::queued_session(").unwrap();
        assert!(known < send.find("images::claim(").unwrap() && known < send.find("deliver_prompt(").unwrap());
        assert!(send[known..send.find("images::claim(").unwrap()].contains("return Ok(json!({\"queued\": true}));"));
        let bot = &host[host.find("Call::BotMessage { bot_id, text, send_id } => {").unwrap()..];
        assert!(bot.find("message_queue::queued_session(").unwrap() < bot.find("message_queue::queueing_as(").unwrap());
    }

    /// A bot's message is queued deep inside its gateway; the first entry added takes the id.
    #[tokio::test]
    async fn a_bot_message_is_queued_under_its_send_id() {
        let (_data, store, task) = Data::new();
        let id = entry_id("phone\nbot:b\nsend-1");
        let ids = queueing_as(Some(id.clone()), async { ["one", "two"].map(|text| add(&store, &task, text, &json!([])).unwrap().id) }).await;
        assert_eq!(ids[0], id);
        assert_ne!(ids[1], id);
        assert_ne!(add(&store, &task, "three", &json!([])).unwrap().id, id);
    }

    #[test]
    fn a_recipes_retry_goes_on_after_the_steps_that_went() {
        let (data, store, task) = Data::new();
        let ids: Vec<String> = (0..4).map(|step| entry_id(&format!("recipe\n{step}"))).collect();
        assert_eq!(earlier_steps(&store, &ids).unwrap(), None, "a first run");
        // Step 1 went at once, 2 was taken back to be sent when the kill came, 3 was queued.
        add_as(&store, Some(&ids[1]), &task, "two", &json!([])).unwrap();
        withdraw(&store, &ids[1]).unwrap();
        add_as(&store, Some(&ids[2]), &task, "three", &json!([])).unwrap();
        drop(store);
        let store = data.open();
        assert_eq!(earlier_steps(&store, &ids).unwrap(), Some((1, 2)), "only step 4 is left");
        assert!(is_queue_held(&task));
        set_queue_held(&task, false);
        let tools = include_str!("remote/methods/tools.rs");
        let recipe = &tools[tools.find("async fn run_recipe(").unwrap()..];
        let recipe = &recipe[..recipe.find("\n}\n").unwrap()];
        assert!(recipe.contains(".skip(sent + queued)") && recipe.contains("if earlier.is_none() {\n            crate::message_queue::person_sent("), "a retry frees no hold");
    }

    #[test]
    fn send_now_checks_text_and_attachments_before_withdrawing() {
        let (_data, store, task) = Data::new();
        let entry = add(&store, &task, "original", &json!([])).unwrap();
        update(&store, &entry.id, "edited", &json!([]), Origin::Attended).unwrap();
        let send = |text: &str, attachments| take_checked(&store, &entry.id, false, Some(ExpectedMessage { text: text.into(), attachments }));
        assert!(send("original", json!([])).unwrap_err().contains("changed"));
        assert!(send("edited", json!([{"kind":"path","path":"a"}])).unwrap_err().contains("changed"));
        assert_eq!(texts(&store, &task), ["edited"]);
        assert_eq!(send("edited", json!([])).unwrap().unwrap().text, "edited");
    }

    #[tokio::test]
    async fn identity_local_steer_fails_the_queued_request_with_its_post() {
        let (_data, store, task) = Data::new();
        let project = store.session(&task).unwrap().project_id;
        store.db.execute("INSERT INTO bots(id,name,project_id,provider,model,mode,created_at,updated_at) VALUES('b','Writer',?1,'claude','default','ask',1,1)", [project]).unwrap();
        let channel = crate::bots::shared_channels::create(&store, "launch", &["b".into()]).unwrap();
        store.db.execute("INSERT INTO bot_shared_channel_messages(id,channel_id,kind,text,status,created_at) VALUES('post',?1,'user','ship it','queued',1)", [&channel.id]).unwrap();
        let entry = add(&store, &task, "Work requested in #launch:\n\nship it", &json!([])).unwrap();
        store.db.execute("INSERT INTO bot_shared_channel_deliveries(id,channel_id,message_id,bot_id,session_id,status,created_at,updated_at) VALUES(?1,?2,'post','b',?3,'queued',1,1)", [&entry.id, &channel.id, &task]).unwrap();
        crate::live_checkpoint::delivering(Some(entry.id), async {
            assert!(save_steer(&store, &task, &entry.text).unwrap());
        }).await;
        assert!(texts(&store, &task).is_empty());
        assert_eq!(store.db.query_row("SELECT status FROM bot_shared_channel_messages WHERE id='post'", [], |r| r.get::<_,String>(0)).unwrap(), "failed");
    }

    #[tokio::test]
    async fn identity_routed_steer_claims_before_sending() {
        let (state, _) = crate::concurrent_task_tests::test_state();
        let _lock = crate::app_updates::test_install_lock();
        let install = crate::app_updates::test_begin_install(&state).unwrap();
        assert_eq!(claim_steer(&state, async { Ok(()) }).await.unwrap_err(), crate::APP_INSTALL_ERROR);
        drop(install);
        let (send, reply) = tokio::sync::oneshot::channel();
        let (result, ()) = tokio::join!(
            claim_steer(&state, async { reply.await.map_err(|e| e.to_string()) }),
            async {
                assert!(crate::app_updates::test_begin_install(&state).is_err());
                send.send(()).unwrap();
            }
        );
        result.unwrap();
        assert!(crate::app_updates::test_begin_install(&state).is_ok());
        let source = include_str!("message_queue.rs");
        let steer = &source[source.find("pub(crate) async fn steer_task_from(").unwrap()..];
        assert!(steer[..steer.find("crate::remote::route(").unwrap()].contains("claim_steer("));
    }

    #[tokio::test]
    async fn stale_queued_steer_preserves_the_edit_until_retried() {
        let (_data, store, task) = Data::new();
        let entry = add(&store, &task, "original", &json!([])).unwrap();
        update(&store, &entry.id, " edited ", &json!([]), Origin::Attended).unwrap();
        {
            let _guard = SteerGuard::start(entry.id.clone()).unwrap();
            assert!(mark_steered(&store, &entry.id, "original").unwrap_err().contains("changed"));
            assert_eq!(texts(&store, &task), [" edited "]);
            assert!(!is_returned(&store, &entry.id) && !steering(&entry.id));
        }
        let image = json!([{"kind":"image","id":"pic"}]);
        update(&store, &entry.id, " edited ", &image, Origin::Attended).unwrap();
        {
            let _guard = SteerGuard::start(entry.id.clone()).unwrap();
            assert!(mark_steered(&store, &entry.id, "edited").unwrap_err().contains("changed"));
            assert_eq!(get(&store, &entry.id).unwrap().attachments, image);
            assert!(!is_returned(&store, &entry.id) && !steering(&entry.id));
        }
        update(&store, &entry.id, " edited ", &json!([]), Origin::Attended).unwrap();
        let _guard = SteerGuard::start(entry.id.clone()).unwrap();
        assert!(mark_steered(&store, &entry.id, "edited").unwrap());
        crate::live_checkpoint::delivering(Some(entry.id), async {
            assert!(save_steer(&store, &task, "edited").unwrap());
        }).await;
        assert!(texts(&store, &task).is_empty());
    }

    #[test]
    fn queue_save_waits_for_a_steer_to_fail() {
        let (_data, store, task) = Data::new();
        let entry = add(&store, &task, "original", &json!([])).unwrap();
        let edit = || update(&store, &entry.id, "edited", &json!([]), Origin::Attended);
        let guard = SteerGuard::start(entry.id.clone()).unwrap();
        assert!(mark_steered(&store, &entry.id, "original").unwrap());
        assert!(edit().is_err());
        assert_eq!(texts(&store, &task), ["original"]);
        unmark_steered(&store, &entry.id).unwrap();
        drop(guard);
        assert_eq!(edit().unwrap().text, "edited");
        mark_returned(&store, &entry.id).unwrap();
        let guard = SteerGuard::start(entry.id.clone()).unwrap();
        assert!(!mark_steered(&store, &entry.id, "edited").unwrap());
        assert!(edit().is_err());
        drop(guard);
        assert!(edit().is_ok());
    }

    #[test]
    fn pending_steer_refuses_removal_and_survives_a_kill() {
        let (data, store, task) = Data::new();
        let entry = add(&store, &task, "pending", &json!([])).unwrap();
        let guard = pending_steer(&store, &entry);
        assert!(remove(&store, &entry.id).unwrap_err().contains("being steered"));
        drop(guard);
        drop(store);
        let store = data.open();
        assert_eq!(texts(&store, &task), ["pending"]);
        assert!(is_queue_held(&task));
        assert!(take_for_delivery(&store, &entry.id, true).unwrap().is_none());
        set_queue_held(&task, false);
    }

    /// The harness took the steer; the kill comes before `save_steer`.
    #[test]
    fn a_steered_entry_comes_back_held_after_a_kill_and_changes_nothing_before_it() {
        for refused in [false, true] {
            let (data, store, task) = Data::new();
            let [steered, next] = ["steer me", "next"].map(|text| add(&store, &task, text, &json!([])).unwrap());
            assert!(mark_steered(&store, &steered.id, "steer me").unwrap());
            // This process neither holds its queue for it nor counts it as given back.
            assert!(!is_returned(&store, &steered.id) && !is_queue_held(&task));
            hold_returned("other", &task);
            assert!(release_returned_on_remove(&store, &task, true).is_some(), "no returned entry is left");
            assert!(!newly_returned(&store.db, &steered.id) && !is_queue_held(&task));
            if refused { unmark_steered(&store, &steered.id).unwrap(); }
            drop(store);
            let store = data.open();
            assert_eq!(texts(&store, &task), ["steer me", "next"]);
            assert_eq!(is_queue_held(&task), !refused, "refused: {refused}");
            set_queue_held(&task, false);
            remove(&store, &next.id).unwrap();
        }
    }

    #[tokio::test]
    async fn a_saved_steer_takes_its_mark_along_and_a_refused_one_keeps_an_older_mark() {
        let (data, store, task) = Data::new();
        let [saved, returned] = ["saved", "given back"].map(|text| add(&store, &task, text, &json!([])).unwrap());
        assert!(mark_steered(&store, &saved.id, "saved").unwrap());
        crate::live_checkpoint::delivering(Some(saved.id.clone()), async { assert!(save_steer(&store, &task, "saved").unwrap()) }).await;
        mark_returned(&store, &returned.id).unwrap();
        assert!(!mark_steered(&store, &returned.id, "given back").unwrap(), "not this steer's mark to remove");
        assert!(is_returned(&store, &returned.id));
        drop(store);
        let store = data.open();
        assert_eq!(texts(&store, &task), ["given back"]);
        assert!(is_queue_held(&task));
        set_queue_held(&task, false);
        // Marked before the agent can have it, unmarked on any error, before the steer is saved.
        let source = include_str!("message_queue.rs");
        let steer = &source[source.find("pub(crate) async fn steer_task_from(").unwrap()..];
        let steer = &steer[..steer.find("\n}\n").unwrap()];
        let at = |what: &str| steer.find(what).unwrap_or_else(|| panic!("{what}"));
        assert!(at("mark_steered(") < at("crate::remote::route("));
        assert!(at("crate::remote::route(") < at("unmark_steered("));
        assert!(at("lock_agents(") < at("steer_boundary(") && at("steer_boundary(") < at(".send(RunInput::Steer"));
        assert!(at("mark_steered(") < at(".send(RunInput::Steer") && at("await_steer(") < at("unmark_steered(") && at("unmark_steered(") < at("save_steer("));
    }
}
