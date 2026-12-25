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
use rusqlite::{params, Connection, TransactionBehavior};
use std::{
    fs::{self, File, TryLockError},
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

/// None for an in-memory database, which no other process can open.
fn folder(store: &Store) -> Option<PathBuf> {
    let path = store.db.path().filter(|path| !path.is_empty())?;
    Some(Path::new(path).with_added_extension("live"))
}

fn claim(store: &Store) -> Result<Owner> {
    let Some(dir) = folder(store) else {
        return Ok(Owner { id: crate::storage::id(), _lock: None });
    };
    backup::private_folder(&dir).map_err(text)?;
    // A starting process may remove the file between its creation and the lock (`recover`).
    for _ in 0..8 {
        let id = crate::storage::id();
        let file = dir.join(&id);
        let lock = File::options().create_new(true).write(true).open(&file).map_err(text)?;
        if lock.try_lock().is_ok() && file.exists() {
            OWN.lock().unwrap_or_else(|e| e.into_inner()).push(id.clone());
            return Ok(Owner { id, _lock: Some(lock) });
        }
    }
    Err("its lock file could not be locked".into())
}

/// Claimed at the first write, or at start by [`claim_now`]. None (logged once) turns this off for
/// the process: runs and the queue work without it.
fn owner(store: &Store) -> Option<&str> {
    let claimed = store.live_owner.get_or_init(|| {
        if !store.trackers_usable {
            return None;
        }
        claim(store).map_err(|error| eprintln!("PandaCode: replies and queued messages are not protected against a kill: {error}")).ok()
    });
    claimed.as_ref().map(|owner| owner.id.as_str())
}

/// Whether the process that wrote `owner`'s rows still runs. Unsure counts as running: its rows
/// wait for a later start.
fn alive(dir: Option<&Path>, owner: &str) -> bool {
    // A restored copy renames its owners (`backup::settle_copy`): they never run.
    let Some(dir) = dir.filter(|_| uuid::Uuid::parse_str(owner).is_ok()) else { return false };
    match File::options().write(true).open(dir.join(owner)) {
        Ok(file) => file.try_lock().is_err(),
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    }
}

/// The lock files this process holds: never another process's.
static OWN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Takes this process's lock now rather than at the first write, so that a restore by another
/// process sees it run ([`another_process`]). For the desktop and `serve`, once their store is open.
pub(crate) fn claim_now(store: &Store) {
    owner(store);
}

/// Whether another process that runs on the database at `db` holds its lock now. A lock file
/// nobody holds (left by a kill), one this process holds and one that cannot be checked do not count.
pub(crate) fn another_process(db: &Path) -> bool {
    // SQLite names the database by its real path, which can differ from `db`.
    let real = db.parent().and_then(|dir| fs::canonicalize(dir).ok()).zip(db.file_name()).map(|(dir, name)| dir.join(name));
    let mut dirs = vec![db.with_added_extension("live")];
    if let Some(real) = real.map(|real| real.with_added_extension("live")).filter(|real| *real != dirs[0]) {
        dirs.push(real);
    }
    let own = OWN.lock().unwrap_or_else(|e| e.into_inner()).clone();
    dirs.iter().filter_map(|dir| fs::read_dir(dir).ok()).flatten().flatten().any(|entry| {
        !own.iter().any(|id| entry.file_name() == id.as_str())
            && File::options().write(true).open(entry.path()).is_ok_and(|file| matches!(file.try_lock(), Err(TryLockError::WouldBlock)))
    })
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
    let Some(owner) = owner(store) else { return Ok(()) };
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

/// Keeps a taken entry until its prompt is saved. Call it in the transaction that takes it.
pub(crate) fn record_delivery(store: &Store, entry: &QueuedMessage) -> Result<()> {
    let Some(owner) = owner(store) else { return Ok(()) };
    store.db.prepare_cached("INSERT OR REPLACE INTO queue_deliveries(id,session_id,owner,text,attachments,created_at,updated_at,unattended) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)")
        .and_then(|mut insert| insert.execute(params![entry.id, entry.session_id, owner, entry.text, entry.attachments.to_string(), entry.created_at, entry.updated_at, entry.unattended]))
        .map(drop).map_err(text)
}

/// Forgets a taken entry that is back in its queue. Call it in the transaction that restores it.
pub(crate) fn forget_delivery(store: &Store, id: &str) -> Result<()> {
    let Some(Some(_)) = store.live_owner.get() else { return Ok(()) };
    store.db.prepare_cached("DELETE FROM queue_deliveries WHERE id=?1").and_then(|mut delete| delete.execute([id])).map(drop).map_err(text)
}

/// Forgets the delivery that `prompt` completes. Call it in the transaction that saves `prompt`.
// ponytail: matched by text, since senders put only context after an entry's text; the entry's id
// would have to go through every launch path. A prompt typed while an entry is on its way that
// starts with the entry's text (any prompt, for an attachment-only entry) also matches.
pub(crate) fn prompt_saved(store: &Store, sid: &str, prompt: &str) -> Result<()> {
    let Some(Some(owner)) = store.live_owner.get() else { return Ok(()) };
    let mut query = store.db.prepare_cached("SELECT id,text FROM queue_deliveries WHERE session_id=?1 AND owner=?2 ORDER BY length(text) DESC,rowid").map_err(text)?;
    let taken = query.query_map([sid, &owner.id], |row| Ok((row.get(0)?, row.get(1)?))).and_then(|rows| rows.collect::<rusqlite::Result<Vec<(String, String)>>>()).map_err(text)?;
    match taken.iter().find(|(_, sent)| prompt.trim_start().starts_with(sent.trim())) {
        Some((id, _)) => forget_delivery(store, id),
        None => Ok(()),
    }
}

/// Gives back what processes that no longer run left behind, each owner in one transaction, and
/// removes their lock files. A reply becomes its thread's last message; recovery has already
/// marked the run interrupted. A message goes to the front of its queue, listed in
/// `restored_queue` like one from a restored copy, so nothing sends it automatically.
pub(crate) fn recover(store: &Store) -> Result<()> {
    if !store.trackers_usable {
        return Ok(());
    }
    let dir = folder(store);
    let owners: Vec<String> = store.db.prepare("SELECT owner FROM live_replies UNION SELECT owner FROM queue_deliveries")
        .and_then(|mut query| query.query_map([], |row| row.get(0))?.collect()).map_err(text)?;
    for owner in owners.iter().filter(|owner| !alive(dir.as_deref(), owner)) {
        store.in_transaction_immediate(|| {
            give_back_replies(store, owner)?;
            give_back_messages(store, owner)
        })?;
    }
    for entry in dir.and_then(|dir| fs::read_dir(dir).ok()).into_iter().flatten().flatten() {
        let Ok(file) = File::options().write(true).open(entry.path()) else { continue };
        match file.try_lock() {
            Ok(()) => drop(fs::remove_file(entry.path())),
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(error)) => eprintln!("PandaCode: could not check a live lock file: {error}"),
        }
    }
    Ok(())
}

fn give_back_replies(store: &Store, owner: &str) -> Result<()> {
    let replies: Vec<(String, i64, i64)> = store.db.prepare("SELECT session_id,generation,MAX(saved_at) FROM live_replies WHERE owner=?1 GROUP BY session_id,generation ORDER BY session_id,generation")
        .and_then(|mut query| query.query_map([owner], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?.collect()).map_err(text)?;
    for (sid, generation, saved_at) in replies {
        let parts: Vec<String> = store.db.prepare_cached("SELECT content FROM live_replies WHERE session_id=?1 AND owner=?2 AND generation=?3 ORDER BY end_at")
            .and_then(|mut query| query.query_map(params![sid, owner, generation], |row| Ok(String::from_utf8_lossy(row.get_ref(0)?.as_bytes()?).into_owned()))?.collect()).map_err(text)?;
        let reply = parts.concat();
        let kept = &reply[reply.ceil_char_boundary(reply.len().saturating_sub(LIVETAIL_MAX_BYTES))..];
        store.db.execute("INSERT INTO messages(session_id,role,content,created_at) VALUES(?1,'assistant',?2,?3)", params![sid, kept, saved_at]).map_err(text)?;
    }
    store.db.execute("DELETE FROM live_replies WHERE owner=?1", [owner]).map(drop).map_err(text)
}

fn give_back_messages(store: &Store, owner: &str) -> Result<()> {
    // The last one taken goes back first, so the first one taken ends up in front.
    let ids: Vec<String> = store.db.prepare("SELECT id FROM queue_deliveries WHERE owner=?1 ORDER BY rowid DESC")
        .and_then(|mut query| query.query_map([owner], |row| row.get(0))?.collect()).map_err(text)?;
    if ids.is_empty() {
        return Ok(());
    }
    store.db.execute_batch(backup::RESTORED_QUEUE).map_err(text)?;
    for id in ids {
        store.db.execute(
            "INSERT INTO queued_messages(id,session_id,position,text,attachments,created_at,updated_at,unattended)
             SELECT id,session_id,(SELECT COALESCE(MIN(position),1)-1 FROM queued_messages q WHERE q.session_id=d.session_id),text,attachments,created_at,updated_at,unattended
             FROM queue_deliveries d WHERE id=?1 ON CONFLICT(id) DO NOTHING", [&id]).map_err(text)?;
        store.db.execute("INSERT OR IGNORE INTO restored_queue VALUES(?1)", [&id]).map_err(text)?;
        store.db.execute("DELETE FROM queue_deliveries WHERE id=?1", [&id]).map_err(text)?;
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
        let send: Step = |store, sid, _| { store.begin_task_turn(sid, "first\n\nAttached image: a.png (1 × 1)").unwrap(); };
        let refused: Step = |store, sid, _| {
            store.db.execute_batch("CREATE TEMP TRIGGER refuse BEFORE INSERT ON messages BEGIN SELECT RAISE(ABORT,'refused'); END").unwrap();
            assert!(store.begin_task_turn(sid, "first").is_err());
            store.db.execute_batch("DROP TRIGGER refuse").unwrap();
        };
        let other: Step = |store, sid, _| { store.begin_task_turn(sid, "typed instead").unwrap(); };
        let (both, second): (&[&str], &[&str]) = (&["first", "second"], &["second"]);
        // Steps, the queue afterwards, whether it is held, and the prompts in the thread.
        type Case<'a> = (&'a [Step], &'a [&'a str], bool, &'a [&'a str]);
        let cases: [Case; 7] = [
            (&[], both, false, &[]),
            (&[take], both, true, &[]),
            (&[take, refused], both, true, &[]),
            (&[take, restore], both, false, &[]),
            (&[take, other], both, true, &["typed instead"]),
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
        run.store.lock().unwrap().begin_task_turn(&sid, "sending").unwrap();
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
