//! What a kill of the whole process would otherwise lose: the text of a reply still streaming
//! (`live_replies`) and a queued message taken for delivery whose prompt is not saved yet
//! (`queue_deliveries`). Finishing removes the row in the transaction that saves the message;
//! the next start gives back what is left (docs/crash-recovery.md, "Replies and queued messages").
//!
//! Nothing stops the desktop and `pandacode serve` from using one data folder, so each row names its
//! owner: a process that holds the lock of `<database>.live/<owner>` while it runs. Only a dead owner's
//! rows are leftovers. Both tables are additive (`user_version` stays 37); older releases ignore
//! them, and a newer schema that lacks them turns this off.

use crate::{
    loom::state_machine::LIVETAIL_MAX_BYTES,
    message_queue::QueuedMessage,
    storage::{backup, now, Store},
    Result,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use std::{
    fs::{self, File, TryLockError},
    future::Future,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::sync::Notify;

pub(crate) const EVERY: Duration = Duration::from_secs(2);

const TABLES: &str = "
    CREATE TABLE IF NOT EXISTS live_replies(session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
        owner TEXT NOT NULL, generation INTEGER NOT NULL, end_at INTEGER NOT NULL, saved_at INTEGER NOT NULL,
        content TEXT NOT NULL, PRIMARY KEY(session_id,owner,generation,end_at));
    CREATE TABLE IF NOT EXISTS queue_deliveries(id TEXT PRIMARY KEY, session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
        owner TEXT NOT NULL, text TEXT NOT NULL, attachments TEXT NOT NULL, created_at INTEGER NOT NULL,
        updated_at INTEGER NOT NULL, unattended INTEGER NOT NULL);
    CREATE INDEX IF NOT EXISTS queue_deliveries_session ON queue_deliveries(session_id);";

fn text(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn present(db: &Connection) -> Result<bool> {
    db.query_row("SELECT COUNT(*)=3 FROM sqlite_schema WHERE name IN ('live_replies','queue_deliveries','queue_deliveries_session')", [], |row| row.get(0)).map_err(text)
}

/// Creates the tables on a writable open; a database that has them takes one read.
pub(crate) fn ensure_tables(db: &mut Connection) -> Result<()> {
    if present(db)? {
        return Ok(());
    }
    let upgrade = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(text)?;
    upgrade.execute_batch(TABLES).map_err(text)?;
    upgrade.commit().map_err(text)
}

/// This process's name in the rows it writes. The lock ends with the process, however it ends.
pub(crate) struct Owner {
    id: String,
    _lock: Option<File>,
}

/// Whether something other than a folder of our own is at `dir`: a link, or a file. No process can
/// hold a lock there ([`claim`] refuses it), and what is behind it is not ours to read or clean.
fn not_a_folder(dir: &Path) -> bool {
    fs::symlink_metadata(dir).is_ok_and(|meta| !meta.is_dir())
}

/// The lock files in `dir`: regular files named like the ids [`claim`] makes. Nothing else counts.
/// None behind a link or without a folder; an error when the folder cannot be read.
fn lock_files(dir: &Path) -> std::io::Result<Vec<(String, PathBuf)>> {
    match fs::symlink_metadata(dir) {
        Ok(meta) if meta.is_symlink() => return Ok(Vec::new()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        _ => {}
    }
    let ours = |name: &str| uuid::Uuid::parse_str(name).is_ok_and(|id| id.to_string() == name);
    let entries = fs::read_dir(dir)?.collect::<std::io::Result<Vec<_>>>()?;
    Ok(entries.iter()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter_map(|entry| Some((entry.file_name().into_string().ok().filter(|name| ours(name))?, entry.path())))
        .collect())
}

/// Whether the file system has no locks at all, so that no retry can help.
fn never_locks(error: &TryLockError) -> bool {
    matches!(error, TryLockError::Error(error) if error.kind() == std::io::ErrorKind::Unsupported)
}

/// None for an in-memory database, which no other process can open.
fn folder(db: &Connection) -> Option<PathBuf> {
    Some(crate::storage::database_path(db)?.with_added_extension("live"))
}

/// None on a file system that cannot lock.
fn claim(store: &Store) -> Result<Option<Owner>> {
    let Some(dir) = folder(&store.db) else {
        return Ok(Some(Owner { id: crate::storage::id(), _lock: None }));
    };
    backup::private_folder(&dir).map_err(text)?;
    // A starting process may remove the file between its creation and the lock (`recover`).
    for _ in 0..8 {
        let id = crate::storage::id();
        let file = dir.join(&id);
        let lock = File::options().create_new(true).write(true).open(&file).map_err(text)?;
        let locked = lock.try_lock();
        if locked.is_ok() && file.exists() {
            OWN.lock().unwrap_or_else(|e| e.into_inner()).push(id.clone());
            return Ok(Some(Owner { id, _lock: Some(lock) }));
        }
        let _ = fs::remove_file(&file);
        if locked.is_err_and(|error| never_locks(&error)) {
            eprintln!("PandaCode: replies and queued messages are not protected against a kill: this file system has no locks");
            return Ok(None);
        }
    }
    Err("its lock file could not be locked".into())
}

/// Claimed at the first write, or at start by [`claim_now`]. An error is not kept: the next write
/// tries again. None turns this off for the process, where no retry can help and refusing would end
/// the queue for good: a newer schema without these tables, and a file system without locks. An
/// in-memory database, which ends with its process, needs no lock at all ([`claim`]).
fn owner(store: &Store) -> Result<Option<&str>> {
    static LOGGED: std::sync::Once = std::sync::Once::new();
    if store.live_owner.get().is_none() {
        let claimed = if store.trackers_usable { claim(store) } else { Ok(None) };
        let claimed = claimed.inspect_err(|error| LOGGED.call_once(|| eprintln!("PandaCode: replies are not protected against a kill, and queued messages wait: {error}")))?;
        let _ = store.live_owner.set(claimed);
    }
    Ok(store.live_owner.get().and_then(Option::as_ref).map(|owner| owner.id.as_str()))
}

/// Whether the process that wrote `owner`'s rows still runs. Unsure counts as running: its rows
/// wait for a later start.
fn alive(dir: Option<&Path>, owner: &str) -> bool {
    // A restored copy renames its owners (`backup::settle_copy`): they never run.
    let Some(dir) = dir.filter(|_| uuid::Uuid::parse_str(owner).is_ok()) else { return false };
    let lock = dir.join(owner);
    if not_a_folder(dir) || fs::symlink_metadata(&lock).is_ok_and(|meta| !meta.is_file()) {
        return true;
    }
    match File::options().write(true).open(lock) {
        Ok(file) => file.try_lock().is_err(),
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    }
}

/// The lock files this process holds: never another process's.
static OWN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Takes this process's lock now rather than at the first write, so that a restore by another
/// process sees it run ([`another_process`]). For the desktop and `serve`, once their store is open.
pub(crate) fn claim_now(store: &Store) {
    // Logged there, and tried again at the first write.
    let _ = owner(store);
}

/// Whether another process that runs on the database at `db` holds its lock now. A lock file
/// nobody holds (left by a kill) and one this process holds do not count, nor does any where the file
/// system has no locks. A lock file that cannot be opened or checked (another user's server made it),
/// a folder that cannot be read and a file in its place do: who runs is then not known.
pub(crate) fn another_process(db: &Path) -> bool {
    let mut dirs = vec![db.with_added_extension("live")];
    dirs.extend(real_path(db).map(|real| real.with_added_extension("live")).filter(|real| *real != dirs[0]));
    let own = OWN.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let held = |(id, path): &(String, PathBuf)| {
        !own.contains(id) && match File::options().write(true).open(path) {
            Ok(file) => file.try_lock().is_err_and(|error| !never_locks(&error)),
            Err(error) => error.kind() != std::io::ErrorKind::NotFound,
        }
    };
    dirs.iter().any(|dir| lock_files(dir).map_or(true, |files| files.iter().any(held)))
}

/// The path SQLite names the database by, whose lock folder is beside it ([`folder`]): every link
/// followed, also when the file itself is missing (`fs::canonicalize` then fails).
pub(crate) fn real_path(db: &Path) -> Option<PathBuf> {
    let mut path = db.to_path_buf();
    // As many links as systems follow before they call it a loop.
    for _ in 0..40 {
        let dir = fs::canonicalize(path.parent()?).ok()?;
        path = dir.join(path.file_name()?);
        match fs::read_link(&path) {
            Ok(target) => path = dir.join(target),
            Err(_) => return Some(path),
        }
    }
    None
}

/// The text a reply gained since the last checkpoint; `end` counts the reply's bytes so far.
#[derive(Debug)]
pub(crate) struct Part {
    pub generation: u64,
    pub end: usize,
    pub text: String,
}

/// Ends the checkpoints of one run when dropped.
pub(crate) struct Watch(tokio::task::JoinHandle<()>);

impl Drop for Watch {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Runs `save` [`EVERY`] after `changed` is rung, once per interval while it keeps ringing. A
/// quiet run costs no wake-ups.
pub(crate) fn watch(changed: Arc<Notify>, save: impl Fn() + Send + Sync + 'static) -> Watch {
    let save = Arc::new(save);
    Watch(tokio::spawn(async move {
        loop {
            changed.notified().await;
            tokio::time::sleep(EVERY).await;
            let save = save.clone();
            // A panic in one checkpoint must not end the later ones.
            let _ = tokio::task::spawn_blocking(move || save()).await;
        }
    }))
}

/// Adds a part, and drops the parts older than the newest text a saved reply keeps.
pub(crate) fn save(store: &Store, sid: &str, part: &Part) -> Result<()> {
    // A lock error must leave the cursor in place for retry. Only permanent opt-out
    // consumes the part without writing it, so later ticks still copy just the delta.
    let Some(owner) = owner(store)? else { return Ok(()) };
    // Replies are numbered by one counter for the whole process (`LiveCursor::try_append`), so
    // this never touches what an earlier run in this thread could not save.
    let old = if part.end == part.text.len() { i64::MAX } else { part.end as i64 - LIVETAIL_MAX_BYTES as i64 };
    store.in_transaction_immediate(|| {
        store.db.prepare_cached("DELETE FROM live_replies WHERE session_id=?1 AND owner=?2 AND generation=?3 AND end_at<=?4")
            .and_then(|mut delete| delete.execute(params![sid, owner, part.generation as i64, old])).map_err(text)?;
        store.db.prepare_cached("INSERT INTO live_replies(session_id,owner,generation,end_at,saved_at,content) VALUES(?1,?2,?3,?4,?5,?6)")
            .and_then(|mut insert| insert.execute(params![sid, owner, part.generation as i64, part.end as i64, now(), part.text])).map_err(text)?;
        Ok(())
    })
}

/// Saves a finished reply and removes its checkpoint in one transaction.
pub(crate) fn save_reply(store: &Store, sid: &str, generation: u64, reply: &str) -> Result<()> {
    // Nothing claimed: this process has no checkpoints.
    let Some(Some(owner)) = store.live_owner.get() else { return store.message(sid, "assistant", reply) };
    store.in_transaction_immediate(|| {
        store.message(sid, "assistant", reply)?;
        store.db.prepare_cached("DELETE FROM live_replies WHERE session_id=?1 AND owner=?2 AND generation=?3")
            .and_then(|mut delete| delete.execute(params![sid, owner.id, generation as i64])).map_err(text)?;
        Ok(())
    })
}

/// Keeps a taken entry until its prompt is saved. Call it in the transaction that takes it: an
/// error undoes the take, so the message is never out of its queue without this record.
pub(crate) fn record_delivery(store: &Store, entry: &QueuedMessage) -> Result<()> {
    let owner = owner(store).map_err(|error| format!("The message was not sent and stays queued, because PandaCode could not protect it against a crash: {error}"))?;
    let Some(owner) = owner else { return Ok(()) };
    store.db.prepare_cached("INSERT OR REPLACE INTO queue_deliveries(id,session_id,owner,text,attachments,created_at,updated_at,unattended) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)")
        .and_then(|mut insert| insert.execute(params![entry.id, entry.session_id, owner, entry.text, entry.attachments.to_string(), entry.created_at, entry.updated_at, entry.unattended]))
        .map(drop).map_err(text)
}

/// Compare against the native copy before giving up the delivery record. A phone Undo
/// can also reinsert a removed entry, in which case there is no delivery to compare.
pub(crate) fn restore_delivery(store: &Store, entry: &QueuedMessage, encoded: &str) -> Result<()> {
    let Some(Some(_)) = store.live_owner.get() else {
        return Ok(());
    };
    let changed = store.db.query_row(
        "SELECT EXISTS(SELECT 1 FROM queue_deliveries WHERE id=?1 AND (text<>?2 OR attachments<>?3))",
        params![entry.id, entry.text, encoded],
        |row| row.get::<_, bool>(0),
    ).map_err(text)?;
    if changed {
        crate::bots::shared_channels::fail_edited_entry(store, &entry.session_id, &entry.id)?;
    }
    forget_delivery(store, &entry.id)
}

/// Forgets a taken entry that is back in its queue. Call it in the transaction that restores it.
pub(crate) fn forget_delivery(store: &Store, id: &str) -> Result<()> {
    let Some(Some(_)) = store.live_owner.get() else { return Ok(()) };
    store.db.prepare_cached("DELETE FROM queue_deliveries WHERE id=?1").and_then(|mut delete| delete.execute([id])).map(drop).map_err(text)
}

tokio::task_local! {
    /// The taken entry the current send carries ([`delivering`]).
    static DELIVERING: Option<String>;
}

/// Runs `send` as the delivery of queue entry `entry`: the prompt it saves completes that entry's
/// delivery and no other. Every sender of a taken entry goes through this. One that did not would
/// leave the record, and the message would come back held at the next start, never be lost.
pub(crate) async fn delivering<T>(entry: Option<String>, send: impl Future<Output = T>) -> T {
    DELIVERING.scope(entry, Box::pin(send)).await
}

/// The entry the current send carries.
pub(crate) fn delivered_entry() -> Option<String> {
    DELIVERING.try_with(Clone::clone).ok().flatten()
}

/// `work` for another thread (`spawn_blocking`), still as the current send's delivery.
pub(crate) fn carry<T>(work: impl FnOnce() -> T) -> impl FnOnce() -> T {
    let entry = delivered_entry();
    move || DELIVERING.sync_scope(entry, work)
}

/// Only the native take of this entry can authorize a window launch to answer
/// a bot request. An edited prompt or extra attachment makes the answer private.
pub(crate) fn taken_prompt(store: &Store, sid: &str, id: &str, prompt: &str, images: bool) -> bool {
    let Some(Some(owner)) = store.live_owner.get() else { return false };
    let taken = store.db.query_row(
        "SELECT text,attachments FROM queue_deliveries WHERE id=?1 AND session_id=?2 AND owner=?3",
        [id, sid, &owner.id], |row| Ok((row.get::<_,String>(0)?, row.get::<_,String>(1)?)),
    );
    let Ok((text, attachments)) = taken else { return false };
    if !images && attachments == "[]" && text.trim() == prompt { return true; }
    let _ = crate::bots::shared_channels::fail_edited_entry(store, sid, id);
    false
}

/// Forgets the delivery the current send completes. Call it in the transaction that saves its
/// prompt. The page names the entry, so an id of another thread or process completes nothing.
pub(crate) fn prompt_saved(store: &Store, sid: &str) -> Result<()> {
    let (Some(Some(owner)), Some(id)) = (store.live_owner.get(), delivered_entry()) else { return Ok(()) };
    store.db.prepare_cached("DELETE FROM queue_deliveries WHERE id=?1 AND session_id=?2 AND owner=?3")
        .and_then(|mut delete| delete.execute([&id, sid, &owner.id])).map(drop).map_err(text)
}

/// Entries of a thread's queue taken by processes that no longer run and not given back yet: nothing
/// may take the next one automatically. Another process died since this one started, or [`recover`]
/// could not give them back.
pub(crate) fn stranded(db: &Connection, sid: &str) -> Result<Vec<String>> {
    // An in-memory database is this process's alone, and a newer schema may lack the table.
    let Some(dir) = folder(db) else { return Ok(Vec::new()) };
    let Ok(mut query) = db.prepare_cached("SELECT id,owner FROM queue_deliveries WHERE session_id=?1") else { return Ok(Vec::new()) };
    let mut rows = query.query([sid]).map_err(text)?;
    let mut ids = Vec::new();
    while let Some(row) = rows.next().map_err(text)? {
        // An unreadable key must not let the next message through.
        let Some((id, owner)) = delivery_keys(row) else { return Err("unreadable queued message delivery".into()) };
        if !alive(Some(&dir), &owner) { ids.push(id); }
    }
    Ok(ids)
}

fn delivery_keys(row: &rusqlite::Row<'_>) -> Option<(String, String)> {
    readable(row.get(0).and_then(|id| Ok((id, row.get(1)?))))
}

/// Skip a bad value, never a failure to advance the query.
fn readable<T>(value: rusqlite::Result<T>) -> Option<T> {
    value.inspect_err(|error| eprintln!("PandaCode: unreadable recovery row: {error}")).ok()
}

fn recovery_rows<T>(mut rows: rusqlite::Rows<'_>, decode: impl Fn(&rusqlite::Row<'_>) -> rusqlite::Result<T>) -> rusqlite::Result<Vec<T>> {
    let mut found = Vec::new();
    while let Some(row) = rows.next()? {
        if let Some(value) = readable(decode(row)) { found.push(value); }
    }
    Ok(found)
}

/// Gives back what processes that no longer run left behind, each reply and message in a transaction
/// of its own, and removes their lock files. A reply becomes its thread's last message; recovery has
/// already marked the run interrupted. A message goes to the front of its queue, listed in
/// `restored_queue` like one from a restored copy, so nothing sends it automatically. One that cannot
/// go back now stays for a later start and holds its queue; the other threads go on. The first such
/// error is returned.
pub(crate) fn recover(store: &Store) -> Result<()> {
    if !store.trackers_usable {
        return Ok(());
    }
    let dir = folder(&store.db);
    let mut owners: Vec<String> = store.db.prepare("SELECT owner FROM live_replies UNION SELECT owner FROM queue_deliveries")
        .and_then(|mut query| recovery_rows(query.query([])?, |row| row.get(0))).map_err(text)?;
    owners.retain(|owner| !alive(dir.as_deref(), owner));
    let replies = give_back_replies(store, &owners);
    let messages = give_back_messages(store, &owners);
    for (_, path) in dir.and_then(|dir| lock_files(&dir).ok()).unwrap_or_default() {
        let Ok(file) = File::options().write(true).open(&path) else { continue };
        match file.try_lock() {
            Ok(()) => drop(fs::remove_file(&path)),
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(error)) => eprintln!("PandaCode: could not check a live lock file: {error}"),
        }
    }
    replies.and(messages)
}

/// Text as it can be read: damaged bytes must not keep the rest from coming back.
fn lossy(row: &rusqlite::Row<'_>, column: usize) -> rusqlite::Result<String> {
    Ok(String::from_utf8_lossy(row.get_ref(column)?.as_bytes()?).into_owned())
}

fn give_back_replies(store: &Store, owners: &[String]) -> Result<()> {
    let mut result = Ok(());
    for owner in owners {
        let replies: Vec<(String, i64, i64)> = store.db.prepare("SELECT session_id,generation,MAX(saved_at) FROM live_replies WHERE owner=?1 GROUP BY session_id,generation ORDER BY session_id,generation")
            .and_then(|mut query| recovery_rows(query.query([owner])?, |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))).map_err(text)?;
        for (sid, generation, saved_at) in replies {
            result = result.and(store.in_transaction_immediate(|| {
                let parts: Vec<String> = store.db.prepare_cached("SELECT content FROM live_replies WHERE session_id=?1 AND owner=?2 AND generation=?3 ORDER BY end_at")
                    .and_then(|mut query| query.query_map(params![sid, owner, generation], |row| lossy(row, 0))?.collect()).map_err(text)?;
                if parts.is_empty() { return Ok(()); }
                let reply = parts.concat();
                let kept = &reply[reply.ceil_char_boundary(reply.len().saturating_sub(LIVETAIL_MAX_BYTES))..];
                store.db.execute("INSERT INTO messages(session_id,role,content,created_at) VALUES(?1,'assistant',?2,?3)", params![sid, kept, saved_at]).map_err(text)?;
                store.db.execute("DELETE FROM live_replies WHERE session_id=?1 AND owner=?2 AND generation=?3", params![sid, owner, generation]).map(drop).map_err(text)
            }));
        }
    }
    result
}

fn give_back_messages(store: &Store, owners: &[String]) -> Result<()> {
    // The last one taken goes back first, so the first one taken ends up in front.
    let taken = store.db.prepare("SELECT id,owner,session_id FROM queue_deliveries ORDER BY rowid DESC")
        .and_then(|mut query| recovery_rows(query.query([])?, |row| Ok((row.get::<_, String>(2)?, delivery_keys(row))))).map_err(text)?;
    let mut result = Ok(());
    let mut stuck = std::collections::HashSet::new();
    for (sid, keys) in &taken {
        let Some((id, owner)) = keys else {
            stuck.insert(sid);
            crate::message_queue::set_queue_held(sid, true);
            continue;
        };
        if !owners.contains(owner) { continue; }
        // Those taken before one that cannot go back wait with it, or it would land in front of them later.
        if !stuck.contains(sid) {
            let given = store.in_transaction_immediate(|| give_back_message(store, id, sid, owner));
            if given.is_ok() {
                continue;
            }
            stuck.insert(sid);
            result = result.and(given);
        }
        crate::message_queue::hold_returned(id, sid);
    }
    result
}

fn give_back_message(store: &Store, id: &str, sid: &str, owner: &str) -> Result<()> {
    // Another host can finish the delivery or take the same id between the scan and BEGIN IMMEDIATE.
    let Some((prompt, mut attachments)) = store.db.query_row(
        "SELECT text,attachments FROM queue_deliveries WHERE id=?1 AND session_id=?2 AND owner=?3",
        [id, sid, owner], |row| Ok((lossy(row, 0)?, lossy(row, 1)?)),
    ).optional().map_err(text)? else { return Ok(()) };
    store.db.execute_batch(backup::RESTORED_QUEUE).map_err(text)?;
    // The queue refuses attachments that are not JSON. The words still come back.
    if !serde_json::from_str::<serde_json::Value>(&attachments).is_ok_and(|value| value.is_array()) {
        eprintln!("PandaCode: the attachments of queued message {id} are damaged; it comes back without them");
        attachments = "[]".into();
    }
    store.db.execute(
        "INSERT INTO queued_messages(id,session_id,position,text,attachments,created_at,updated_at,unattended)
         SELECT id,session_id,(SELECT COALESCE(MIN(position),1)-1 FROM queued_messages q WHERE q.session_id=d.session_id),?2,?3,created_at,updated_at,unattended
         FROM queue_deliveries d WHERE id=?1 ON CONFLICT(id) DO NOTHING", [id, &prompt, &attachments]).map_err(text)?;
    crate::message_queue::publish_queued_task(store, sid)?;
    store.db.execute("INSERT OR IGNORE INTO restored_queue VALUES(?1)", [id]).map_err(text)?;
    store.db.execute("DELETE FROM queue_deliveries WHERE id=?1 AND session_id=?2 AND owner=?3", [id, sid, owner]).map_err(text)?;
    // Last: it passes over its own errors, and one of a full disk ends the transaction, after which
    // a delete here would stand alone and lose the message.
    // The bot work of a restored copy may have been done since: startup marks it failed.
    if uuid::Uuid::parse_str(owner).is_ok() {
        crate::bots::shared_channels::requeue_taken(store, sid, id, &prompt);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{message_queue, turn_origin::Origin, LiveAssistant, LiveCursor};
    use serde_json::json;
    use std::path::PathBuf;
    use std::sync::Mutex;

    /// A data folder. Dropping a `Store` without the later steps is the kill: SQLite keeps what
    /// was committed and the system frees the lock.
    struct Data(PathBuf);
    impl Data {
        fn new() -> (Self, Store, String) {
            let data = Self(std::env::temp_dir().join(format!("pandacode-live-{}", uuid::Uuid::new_v4())));
            std::fs::create_dir_all(&data.0).unwrap();
            let store = data.open();
            let project = store.add_project(&data.0).unwrap();
            let sid = store.create_session(&project.id, "claude", "sonnet", "full").unwrap().id;
            (data, store, sid)
        }
        fn db(&self) -> PathBuf { self.0.join("kingcode.sqlite3") }
        fn open(&self) -> Store { crate::early_startup::open_store(&self.db()).unwrap() }
    }
    impl Drop for Data {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }

    #[test]
    fn rollback_sweep_keeps_a_new_tasks_taken_and_waiting_steps() {
        let (data, store, sid) = Data::new();
        assert!(store.mark_draft(&sid).unwrap().draft);
        let first = message_queue::add_as(&store, Some("first"), &sid, "one", &json!([])).unwrap();
        message_queue::add(&store, &sid, "two", &json!([])).unwrap();
        message_queue::take(&store, &first.id).unwrap();
        drop(store);

        // 0.3.199 (8b0b7162), before any current startup repair.
        let old = rusqlite::Connection::open(data.db()).unwrap();
        old.execute_batch("PRAGMA foreign_keys=ON").unwrap();
        assert_eq!(old.execute("DELETE FROM sessions WHERE draft=1 AND created_at<?1 AND NOT EXISTS(SELECT 1 FROM messages WHERE session_id=sessions.id) AND id NOT IN (SELECT session_id FROM architect_workers) AND id NOT IN (SELECT parent_session_id FROM architect_workers)", [i64::MAX]).unwrap(), 0);
        drop(old);

        let store = data.open();
        assert_eq!(queued(&store, &sid), ["one", "two"]);
        assert_eq!(count(&store, "queue_deliveries"), 0);
        assert!(message_queue::is_queue_held(&sid));
        message_queue::set_queue_held(&sid, false);
    }

    #[test]
    fn first_queued_prompt_still_names_the_published_task() {
        let (_data, store, sid) = Data::new();
        let draft = store.mark_draft(&sid).unwrap();
        let first = message_queue::insert(&store, &sid, "Write the notes", &json!([]), Origin::Attended).unwrap();
        let published = store.session(&sid).unwrap();
        assert!(!published.draft);
        assert_eq!(published.title, draft.title);
        assert_eq!(published.last_prompt_at, None);
        message_queue::take(&store, &first.id).unwrap();
        deliver(&store, &first.id, &sid, &first.text);
        let sent = store.session(&sid).unwrap();
        assert_eq!(sent.title, first.text);
        assert!(sent.last_prompt_at.is_some());
        assert!(!sent.draft);
    }

    #[test]
    fn restart_keeps_work_on_new_tasks_visible_before_the_sweep() {
        let (data, store, sid) = Data::new();
        let project = store.mark_draft(&sid).unwrap().project_id;
        let draft = || {
            let task = store.create_session(&project, "claude", "sonnet", "full").unwrap();
            store.mark_draft(&task.id).unwrap().id
        };
        let (waiting, target, watch, empty) = (draft(), draft(), draft(), draft());
        let first = message_queue::add(&store, &sid, "first", &json!([])).unwrap();
        message_queue::take(&store, &first.id).unwrap();
        message_queue::add(&store, &waiting, "waiting", &json!([])).unwrap();
        store.db.execute("INSERT INTO task_schedules(id,session_id,title,prompt,kind,watch_session_id,created_by,created_at,updated_at)
            VALUES('step',?1,'t','p','after',?2,'user',1,1)", (&target, &watch)).unwrap();
        // Older writers left tasks with queue work unpublished.
        store.db.execute("UPDATE sessions SET draft=1", []).unwrap();
        assert!(!store.is_empty_draft(&target).unwrap());
        assert!(!store.is_empty_draft(&watch).unwrap());
        drop(store);
        let store = data.open();
        let listed = store.sessions().unwrap();
        assert_eq!(store.discard_empty_drafts_before(i64::MAX).unwrap(), 1);
        assert!(store.session(&empty).is_err());
        for id in [&sid, &waiting, &target, &watch] {
            assert!(listed.iter().any(|task| task.id == *id && !task.draft));
        }
        assert_eq!(queued(&store, &sid), ["first"]);
        assert_eq!(queued(&store, &waiting), ["waiting"]);
        assert_eq!(count(&store, "restored_queue"), 1);
        assert_eq!(count(&store, "task_schedules"), 1);
    }

    #[test]
    fn sweep_keeps_work_added_after_open_including_an_active_delivery() {
        let (_data, store, sid) = Data::new();
        let project = store.mark_draft(&sid).unwrap().project_id;
        let other = store.create_session(&project, "claude", "sonnet", "full").unwrap().id;
        store.mark_draft(&other).unwrap();
        let entry = message_queue::add(&store, &sid, "sending", &json!([])).unwrap();
        message_queue::take(&store, &entry.id).unwrap();
        message_queue::add(&store, &other, "waiting", &json!([])).unwrap();
        // Simulate rows written by an older version.
        store.db.execute("UPDATE sessions SET draft=1", []).unwrap();
        assert!(!store.is_empty_draft(&sid).unwrap());
        assert!(!store.is_empty_draft(&other).unwrap());
        assert_eq!(store.discard_empty_drafts_before(i64::MAX).unwrap(), 0);
        assert_eq!(count(&store, "queue_deliveries"), 1);
        assert_eq!(queued(&store, &other), ["waiting"]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_non_utf8_link_target_shares_the_delivery_lock() {
        use std::os::unix::{ffi::OsStrExt, fs::symlink};
        let (data, store, sid) = Data::new();
        drop(store);
        let real = data.0.join(std::ffi::OsStr::from_bytes(b"real-\xff"));
        fs::rename(data.db(), &real).unwrap();
        symlink(&real, data.db()).unwrap();
        let store = data.open();
        let entry = message_queue::add(&store, &sid, "sending", &json!([])).unwrap();
        message_queue::take(&store, &entry.id).unwrap();
        let other = Store::open(&real).unwrap();
        assert_eq!(count(&other, "queue_deliveries"), 1);
        assert!(stranded(&other.db, &sid).unwrap().is_empty());
        drop(store);
        assert_eq!(stranded(&other.db, &sid).unwrap(), [entry.id]);
        recover(&other).unwrap();
        assert_eq!(queued(&other, &sid), ["sending"]);
    }

    #[test]
    fn queue_ownership_recheck_after_recovery_scan() {
        let (_data, store, sid) = Data::new();
        let entry = message_queue::add(&store, &sid, "sending", &json!([])).unwrap();
        message_queue::take(&store, &entry.id).unwrap();
        let owner: String = store.db.query_row("SELECT owner FROM queue_deliveries", [], |row| row.get(0)).unwrap();
        store.db.execute("UPDATE queue_deliveries SET owner='replacement'", []).unwrap();
        store.in_transaction_immediate(|| give_back_message(&store, &entry.id, &sid, &owner)).unwrap();
        assert_eq!(count(&store, "queue_deliveries"), 1);
        assert!(queued(&store, &sid).is_empty());
        store.db.execute("DELETE FROM queue_deliveries", []).unwrap();
        store.in_transaction_immediate(|| give_back_message(&store, &entry.id, &sid, &owner)).unwrap();
    }

    fn rows(store: &Store, sid: &str, role: &str) -> Vec<String> {
        store.db.prepare("SELECT content FROM messages WHERE session_id=?1 AND role=?2 ORDER BY id").unwrap()
            .query_map([sid, role], |row| row.get(0)).unwrap().map(|row| row.unwrap()).collect()
    }
    fn count(store: &Store, table: &str) -> i64 {
        store.db.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row.get(0)).unwrap()
    }
    fn writes(store: &Store) -> i64 {
        store.db.query_row("SELECT total_changes()", [], |row| row.get(0)).unwrap()
    }
    fn queued(store: &Store, sid: &str) -> Vec<String> {
        message_queue::list(store, Some(sid)).unwrap().into_iter().map(|entry| entry.text).collect()
    }

    /// Saves `prompt` as the delivery of `entry`.
    fn deliver(store: &Store, entry: &str, sid: &str, prompt: &str) {
        DELIVERING.sync_scope(Some(entry.into()), || store.begin_task_turn(sid, prompt)).unwrap();
    }

    /// One run: its store, buffer and cursor, driven as the event sink drives them.
    struct Run { store: Arc<Mutex<Store>>, sid: String, reply: Arc<Mutex<LiveAssistant>>, cursor: LiveCursor }
    impl Run {
        fn new(store: Store, sid: &str) -> Self {
            Self::shared(Arc::new(Mutex::new(store)), sid)
        }
        fn shared(store: Arc<Mutex<Store>>, sid: &str) -> Self {
            store.lock().unwrap().begin_task_turn(sid, "go").unwrap();
            Self { store, sid: sid.into(), reply: Arc::default(), cursor: LiveCursor::default() }
        }
        fn text(&self, delta: &str) { self.cursor.append(&mut self.reply.lock().unwrap(), delta); }
        fn checkpoint(&self) -> bool { crate::checkpoint_live_reply(&self.store, &self.sid, &self.reply).unwrap() }
        fn finish(&self) -> Result<()> { crate::flush_assistant(&self.store.lock().unwrap(), &self.sid, &self.reply) }
        fn watch(&self) -> Watch { crate::watch_live_reply(self.store.clone(), self.sid.clone(), self.reply.clone(), &self.cursor) }
        fn replies(&self) -> Vec<String> { rows(&self.store.lock().unwrap(), &self.sid, "assistant") }
    }

    #[test]
    fn a_kill_at_any_step_of_a_reply_leaves_it_once() {
        type Step = fn(&Run);
        let steps: [(Step, &[&str]); 7] = [
            (|run| run.text("one "), &[]),
            (|run| assert!(run.checkpoint()), &["one "]),
            (|run| run.text("two é"), &["one "]),
            (|run| assert!(run.checkpoint()), &["one two é"]),
            (|run| run.finish().unwrap(), &["one two é"]),
            (|run| run.text("next"), &["one two é"]),
            (|run| assert!(run.checkpoint()), &["one two é", "next"]),
        ];
        for killed_after in 1..=steps.len() {
            let (data, store, sid) = Data::new();
            let run = Run::new(store, &sid);
            for (step, _) in &steps[..killed_after] { step(&run); }
            drop(run);
            for launch in 1..=3 {
                let store = data.open();
                assert_eq!(rows(&store, &sid, "assistant"), steps[killed_after - 1].1, "step {killed_after}, launch {launch}");
                assert_eq!(count(&store, "live_replies"), 0);
                assert_eq!(store.session(&sid).unwrap().status, "interrupted");
            }
        }
    }

    #[test]
    fn a_reply_that_could_not_be_saved_keeps_its_checkpoint_until_it_is() {
        for saved_later in [true, false] {
            let (data, store, sid) = Data::new();
            let run = Run::new(store, &sid);
            run.text("kept");
            assert!(run.checkpoint());
            let sql = |sql: &str| run.store.lock().unwrap().db.execute_batch(sql).unwrap();
            sql("CREATE TEMP TRIGGER refuse BEFORE INSERT ON messages BEGIN SELECT RAISE(ABORT,'refused'); END");
            assert!(crate::AssistantBuffer::persist_boundary(&mut *run.reply.lock().unwrap(), &run.store.lock().unwrap(), &sid).is_err());
            assert_eq!(count(&run.store.lock().unwrap(), "live_replies"), 1);
            run.text("next");
            assert!(run.checkpoint());
            sql("DROP TRIGGER refuse");
            if saved_later { run.finish().unwrap(); }
            drop(run);
            assert_eq!(rows(&data.open(), &sid, "assistant"), ["kept", "next"], "saved later: {saved_later}");
        }
    }

    #[test]
    fn a_reply_whose_final_save_failed_survives_every_later_run() {
        // What the later run does before the kill.
        type Work = fn(&Run);
        let short: Work = |run| { run.text("later"); run.finish().unwrap(); };
        let long: Work = |run| { run.text("la"); assert!(run.checkpoint()); run.text("ter"); assert!(run.checkpoint()); run.finish().unwrap(); };
        let killed: Work = |run| { run.text("la"); assert!(run.checkpoint()); run.text("ter"); assert!(run.checkpoint()); };
        for (work, expected) in [(short, ["later", "lost one", "lost two"]), (long, ["later", "lost one", "lost two"]), (killed, ["lost one", "lost two", "later"])] {
            let (data, store, sid) = Data::new();
            let other = store.create_session(&store.session(&sid).unwrap().project_id, "claude", "sonnet", "full").unwrap().id;
            let store = Arc::new(Mutex::new(store));
            for text in ["lost one", "lost two"] {
                let lost = Run::shared(store.clone(), &sid);
                lost.text(text);
                assert!(lost.checkpoint());
                let sql = |sql: &str| store.lock().unwrap().db.execute_batch(sql).unwrap();
                sql("CREATE TEMP TRIGGER refuse BEFORE INSERT ON messages BEGIN SELECT RAISE(ABORT,'refused'); END");
                assert!(lost.finish().is_err());
                sql("DROP TRIGGER refuse");
                store.lock().unwrap().finish_task_turn(&sid, false, false).unwrap();
            }
            work(&Run::shared(store.clone(), &sid));
            drop(Arc::try_unwrap(store).ok().expect("the runs are over"));
            for _ in 0..2 {
                let store = data.open();
                assert_eq!(rows(&store, &sid, "assistant"), expected);
                assert!(rows(&store, &other, "assistant").is_empty());
                assert_eq!(count(&store, "live_replies"), 0);
            }
        }
    }

    #[test]
    fn a_failed_checkpoint_is_made_up_for_by_the_next_and_never_stops_the_run() {
        let (data, store, sid) = Data::new();
        let run = Run::new(store, &sid);
        run.text("one ");
        run.store.lock().unwrap().db.execute_batch("PRAGMA query_only=ON").unwrap();
        assert!(crate::checkpoint_live_reply(&run.store, &sid, &run.reply).is_err());
        run.store.lock().unwrap().db.execute_batch("PRAGMA query_only=OFF").unwrap();
        run.text("two");
        assert!(run.checkpoint());
        drop(run);
        assert_eq!(rows(&data.open(), &sid, "assistant"), ["one two"]);
    }

    #[test]
    fn a_checkpoint_writes_only_new_text_and_stays_as_bounded_as_the_reply() {
        let (data, store, sid) = Data::new();
        let run = Run::new(store, &sid);
        let mut sizes = Vec::new();
        for n in 0..40 {
            run.text(&format!("{n:02}é{}", "x".repeat(20_000)));
            assert!(run.checkpoint());
            sizes.push(20_004i64);
        }
        let kept: Vec<i64> = run.store.lock().unwrap().db.prepare("SELECT length(CAST(content AS BLOB)) FROM live_replies ORDER BY end_at").unwrap()
            .query_map([], |row| row.get(0)).unwrap().map(|row| row.unwrap()).collect();
        assert!(kept.iter().all(|size| *size == 20_004), "each row is one delta: {kept:?}");
        assert_eq!(kept.len(), 27, "older text than a saved reply keeps is gone");
        let expected = run.reply.lock().unwrap().pages.flatten(crate::loom::state_machine::LIVETAIL_MAX_BYTES);
        drop(run);
        assert_eq!(rows(&data.open(), &sid, "assistant"), [expected]);
    }

    #[test]
    fn deleting_the_thread_removes_its_checkpoint_and_delivery() {
        let (_data, store, sid) = Data::new();
        let entry = message_queue::add(&store, &sid, "later", &json!([])).unwrap();
        let run = Run::new(store, &sid);
        message_queue::take(&run.store.lock().unwrap(), &entry.id).unwrap();
        run.text("gone");
        run.checkpoint();
        let store = run.store.lock().unwrap();
        assert_eq!((count(&store, "live_replies"), count(&store, "queue_deliveries")), (1, 1));
        store.db.execute("DELETE FROM sessions WHERE id=?1", [&sid]).unwrap();
        assert_eq!((count(&store, "live_replies"), count(&store, "queue_deliveries")), (0, 0));
    }

    #[tokio::test(start_paused = true)]
    async fn a_growing_reply_is_checkpointed_every_two_seconds_and_a_quiet_one_never() {
        let (_data, store, sid) = Data::new();
        let run = Run::new(store, &sid);
        let _watch = run.watch();
        let parts = || count(&run.store.lock().unwrap(), "live_replies");
        let wait = |ms| tokio::time::sleep(Duration::from_millis(ms));
        wait(10_000).await;
        assert_eq!(parts(), 0, "nothing streamed");
        for tenth in 0..60 {
            run.text("word ");
            wait(100).await;
            assert!(parts() <= tenth / 20 + 1);
        }
        wait(2_000).await;
        assert!((3..=4).contains(&parts()), "6 s of text: {}", parts());
        let quiet = writes(&run.store.lock().unwrap());
        wait(60_000).await;
        assert_eq!(writes(&run.store.lock().unwrap()), quiet, "no write without new text");
        // A short reply that ends before its first checkpoint is written once, as a message.
        run.finish().unwrap();
        run.text("short");
        run.finish().unwrap();
        wait(10_000).await;
        assert_eq!(parts(), 0);
        assert_eq!(run.replies(), ["word ".repeat(60), "short".into()]);
    }

    #[tokio::test(start_paused = true)]
    async fn eight_streams_keep_their_own_replies_at_one_write_each_per_interval() {
        let (data, store, first) = Data::new();
        let project = store.session(&first).unwrap().project_id;
        let store = Arc::new(Mutex::new(store));
        let runs: Vec<Run> = (0..8).map(|_| {
            let sid = store.lock().unwrap().create_session(&project, "claude", "sonnet", "full").unwrap().id;
            Run::shared(store.clone(), &sid)
        }).collect();
        let watches: Vec<Watch> = runs.iter().map(Run::watch).collect();
        let before = writes(&store.lock().unwrap());
        for _ in 0..100 {
            for (n, run) in runs.iter().enumerate() { run.text(&format!("{n} ")); }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        tokio::time::sleep(EVERY).await;
        let written = writes(&store.lock().unwrap()) - before;
        assert!((8 * 5..=8 * 6).contains(&written), "10 s of eight streams: {written} rows");
        drop(watches);
        let sids: Vec<String> = runs.iter().map(|run| run.sid.clone()).collect();
        drop(runs);
        // The ended watches let go of the store at their next turn.
        tokio::time::sleep(Duration::from_millis(1)).await;
        drop(Arc::try_unwrap(store).ok().expect("nothing holds the store after the runs"));
        let store = data.open();
        for (n, sid) in sids.iter().enumerate() {
            assert_eq!(rows(&store, sid, "assistant"), [format!("{n} ").repeat(100)]);
        }
    }

    #[test]
    fn a_kill_at_any_step_of_a_delivery_leaves_the_message_once_or_held() {
        type Step = fn(&Store, &str, &message_queue::QueuedMessage);
        let take: Step = |store, _, entry| assert_eq!(message_queue::take(store, &entry.id).unwrap().text, entry.text);
        let restore: Step = |store, _, entry| drop(message_queue::restore(store, entry).unwrap());
        // The page and the native drains send the entry's text with its attachments' context after it.
        let send: Step = |store, sid, entry| { deliver(store, &entry.id, sid, "first\n\nAttached image: a.png (1 × 1)"); };
        let refused: Step = |store, sid, _| {
            store.db.execute_batch("CREATE TEMP TRIGGER refuse BEFORE INSERT ON messages BEGIN SELECT RAISE(ABORT,'refused'); END").unwrap();
            assert!(store.begin_task_turn(sid, "first").is_err());
            store.db.execute_batch("DROP TRIGGER refuse").unwrap();
        };
        // Also when it starts with the entry's text.
        let other: Step = |store, sid, _| { store.begin_task_turn(sid, "first of all").unwrap(); };
        let (both, second): (&[&str], &[&str]) = (&["first", "second"], &["second"]);
        // Steps, the queue afterwards, whether it is held, and the prompts in the thread.
        type Case<'a> = (&'a [Step], &'a [&'a str], bool, &'a [&'a str]);
        let cases: [Case; 7] = [
            (&[], both, false, &[]),
            (&[take], both, true, &[]),
            (&[take, refused], both, true, &[]),
            (&[take, restore], both, false, &[]),
            (&[take, other], both, true, &["first of all"]),
            (&[take, send], second, false, &["first\n\nAttached image: a.png (1 × 1)"]),
            (&[take, restore, take, send], second, false, &["first\n\nAttached image: a.png (1 × 1)"]),
        ];
        for (case, (steps, left, held, prompts)) in cases.iter().enumerate() {
            let (data, store, sid) = Data::new();
            let image = json!([{ "kind": "image", "id": "i", "name": "a.png" }]);
            let first = message_queue::insert(&store, &sid, "first", &image, Origin::Attended).unwrap();
            message_queue::add(&store, &sid, "second", &json!([])).unwrap();
            for step in *steps { step(&store, &sid, &first); }
            drop(store);
            for launch in 1..=3 {
                message_queue::set_queue_held(&sid, false);
                let store = data.open();
                let at = format!("case {case}, launch {launch}");
                assert_eq!(queued(&store, &sid), *left, "{at}");
                assert_eq!(rows(&store, &sid, "user"), *prompts, "{at}");
                assert_eq!(message_queue::is_queue_held(&sid), *held, "{at}");
                assert_eq!(count(&store, "queue_deliveries"), 0, "{at}");
                if left.len() == 2 {
                    let back = &message_queue::list(&store, Some(&sid)).unwrap()[0];
                    assert_eq!((&back.id, &back.attachments, back.created_at, back.unattended), (&first.id, &image, first.created_at, false), "{at}");
                }
            }
            message_queue::set_queue_held(&sid, false);
        }
    }

    #[test]
    fn only_the_prompt_that_carries_an_entry_completes_its_delivery() {
        use crate::architect::internal_turns::CoordinationKind;
        type Turn = fn(&Store, &str, &str);
        let others: [(&str, Turn); 5] = [
            ("typed", |store, sid, _| { store.begin_task_turn(sid, "go slower").unwrap(); }),
            ("another entry's", |store, sid, _| deliver(store, "someone-else", sid, "go")),
            ("a coordination turn", |store, sid, id| { DELIVERING.sync_scope(Some(id.into()), || store.begin_task_turn_with_kind(sid, "go", Some(CoordinationKind::Continue))).unwrap(); }),
            ("another thread's", |store, sid, id| {
                let other = store.create_session(&store.session(sid).unwrap().project_id, "claude", "sonnet", "full").unwrap().id;
                deliver(store, id, &other, "go");
            }),
            ("another process's", |store, sid, id| {
                store.db.execute("UPDATE queue_deliveries SET owner='another'", []).unwrap();
                deliver(store, id, sid, "go");
            }),
        ];
        // An attachment-only entry has no text to go by.
        for text in ["go", ""] {
            for (what, turn) in others {
                let (data, store, sid) = Data::new();
                let entry = message_queue::add(&store, &sid, text, &json!([{ "kind": "image", "id": "i", "name": "a.png" }])).unwrap();
                message_queue::take(&store, &entry.id).unwrap();
                turn(&store, &sid, &entry.id);
                assert_eq!(count(&store, "queue_deliveries"), 1, "{what} completed {text:?}");
                drop(store);
                let store = data.open();
                assert_eq!(message_queue::list(&store, Some(&sid)).unwrap()[0].id, entry.id, "{what}");
                assert!(message_queue::is_queue_held(&sid), "{what}");
                message_queue::set_queue_held(&sid, false);
            }
            let (data, store, sid) = Data::new();
            let entry = message_queue::add(&store, &sid, text, &json!([{ "kind": "image", "id": "i", "name": "a.png" }])).unwrap();
            message_queue::take(&store, &entry.id).unwrap();
            deliver(&store, &entry.id, &sid, "Attached image: a.png");
            drop(store);
            assert!(queued(&data.open(), &sid).is_empty(), "its own prompt completes {text:?}");
        }
    }

    /// `send_prompt` saves a plain turn on the blocking pool, where a task's own values are gone.
    #[tokio::test]
    async fn a_delivery_reaches_the_thread_that_saves_its_prompt() {
        let id = delivering(Some("entry".into()), async {
            tokio::task::spawn_blocking(carry(delivered_entry)).await.unwrap()
        }).await;
        assert_eq!((id.as_deref(), delivered_entry()), (Some("entry"), None));
        // Every sender of a taken entry says which one it sends.
        let squash = |source: &str| source.split_whitespace().collect::<String>();
        for (file, source, send) in [
            ("the page's send", include_str!("turn_launch.rs"), "letsend=crate::send_message_from(app,state,session_id,text,image_ids,moodboard_ids,origin);crate::live_checkpoint::delivering(queue_entry_id.clone(),send).await?;"),
            ("the page's team send", include_str!("architect.rs"), "crate::live_checkpoint::delivering(queue_entry_id.clone(),async{architect_start_from("),
            ("the page's steer", include_str!("message_queue.rs"), "crate::live_checkpoint::delivering(queue_entry_id,steer_task_from("),
            ("serve", include_str!("headless.rs"), "crate::live_checkpoint::delivering(Some(entry.id.clone()),send).await"),
            ("a bot", include_str!("bots/gateway.rs"), "crate::live_checkpoint::delivering(Some(entry.id.clone()),launch).await"),
            ("a phone", include_str!("remote/host.rs"), "withdrawn=Some(entry.id);"),
            ("a phone", include_str!("remote/host.rs"), "message_queue::send_withdrawn(&state,withdrawn,send).await"),
            ("a recipe", include_str!("remote/methods/tools.rs"), "crate::message_queue::send_withdrawn(&state,withdrawn,send).await"),
            ("a plain turn", include_str!("lib.rs"), "blocking(live_checkpoint::carry(move||{letroute=prepare_send_from("),
            ("a mirrored thread", include_str!("lib.rs"), "live_checkpoint::prompt_saved(&store,&session_id)"),
        ] {
            assert!(squash(source).contains(send), "{file}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_lock_folder_that_is_a_link_is_neither_read_nor_cleaned() {
        use std::os::unix::fs::symlink;
        let (data, store, sid) = Data::new();
        let entry = message_queue::add(&store, &sid, "waits", &json!([])).unwrap();
        message_queue::take(&store, &entry.id).unwrap();
        drop(store);
        let (live, elsewhere) = (data.db().with_added_extension("live"), data.0.join("elsewhere"));
        std::fs::remove_dir_all(&live).unwrap();
        std::fs::create_dir(&elsewhere).unwrap();
        let theirs = [elsewhere.join("notes.txt"), elsewhere.join(uuid::Uuid::new_v4().to_string())];
        for file in &theirs { std::fs::write(file, "keep").unwrap(); }
        symlink(&elsewhere, &live).unwrap();
        let held = File::options().write(true).open(&theirs[1]).unwrap();
        held.lock().unwrap();
        assert!(!another_process(&data.db()), "not a lock of ours");
        held.unlock().unwrap();
        let store = data.open();
        assert!(theirs.iter().all(|file| std::fs::read_to_string(file).unwrap() == "keep"));
        assert!(queued(&store, &sid).is_empty(), "whether its process runs is not known");
        drop(store);
        // Without the link it is a leftover again.
        std::fs::remove_file(&live).unwrap();
        assert_eq!(queued(&data.open(), &sid), ["waits"]);
        message_queue::set_queue_held(&sid, false);
    }

    #[test]
    fn a_start_removes_only_lock_files_from_the_lock_folder() {
        let (data, store, _) = Data::new();
        drop(store);
        let live = data.db().with_added_extension("live");
        std::fs::create_dir_all(&live).unwrap();
        let (left, folder, notes) = (live.join(uuid::Uuid::new_v4().to_string()), live.join(uuid::Uuid::new_v4().to_string()), live.join("notes.txt"));
        std::fs::write(&left, "").unwrap();
        std::fs::write(&notes, "keep").unwrap();
        std::fs::create_dir(&folder).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&notes, live.join(uuid::Uuid::new_v4().to_string())).unwrap();
        drop(data.open());
        assert!(!left.exists() && folder.is_dir());
        assert_eq!(std::fs::read_to_string(&notes).unwrap(), "keep");
        #[cfg(unix)]
        assert_eq!(std::fs::read_dir(&live).unwrap().flatten().filter(|entry| entry.file_type().unwrap().is_symlink()).count(), 1);
    }

    #[test]
    fn a_withdrawn_message_comes_back_after_a_kill_and_not_after_a_failed_send() {
        for killed in [true, false] {
            let (data, store, sid) = Data::new();
            let entry = message_queue::add(&store, &sid, "from the phone", &json!([])).unwrap();
            message_queue::withdraw(&store, &entry.id).unwrap();
            let state = crate::concurrent_task_tests::test_state().0;
            *state.store.lock().unwrap() = store;
            if !killed {
                let send = message_queue::send_withdrawn(&state, Some(entry.id), async { Err("refused".into()) });
                assert_eq!(tauri::async_runtime::block_on(send), Err("refused".to_string()), "the phone still has it");
            }
            drop(state);
            assert_eq!(queued(&data.open(), &sid).len(), usize::from(killed));
            assert_eq!(message_queue::is_queue_held(&sid), killed);
            message_queue::set_queue_held(&sid, false);
        }
    }

    #[test]
    fn several_deliveries_come_back_in_the_order_they_were_taken() {
        let (data, store, sid) = Data::new();
        let ids: Vec<String> = ["a", "b", "c"].iter().map(|text| message_queue::add(&store, &sid, text, &json!([])).unwrap().id).collect();
        message_queue::take(&store, &ids[0]).unwrap();
        message_queue::take(&store, &ids[1]).unwrap();
        drop(store);
        assert_eq!(queued(&data.open(), &sid), ["a", "b", "c"]);
    }

    #[test]
    fn a_second_process_leaves_the_first_ones_reply_and_delivery_alone() {
        let (data, store, sid) = Data::new();
        let entry = message_queue::add(&store, &sid, "sending", &json!([])).unwrap();
        message_queue::take(&store, &entry.id).unwrap();
        let other = store.create_session(&store.session(&sid).unwrap().project_id, "claude", "sonnet", "full").unwrap().id;
        let run = Run::new(store, &other);
        run.text("still ");
        run.checkpoint();

        let serve = data.open();
        assert!(queued(&serve, &sid).is_empty() && rows(&serve, &other, "assistant").is_empty());
        assert!(!message_queue::is_queue_held(&sid));
        // The first process goes on, and the second one being killed changes nothing either.
        drop(serve);
        run.text("here");
        run.checkpoint();
        run.finish().unwrap();
        deliver(&run.store.lock().unwrap(), &entry.id, &sid, "sending");
        let serve = data.open();
        assert_eq!((rows(&serve, &other, "assistant"), rows(&serve, &sid, "user")), (vec!["still here".into()], vec!["sending".into()]));
        assert!(queued(&serve, &sid).is_empty());
    }

    #[test]
    fn another_running_process_never_sends_a_returned_message_by_itself() {
        let (data, desktop, sid) = Data::new();
        let serve = data.open();
        let entry = message_queue::add(&serve, &sid, "once", &json!([])).unwrap();
        message_queue::take(&serve, &entry.id).unwrap();
        drop(serve);
        // `serve` starts again and gives the message back. The desktop, open all along, was never told.
        let again = Store::open(&data.db()).unwrap();
        assert_eq!(queued(&desktop, &sid), ["once"]);
        assert!(!message_queue::is_queue_held(&sid));
        assert!(message_queue::take(&desktop, &entry.id).is_err(), "the first automatic take");
        assert!(message_queue::is_queue_held(&sid));
        assert_eq!(queued(&desktop, &sid), ["once"]);
        // The person's own Send now or Resume then works.
        message_queue::set_queue_held(&sid, false);
        assert_eq!(message_queue::take(&desktop, &entry.id).unwrap().text, "once");
        drop(again);
    }

    #[test]
    fn the_0_3_199_shape_opens_and_0_3_199_reads_the_new_one() {
        let (data, store, sid) = Data::new();
        let entry = message_queue::add(&store, &sid, "from before", &json!([])).unwrap();
        store.db.execute_batch("DROP TABLE live_replies; DROP TABLE queue_deliveries;").unwrap();
        drop(store);
        let store = data.open();
        assert_eq!(queued(&store, &sid), ["from before"]);
        message_queue::take(&store, &entry.id).unwrap();
        let run = Run::new(store, &sid);
        run.text("partial");
        run.checkpoint();
        drop(run);
        // What 0.3.199 does with this file: the same version, foreign keys on, its own queries.
        {
            let old = rusqlite::Connection::open(data.db()).unwrap();
            old.execute_batch("PRAGMA foreign_keys=ON").unwrap();
            assert_eq!(old.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0)).unwrap(), 37);
            let sees: i64 = old.query_row("SELECT COUNT(*) FROM queued_messages", [], |row| row.get(0)).unwrap();
            assert_eq!(sees, 0, "it neither shows nor sends the message");
            old.execute("INSERT INTO messages(session_id,role,content,created_at) VALUES(?1,'user','meanwhile',1)", [&sid]).unwrap();
        }
        let store = data.open();
        assert_eq!((queued(&store, &sid), rows(&store, &sid, "assistant")), (vec!["from before".into()], vec!["partial".into()]));
        assert!(message_queue::is_queue_held(&sid));
        message_queue::set_queue_held(&sid, false);
    }

    #[test]
    fn checkpoint_retries_the_entire_reply_after_a_lock_error() {
        let (data, store, sid) = Data::new();
        let live = data.db().with_added_extension("live");
        fs::write(&live, "blocked").unwrap();
        let run = Run::new(store, &sid);
        run.text("first ");
        let failed = crate::checkpoint_live_reply(&run.store, &sid, &run.reply);
        fs::remove_file(live).unwrap();
        run.text("second");
        assert!(run.checkpoint());
        drop(run);
        assert_eq!(rows(&data.open(), &sid, "assistant"), ["first second"]);
        assert!(failed.is_err());
    }

    /// Something sits where the lock folder belongs, so nobody can lock a file there.
    #[test]
    fn a_message_that_cannot_be_protected_stays_queued_until_it_can_be() {
        let (data, store, sid) = Data::new();
        let live = data.db().with_added_extension("live");
        std::fs::write(&live, "in the way").unwrap();
        let entry = message_queue::add(&store, &sid, "waits", &json!([])).unwrap();
        for take in [message_queue::take, message_queue::withdraw] {
            assert!(take(&store, &entry.id).unwrap_err().contains("stays queued"));
            assert_eq!(queued(&store, &sid), ["waits"]);
            assert_eq!((count(&store, "queue_deliveries"), message_queue::deliveries(&sid), message_queue::is_queue_held(&sid)), (0, 0, false));
        }
        // A reply goes on without its checkpoint, and is saved as always.
        let other = store.create_session(&store.session(&sid).unwrap().project_id, "claude", "sonnet", "full").unwrap().id;
        let run = Run::new(store, &other);
        run.text("reply");
        assert!(crate::checkpoint_live_reply(&run.store, &other, &run.reply).is_err());
        run.finish().unwrap();
        assert_eq!(run.replies(), ["reply"]);
        // The next take tries again.
        std::fs::remove_file(&live).unwrap();
        let store = run.store.lock().unwrap();
        message_queue::take(&store, &entry.id).unwrap();
        assert_eq!(count(&store, "queue_deliveries"), 1);
    }

    #[test]
    fn the_queue_goes_on_unprotected_where_protection_is_impossible() {
        let memory = Store::open(Path::new(":memory:")).unwrap();
        let project = memory.add_project(&std::env::temp_dir()).unwrap();
        let sid = memory.create_session(&project.id, "claude", "sonnet", "full").unwrap().id;
        let entry = message_queue::add(&memory, &sid, "goes", &json!([])).unwrap();
        message_queue::take(&memory, &entry.id).unwrap();
        // A newer schema.
        let (_data, mut store, sid) = Data::new();
        store.trackers_usable = false;
        let entry = message_queue::add(&store, &sid, "goes", &json!([])).unwrap();
        message_queue::take(&store, &entry.id).unwrap();
        assert_eq!(count(&store, "queue_deliveries"), 0);
        // A file system without locks.
        assert!(never_locks(&TryLockError::Error(std::io::ErrorKind::Unsupported.into())));
        #[cfg(unix)]
        assert!(never_locks(&TryLockError::Error(std::io::Error::from_raw_os_error(libc::ENOTSUP))), "what the system says");
        assert!(!never_locks(&TryLockError::WouldBlock) && !never_locks(&TryLockError::Error(std::io::ErrorKind::PermissionDenied.into())));
    }

    #[test]
    fn a_lock_folder_that_cannot_be_read_counts_as_another_process() {
        let (data, store, _) = Data::new();
        drop(store);
        let live = data.db().with_added_extension("live");
        assert!(!another_process(&data.db()), "no folder, nobody");
        std::fs::write(&live, "").unwrap();
        assert!(another_process(&data.db()), "a file is in its place");
        std::fs::remove_file(&live).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::create_dir(&live).unwrap();
            std::fs::set_permissions(&live, PermissionsExt::from_mode(0o000)).unwrap();
            // Root reads it all the same.
            let refused = std::fs::read_dir(&live).is_err();
            assert_eq!(another_process(&data.db()), refused);
            std::fs::set_permissions(&live, PermissionsExt::from_mode(0o700)).unwrap();
            assert!(!another_process(&data.db()));
            // So does a lock file that cannot be opened, such as one another user made.
            let lock = live.join(uuid::Uuid::new_v4().to_string());
            std::fs::write(&lock, "").unwrap();
            assert!(!another_process(&data.db()), "nobody holds it");
            std::fs::set_permissions(&lock, PermissionsExt::from_mode(0o000)).unwrap();
            let refused = File::options().write(true).open(&lock).is_err();
            assert_eq!(another_process(&data.db()), refused);
        }
    }

    #[test]
    fn unreadable_delivery_and_reply_keys_do_not_block_other_threads() {
        let (data, store, bad) = Data::new();
        let project = store.session(&bad).unwrap().project_id;
        let good = store.create_session(&project, "claude", "sonnet", "full").unwrap().id;
        for sid in [&bad, &good] {
            save(&store, sid, &Part { generation: 1, end: 2, text: "ok".into() }).unwrap();
            for text in ["first", "second"] {
                let entry = message_queue::add(&store, sid, text, &json!([])).unwrap();
                message_queue::take(&store, &entry.id).unwrap();
            }
        }
        store.db.execute("UPDATE live_replies SET generation=x'ff' WHERE session_id=?1", [&bad]).unwrap();
        store.db.execute("UPDATE queue_deliveries SET owner=x'ff' WHERE session_id=?1 AND text='second'", [&bad]).unwrap();
        drop(store);
        let store = data.open();
        assert_eq!(rows(&store, &good, "assistant"), ["ok"]);
        assert_eq!(queued(&store, &good), ["first", "second"]);
        assert_eq!(count(&store, "live_replies"), 1);
        assert_eq!(count(&store, "queue_deliveries"), 2);
        assert!(message_queue::is_queue_held(&bad));
        assert!(!stranded(&store.db, &bad).is_ok_and(|ids| ids.is_empty()));
    }

    #[test]
    fn a_reply_removed_after_listing_leaves_no_empty_message() {
        let (data, store, sid) = Data::new();
        for generation in [1, 2] {
            save(&store, &sid, &Part { generation, end: 2, text: "ok".into() }).unwrap();
        }
        store.db.execute_batch("CREATE TRIGGER remove_next AFTER INSERT ON messages WHEN NEW.role='assistant'
            BEGIN DELETE FROM live_replies WHERE generation=2; END").unwrap();
        drop(store);
        assert_eq!(rows(&data.open(), &sid, "assistant"), ["ok"]);
    }

    /// Three threads of one dead owner: damaged attachments, nothing wrong, and an entry that cannot
    /// go back at all.
    #[test]
    fn failed_delivery_recovery_holds_later_messages_across_sessions() {
        let (data, store, damaged) = Data::new();
        let project = store.session(&damaged).unwrap().project_id;
        let [good, stuck] = [(); 2].map(|_| store.create_session(&project, "claude", "sonnet", "full").unwrap().id);
        let threads = [&damaged, &good, &stuck];
        for sid in threads {
            for text in ["first", "second", "later"] { message_queue::add(&store, sid, text, &json!([])).unwrap(); }
            for entry in &message_queue::list(&store, Some(sid)).unwrap()[..2] { message_queue::take(&store, &entry.id).unwrap(); }
        }
        store.db.execute("UPDATE queue_deliveries SET attachments='[{\"kind' WHERE session_id=?1 AND text='second'", [&damaged]).unwrap();
        store.db.execute_batch(&format!("CREATE TRIGGER refuse BEFORE INSERT ON queued_messages WHEN NEW.session_id='{stuck}' AND NEW.text='second' BEGIN SELECT RAISE(ABORT,'refused'); END")).unwrap();
        drop(store);
        for launch in 1..=2 {
            threads.iter().for_each(|sid| message_queue::set_queue_held(sid, false));
            let store = data.open();
            for sid in [&damaged, &good] {
                assert_eq!(queued(&store, sid), ["first", "second", "later"], "launch {launch}");
            }
            // "first" does not go back alone: "second" would later land in front of it.
            assert_eq!((queued(&store, &stuck), count(&store, "queue_deliveries")), (vec!["later".into()], 2), "launch {launch}");
            for sid in threads { assert!(message_queue::is_queue_held(sid), "launch {launch}"); }
            // `serve`: removing something else does not free the queue.
            assert_eq!(message_queue::release_returned_on_remove(&store, &stuck, true), None);
        }
        // Resumed by a person, the later message goes and the interrupted ones stay recorded.
        message_queue::set_queue_held(&stuck, false);
        let store = data.open();
        message_queue::set_queue_held(&stuck, false);
        let later = message_queue::list(&store, Some(&stuck)).unwrap().remove(0);
        message_queue::take(&store, &later.id).unwrap();
        message_queue::restore(&store, &later).unwrap();
        assert_eq!(count(&store, "queue_deliveries"), 2);
        store.db.execute_batch("DROP TRIGGER refuse").unwrap();
        drop(store);
        let store = data.open();
        assert_eq!((queued(&store, &stuck), count(&store, "queue_deliveries")), (vec!["first".into(), "second".into(), "later".into()], 0));
        for sid in threads {
            assert!(message_queue::is_queue_held(sid));
            message_queue::set_queue_held(sid, false);
        }
    }

    #[test]
    fn a_full_disk_holds_the_queue_until_a_start_with_space_gives_the_message_back() {
        let (data, store, small) = Data::new();
        let large = store.create_session(&store.session(&small).unwrap().project_id, "claude", "sonnet", "full").unwrap().id;
        let words = "x".repeat(200_000);
        for (sid, text) in [(&small, "small"), (&large, words.as_str())] {
            for text in [text, "later"] { message_queue::add(&store, sid, text, &json!([])).unwrap(); }
        }
        let killed = data.open();
        for sid in [&small, &large] {
            let entry = message_queue::list(&killed, Some(sid)).unwrap().remove(0);
            message_queue::take(&killed, &entry.id).unwrap();
        }
        drop(killed);
        store.db.execute_batch(backup::RESTORED_QUEUE).unwrap();
        store.db.execute_batch("VACUUM").unwrap();
        let pages: i64 = store.db.query_row("PRAGMA page_count", [], |row| row.get(0)).unwrap();
        store.db.query_row(&format!("PRAGMA max_page_count={pages}"), [], |_| Ok(())).unwrap();
        let error = recover(&store).unwrap_err();
        assert!(error.contains("full"), "{error}");
        assert_eq!((queued(&store, &small), queued(&store, &large)), (vec!["small".into(), "later".into()], vec!["later".to_string()]));
        assert_eq!(count(&store, "queue_deliveries"), 1);
        assert!(message_queue::is_queue_held(&large));
        backup::hold_restored(&store);
        assert!(message_queue::is_queue_held(&small), "as at every open");
        drop(store);
        let store = data.open();
        assert_eq!((queued(&store, &small), queued(&store, &large)), (vec!["small".into(), "later".into()], vec![words, "later".into()]));
        assert_eq!(count(&store, "queue_deliveries"), 0);
        for sid in [&small, &large] {
            assert!(message_queue::is_queue_held(sid));
            message_queue::set_queue_held(sid, false);
        }
    }

    /// The other process died after this one started, so no start has given its message back yet.
    #[test]
    fn a_message_another_process_died_with_holds_the_queue_at_the_next_take() {
        for fold in [false, true] {
            let (data, store, sid) = Data::new();
            for text in ["interrupted", "later"] { message_queue::add(&store, &sid, text, &json!([])).unwrap(); }
            let other = data.open();
            let [first, later]: [_; 2] = message_queue::list(&store, Some(&sid)).unwrap().try_into().unwrap();
            message_queue::take(&other, &first.id).unwrap();
            let fold_all = || {
                let transaction = store.db.unchecked_transaction().unwrap();
                message_queue::take_all_ready(&transaction, &sid, |_| true).unwrap().len()
            };
            assert_eq!(fold_all(), 1, "the other process still runs");
            drop(other);
            if fold { assert_eq!(fold_all(), 0) } else { assert!(message_queue::take(&store, &later.id).is_err()) }
            assert!(message_queue::is_queue_held(&sid));
            assert_eq!((queued(&store, &sid), count(&store, "queue_deliveries")), (vec!["later".into()], 1));
            message_queue::set_queue_held(&sid, false);
            message_queue::take(&store, &later.id).unwrap();
            message_queue::restore(&store, &later).unwrap();
            drop(store);
            assert_eq!(queued(&data.open(), &sid), ["interrupted", "later"]);
            message_queue::set_queue_held(&sid, false);
        }
    }

    /// Killed after the gateway marked a bot's work as running and before its prompt was saved.
    #[test]
    fn given_back_bot_work_waits_again_and_that_of_a_copy_fails() {
        use crate::bots::shared_channels::{self, Running};
        for (linked, copy, rename, edited) in [(false, false, false, false), (true, false, false, false), (true, true, false, false), (true, false, true, false), (true, false, true, true)] {
            let (data, store, sid) = Data::new();
            let project = store.session(&sid).unwrap().project_id;
            let from = store.create_session(&project, "claude", "sonnet", "full").unwrap().id;
            for bot in ["a", "b"] {
                store.db.execute("INSERT INTO bots(id,name,project_id,provider,model,mode,created_at,updated_at) VALUES(?1,?1,?2,'claude','default','ask',1,1)", [bot, &project]).unwrap();
            }
            let channel = shared_channels::create(&store, "launch", &["b".into()]).unwrap();
            store.db.execute("INSERT INTO bot_shared_channel_messages(id,channel_id,kind,text,status,created_at) VALUES('post',?1,'user','draft it','queued',1)", [&channel.id]).unwrap();
            // An older run of the same words that a usage limit holds stays as it is until startup ends it.
            for (id, status, at) in [("old", "in_progress", 1), ("new", "queued", 2)] {
                store.db.execute("INSERT INTO bot_shared_channel_deliveries(id,channel_id,message_id,bot_id,session_id,status,created_at,updated_at) VALUES(?1,?2,'post','b',?3,?4,?5,?5)", params![id, channel.id, sid, status, at]).unwrap();
            }
            store.db.execute("INSERT INTO bot_messages(id,source_bot_id,target_bot_id,source_session_id,target_session_id,source_channel_id,source_external_id,text,status,depth,created_at,updated_at) VALUES('direct','a','b',?1,?2,'desktop','desktop','help','queued',1,1,1)", [&from, &sid]).unwrap();
            let work = [("Work requested in #launch:\n\ndraft it", Running::Delivery("new".into())), ("Message from a:\n\nhelp", Running::Message("direct".into()))];
            for (text, request) in &work {
                let id = match request { Running::Delivery(id) | Running::Message(id) => id.as_str() };
                let entry = message_queue::add_as(&store, linked.then_some(id), &sid, text, &json!([])).unwrap();
                if edited {
                    // Older builds edited only the queue row and left the request queued.
                    store
                        .db
                        .execute(
                            "UPDATE queued_messages SET text='private' WHERE id=?1",
                            [&entry.id],
                        )
                        .unwrap();
                }
                message_queue::take(&store, &entry.id).unwrap();
                // Simulate an older build that promoted even a rewritten entry.
                assert_eq!(shared_channels::promote_entry(&store, &sid, text, Some(id)).as_ref(), Some(request));
            }
            if rename {
                store.db.execute_batch("UPDATE bots SET name='renamed' WHERE id='a'; UPDATE bot_shared_channels SET name='renamed'").unwrap();
            }
            if copy {
                store.db.execute("UPDATE queue_deliveries SET owner='restored-'||owner", []).unwrap();
            }
            drop(store);

            let store = data.open();
            crate::bots::recover_at_startup(&store).unwrap();
            let status = |table: &str, id: &str| store.db.query_row(&format!("SELECT status FROM {table} WHERE id=?1"), [id], |row| row.get::<_, String>(0)).unwrap();
            let expected = if !linked || copy || edited { "failed" } else { "queued" };
            assert_eq!([status("bot_shared_channel_deliveries", "new"), status("bot_messages", "direct"), status("bot_shared_channel_messages", "post")], [expected; 3], "copy: {copy}");
            assert_eq!(status("bot_shared_channel_deliveries", "old"), "failed");
            assert!(message_queue::is_queue_held(&sid));
            // Only a matching, unedited entry from this database takes its request along again.
            message_queue::set_queue_held(&sid, false);
            for ((text, request), entry) in work.iter().zip(message_queue::list(&store, Some(&sid)).unwrap()) {
                let text = if edited { "private" } else { *text };
                assert_eq!(message_queue::take(&store, &entry.id).unwrap().text, text);
                assert_eq!(shared_channels::promote_entry(&store, &sid, text, Some(&entry.id)).as_ref(), (linked && !copy && !edited).then_some(request));
            }
        }
    }

    /// The process the next test kills.
    #[test]
    fn killed_child() {
        let Some(db) = std::env::var_os("PANDACODE_LIVE_CHILD") else { return };
        let store = Store::open(std::path::Path::new(&db)).unwrap();
        let entry = message_queue::list(&store, None).unwrap().remove(0);
        message_queue::take(&store, &entry.id).unwrap();
        let run = Run::new(store, &std::env::var("PANDACODE_LIVE_RUN").unwrap());
        run.text("so far");
        run.checkpoint();
        std::fs::write(PathBuf::from(db).with_extension("ready"), "").unwrap();
        println!("ready");
        let _ = std::io::stdin().read_line(&mut String::new());
    }

    #[test]
    fn a_killed_process_leaves_its_reply_and_message() {
        use std::io::BufRead;
        let (data, store, sid) = Data::new();
        let project = store.session(&sid).unwrap().project_id;
        let running = store.create_session(&project, "claude", "sonnet", "full").unwrap().id;
        message_queue::add(&store, &sid, "taken", &json!([])).unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "live_checkpoint::tests::killed_child", "--nocapture"])
            .env("PANDACODE_LIVE_CHILD", data.db()).env("PANDACODE_LIVE_RUN", &running)
            .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
        let out = std::io::BufReader::new(child.stdout.take().unwrap());
        assert!(out.lines().any(|line| line.unwrap().contains("ready")));
        // While it lives, another start takes nothing from it.
        let beside = data.open();
        assert!(queued(&beside, &sid).is_empty() && rows(&beside, &running, "assistant").is_empty());
        child.kill().unwrap();
        child.wait().unwrap();
        drop((beside, store));
        let store = data.open();
        assert_eq!((queued(&store, &sid), rows(&store, &running, "assistant")), (vec!["taken".into()], vec!["so far".into()]));
        assert!(message_queue::is_queue_held(&sid));
        message_queue::set_queue_held(&sid, false);
    }
}
