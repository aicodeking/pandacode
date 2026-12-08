//! Durable queue tests: validation, ordering, holds and delivery.
use super::*;
use serde_json::json;
use std::path::Path;

fn store() -> (Store, String) {
    let store = Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap();
    let task = store.create_session(&project.id, "claude", "sonnet", "full").unwrap();
    (store, task.id)
}

fn reject_commits(store: &Store) {
    // The bundled SQLite exposes this hook without rusqlite's optional hooks feature.
    unsafe extern "C" fn reject_commit(_: *mut std::ffi::c_void) -> std::ffi::c_int {
        1
    }
    // SAFETY: The connection is live and the callback uses no context or borrowed data.
    unsafe {
        rusqlite::ffi::sqlite3_commit_hook(
            store.db.handle(),
            Some(reject_commit),
            std::ptr::null_mut(),
        );
    }
}

#[test]
fn withdraw_preserves_queue_when_row_decoding_fails() {
    let (store, task) = store();
    store.db.execute(
        "INSERT INTO queued_messages(id,session_id,text,attachments,created_at,updated_at,position)
         VALUES('bad',?1,X'deadbeef','[]',1,1,0)",
        [&task],
    ).unwrap();

    assert!(withdraw(&store, "bad").is_err());
    let text: Vec<u8> = store.db.query_row(
        "SELECT text FROM queued_messages WHERE id='bad'",
        [],
        |row| row.get(0),
    ).unwrap();
    assert_eq!(text, [0xde, 0xad, 0xbe, 0xef]);
}

#[test]
fn rejected_delete_commit_preserves_queue_and_delivery_count() {
    let (store, task) = store();
    let entry = add(&store, &task, "pending", &json!([])).unwrap();
    reject_commits(&store);
    let result = withdraw(&store, &entry.id);
    assert_eq!(get(&store, &entry.id).unwrap(), entry);
    assert_eq!(deliveries(&task), 0);
    assert!(result.is_err(), "withdraw must report the rejected commit");
}

#[test]
fn rejected_delivery_commit_preserves_queue_and_delivery_count() {
    let (store, task) = store();
    let entry = add(&store, &task, "pending", &json!([])).unwrap();
    reject_commits(&store);
    let result = remove_delivered(&store, &entry.id);
    assert_eq!(get(&store, &entry.id).unwrap(), entry);
    assert_eq!(deliveries(&task), 0);
    assert!(result.is_err(), "remove_delivered must report the rejected commit");
}

#[test]
fn queue_hold_reasons_are_normalized_and_cleared() {
    let session_id = crate::storage::id();
    for reason in ["failed", "limited", "restart", "reset", "stopped"] {
        set_queue_hold_state(&session_id, true, Some(reason));
        assert!(is_queue_held(&session_id));
        assert_eq!(queue_hold_reason(&session_id).as_deref(), Some(reason));
        assert_eq!(queue_holds_snapshot().get(&session_id).map(String::as_str), Some(reason));
    }

    for invalid in [Some("unknown"), Some(""), None] {
        set_queue_hold_state(&session_id, true, invalid);
        assert_eq!(queue_hold_reason(&session_id).as_deref(), Some("stopped"));
    }

    set_queue_hold_state(&session_id, false, Some("failed"));
    assert!(!is_queue_held(&session_id));
    assert_eq!(queue_hold_reason(&session_id), None);
    assert!(!queue_holds_snapshot().contains_key(&session_id));

    set_queue_held(&session_id, true);
    assert_eq!(queue_hold_reason(&session_id).as_deref(), Some("stopped"));
    set_queue_held(&session_id, false);
    assert!(!is_queue_held(&session_id));
}

#[test]
fn delayed_reset_keeps_its_sequence_after_resume() {
    let session_id = crate::storage::id();
    let limited_seq = set_queue_hold_state(&session_id, true, Some("limited"));
    let reset_seq = transition_queue_hold_reason(&session_id, "limited", "reset").unwrap();
    let clear_seq = set_queue_hold_state(&session_id, false, None);

    // Resume can be emitted first if the reset notification was delayed after unlocking.
    let emitted = [(false, clear_seq), (true, reset_seq)];
    assert_eq!(emitted.iter().max_by_key(|event| event.1), Some(&(false, clear_seq)));
    assert!(limited_seq < reset_seq && reset_seq < clear_seq);
    assert!(!is_queue_held(&session_id));
}

#[test]
fn conditional_hold_mutations_sequence_only_successful_changes() {
    let session_id = crate::storage::id();
    assert_eq!(clear_queue_hold_if(&session_id, &["limited"]), None);

    let hold_seq = hold_queue_if_unheld(&session_id, "limited").unwrap();
    assert_eq!(hold_queue_if_unheld(&session_id, "failed"), None);
    assert_eq!(clear_queue_hold_if(&session_id, &["failed"]), None);

    let clear_seq = clear_queue_hold_if(&session_id, &["limited"]).unwrap();
    assert_eq!(clear_queue_hold_if(&session_id, &["limited"]), None);
    let next_hold_seq = hold_queue_if_unheld(&session_id, "failed").unwrap();
    assert!(hold_seq < clear_seq && clear_seq < next_hold_seq);
    set_queue_hold_state(&session_id, false, None);
}

#[test]
fn atomic_queue_hold_transitions_respect_current_state() {
    let session_id = crate::storage::id();

    // Unheld: transition and conditional clear are no-ops; hold_queue_if_unheld succeeds.
    assert_eq!(transition_queue_hold_reason(&session_id, "limited", "reset"), None);
    assert_eq!(queue_hold_reason(&session_id), None);
    assert_eq!(clear_queue_hold_if(&session_id, &["limited", "reset", "restart"]), None);
    assert_eq!(queue_hold_reason(&session_id), None);

    assert!(hold_queue_if_unheld(&session_id, "limited").is_some());
    assert_eq!(queue_hold_reason(&session_id).as_deref(), Some("limited"));
    // Already held: hold_queue_if_unheld leaves existing reason untouched.
    assert_eq!(hold_queue_if_unheld(&session_id, "failed"), None);
    assert_eq!(queue_hold_reason(&session_id).as_deref(), Some("limited"));

    // Non-matching `from` leaves the hold unchanged.
    assert_eq!(transition_queue_hold_reason(&session_id, "failed", "reset"), None);
    assert_eq!(queue_hold_reason(&session_id).as_deref(), Some("limited"));

    // Matching `from` transitions to normalized `to`.
    assert!(transition_queue_hold_reason(&session_id, "limited", "reset").is_some());
    assert_eq!(queue_hold_reason(&session_id).as_deref(), Some("reset"));
    assert_eq!(transition_queue_hold_reason(&session_id, "limited", "reset"), None);
    assert_eq!(queue_hold_reason(&session_id).as_deref(), Some("reset"));

    // Unknown target reason normalizes to "stopped".
    assert!(transition_queue_hold_reason(&session_id, "reset", "unknown").is_some());
    assert_eq!(queue_hold_reason(&session_id).as_deref(), Some("stopped"));

    // clear_queue_hold_if ignores non-matching reasons and empty slices.
    assert_eq!(clear_queue_hold_if(&session_id, &[]), None);
    assert_eq!(clear_queue_hold_if(&session_id, &["limited", "reset", "restart"]), None);
    assert_eq!(queue_hold_reason(&session_id).as_deref(), Some("stopped"));

    // Matching reason clears the hold.
    for reason in ["limited", "reset", "restart"] {
        set_queue_hold_state(&session_id, true, Some(reason));
        assert!(clear_queue_hold_if(&session_id, &["limited", "reset", "restart"]).is_some());
        assert!(!is_queue_held(&session_id));
        assert_eq!(queue_hold_reason(&session_id), None);
    }

    // hold_queue_if_unheld normalizes unknown reasons to "stopped".
    assert!(hold_queue_if_unheld(&session_id, "unknown").is_some());
    assert_eq!(queue_hold_reason(&session_id).as_deref(), Some("stopped"));
    assert_eq!(hold_queue_if_unheld(&session_id, "failed"), None);
    assert_eq!(queue_hold_reason(&session_id).as_deref(), Some("stopped"));

    set_queue_hold_state(&session_id, false, None);
    assert!(!is_queue_held(&session_id));
}

#[test]
fn batch_take_respects_usage_limits_and_stays_within_its_session() {
    let (store, task) = store();
    let parent = store.session(&task).unwrap().project_id;
    let other = store.create_session(&parent, "claude", "sonnet", "full").unwrap();
    let queued = add(&store, &task, "steering", &json!([])).unwrap();
    let elsewhere = add(&store, &other.id, "elsewhere", &json!([])).unwrap();
    for until in [None, Some(crate::storage::now() + 60_000)] {
        store.set_limited(&task, until).unwrap();
        let transaction = store.db.unchecked_transaction().unwrap();
        assert!(take_all_ready(&transaction, &task, |_| true).unwrap().is_empty());
        transaction.commit().unwrap();
        assert_eq!(list(&store, Some(&task)).unwrap(), std::slice::from_ref(&queued));
    }
    store.set_limited(&task, Some(crate::storage::now() - 1)).unwrap();
    let transaction = store.db.unchecked_transaction().unwrap();
    assert_eq!(take_all_ready(&transaction, &task, |_| true).unwrap(), [queued]);
    transaction.commit().unwrap();
    assert_eq!(list(&store, None).unwrap(), [elsewhere]);
}

#[test]
fn queues_keep_order_and_survive_reorder_edit_and_take() {
    let (store, task) = store();
    let first = add(&store, &task, "first", &json!([])).unwrap();
    let second = add(&store, &task, "second", &json!([{"kind":"image","id":"abc"}])).unwrap();
    let third = add(&store, &task, "third", &json!([])).unwrap();
    assert_eq!(list(&store, Some(&task)).unwrap().iter().map(|e| e.text.as_str()).collect::<Vec<_>>(), ["first", "second", "third"]);
    let order = reorder(&store, &task, &[third.id.clone(), first.id.clone(), second.id.clone()]).unwrap();
    assert_eq!(order.iter().map(|e| e.text.as_str()).collect::<Vec<_>>(), ["third", "first", "second"]);
    assert!(reorder(&store, &task, std::slice::from_ref(&first.id)).is_err(), "a partial order is refused");
    let edited = update(&store, &second.id, "second, edited", &json!([])).unwrap();
    assert_eq!(edited.attachments, json!([]));
    assert_eq!(deliveries(&task), 0);
    let taken = take(&store, &third.id).unwrap();
    assert_eq!(taken.text, "third");
    assert_eq!(deliveries(&task), 1, "a delivery is counted for its task");
    assert!(take(&store, &third.id).is_err(), "an entry is delivered once");
    assert_eq!(deliveries(&task), 1, "a failed take is not a delivery");
    assert_eq!(list(&store, None).unwrap().len(), 2);
    // A new message goes to the end even after reordering.
    assert_eq!(add(&store, &task, "fourth", &json!([])).unwrap().position, 3);
}

#[test]
fn a_failed_delivery_restores_the_entry_to_the_front() {
    let (store, task) = store();
    let first = add(&store, &task, "first", &json!([{"kind":"image","id":"abc"}])).unwrap();
    add(&store, &task, "second", &json!([])).unwrap();
    let taken = take(&store, &first.id).unwrap();
    add(&store, &task, "third", &json!([])).unwrap();
    let restored = restore(&store, &taken).unwrap();
    assert_eq!((restored.id.as_str(), restored.attachments.clone(), restored.created_at), (first.id.as_str(), json!([{"kind":"image","id":"abc"}]), first.created_at));
    assert_eq!(list(&store, Some(&task)).unwrap().iter().map(|e| e.text.as_str()).collect::<Vec<_>>(), ["first", "second", "third"]);
    assert!(restore(&store, &restored).is_err(), "an entry still queued is not duplicated");
    // After a reorder it still lands first, and new messages still go last.
    let taken = take(&store, &first.id).unwrap();
    let ids: Vec<String> = list(&store, Some(&task)).unwrap().into_iter().rev().map(|e| e.id).collect();
    reorder(&store, &task, &ids).unwrap();
    restore(&store, &taken).unwrap();
    assert_eq!(list(&store, Some(&task)).unwrap().iter().map(|e| e.text.as_str()).collect::<Vec<_>>(), ["first", "third", "second"]);
    assert_eq!(add(&store, &task, "fourth", &json!([])).unwrap().position, 2);
}

/// Round 21: only real deliveries move the count queue Undo compares. A failed launch's
/// restore undoes its take, a sender taking back its own just-queued entry (the run ended
/// in between) counts nothing, and an Undo's reinsert leaves the count alone.
#[test]
fn only_real_deliveries_are_counted() {
    let (store, task) = store();
    let first = add(&store, &task, "first", &json!([])).unwrap();
    let taken = take(&store, &first.id).unwrap();
    assert_eq!(deliveries(&task), 1);
    restore(&store, &taken).unwrap();
    assert_eq!(deliveries(&task), 0, "a failed launch is not a delivery");
    assert!(restore(&store, &taken).is_err());
    assert_eq!(deliveries(&task), 0, "a refused restore changes nothing");
    let raced = add(&store, &task, "raced", &json!([])).unwrap();
    assert_eq!(withdraw(&store, &raced.id).unwrap().text, "raced");
    assert_eq!(deliveries(&task), 0, "taking back a just-queued entry to send it directly is not a queue delivery");
    assert!(withdraw(&store, &raced.id).is_err(), "withdrawn once");
    let removed = list(&store, Some(&task)).unwrap().remove(0);
    remove(&store, &removed.id).unwrap();
    reinsert(&store, &removed).unwrap();
    assert_eq!(deliveries(&task), 0, "an Undo's reinsert is not a delivery either");
    take(&store, &first.id).unwrap();
    assert_eq!(deliveries(&task), 1);
    // The race fallbacks never count, and the desktop's failed launch goes through restore.
    let host = include_str!("../remote/host.rs");
    let deliver = &host[host.find("async fn deliver_prompt").unwrap()..];
    let deliver = &deliver[..deliver.find("\n}\n").unwrap()];
    assert!(deliver.contains("message_queue::withdraw(") && !deliver.contains("message_queue::take("));
    let tools = include_str!("../remote/methods/tools.rs");
    assert!(!tools.contains("message_queue::take("));
    let source = include_str!("../message_queue.rs");
    let command = &source[source.find("pub async fn queue_restore").unwrap()..];
    assert!(command[..command.find("\n}\n").unwrap()].contains("restore(&store, &entry)"));
    let composer = include_str!("../remote/methods/composer.rs");
    assert!(composer.contains("message_queue::reinsert(store, &held.entry)") && !composer.contains("message_queue::restore("));
}

/// Round 22: a steered entry (the desktop's `queue_take_steered`), a stopped channel
/// assignment and an agent's removal leave the queue as deliveries; a plain remove does not.
#[test]
fn steered_and_other_takes_count_as_deliveries() {
    let (store, task) = store();
    let first = add(&store, &task, "first", &json!([])).unwrap();
    let second = add(&store, &task, "second", &json!([])).unwrap();
    remove_delivered(&store, &first.id).unwrap();
    assert_eq!(deliveries(&task), 1);
    assert_eq!(list(&store, Some(&task)).unwrap().iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), [second.id.as_str()]);
    remove_delivered(&store, &first.id).expect("already gone is fine, as remove");
    assert_eq!(deliveries(&task), 1, "and counts nothing");
    remove(&store, &second.id).unwrap();
    assert_eq!(deliveries(&task), 1, "a user's own remove is not a delivery");
    let queue_ops = include_str!("../../../src/message-queue-ops.ts");
    let steer = &queue_ops[queue_ops.find("async function steerQueued(").unwrap()..];
    let steer = &steer[..steer.find("\n  }\n").unwrap()];
    assert!(steer.contains("call('queue_take_steered', { id })") && !steer.contains("'queue_remove'"), "the desktop steer counts");
    assert!(include_str!("../lib.rs").contains("message_queue::queue_take_steered,"));
    let channels = include_str!("../bots/shared_channels.rs");
    assert!(channels.contains("message_queue::remove_delivered(&store,&queued.id)") && !channels.contains("message_queue::remove(&store"));
    let tools = include_str!("../agent_tools.rs");
    assert!(tools.contains("crate::message_queue::remove_delivered(&store, &id)?;") && !tools.contains("crate::message_queue::remove(&store"));
}

#[test]
fn steered_and_queued_messages_refuse_a_typed_switched_off_skill_on_claude_and_acp() {
    let store = Store::open(Path::new(":memory:")).unwrap();
    let folder = std::env::temp_dir();
    let project = store.add_project(&folder).unwrap();
    for provider in ["claude", "kimi"] {
        let task = store
            .create_session(&project.id, provider, "default", "ask")
            .unwrap();
        // Plain text never reaches the switches.
        assert_eq!(
            guard_target(&store, &task.id, "deploy it please").unwrap(),
            None
        );
        let (harness, cwd) = guard_target(&store, &task.id, "/deploy staging")
            .unwrap()
            .unwrap();
        assert_eq!(
            (harness.as_str(), cwd.as_path()),
            (provider, Path::new(&project.path))
        );
        let check = |text: &str| {
            crate::skill_manager::check_session_prompt_with(
                &harness,
                text,
                || std::collections::BTreeSet::from(["deploy".into()]),
                || std::collections::BTreeSet::from(["deploy".into()]),
            )
        };
        assert_eq!(
            check("/deploy staging").unwrap_err(),
            format!(
                "deploy is switched off in {}.",
                crate::skill_manager::SKILLS_SETTINGS
            ),
            "{provider}"
        );
        assert!(check("/other").is_ok(), "{provider}");
    }
    assert!(guard_target(&store, "missing", "/deploy").is_err());
}

#[test]
fn queues_validate_input_and_follow_their_task() {
    let (store, task) = store();
    assert!(add(&store, &task, "   ", &json!([])).is_err());
    assert!(add(&store, &task, "", &json!({"not":"a list"})).is_err());
    assert!(add(&store, &task, &"x".repeat(crate::MESSAGE_LIMIT + 1), &json!([])).is_err());
    assert!(add(&store, "missing", "hello", &json!([])).is_err());
    assert!(add(&store, &task, "", &json!([{"kind":"document"}])).is_ok(), "an attachment alone can be queued");
    for i in 1..MAX_PER_TASK {
        add(&store, &task, &format!("m{i}"), &json!([])).unwrap();
    }
    assert!(add(&store, &task, "one too many", &json!([])).is_err());
    store.db.execute("DELETE FROM sessions WHERE id=?1", [&task]).unwrap();
    assert!(list(&store, None).unwrap().is_empty(), "deleting a task removes its queue");
}

fn texts(store: &Store, task: &str) -> Vec<String> {
    list(store, Some(task)).unwrap().into_iter().map(|entry| entry.text).collect()
}

/// Three queued entries, `first`, `second` and `third`, by id.
fn three_queued(store: &Store, task: &str) -> [String; 3] {
    ["first", "second", "third"].map(|text| add(store, task, text, &json!([])).unwrap().id)
}

#[test]
fn reorder_nests_as_a_savepoint_in_an_open_transaction() {
    let (store, task) = store();
    let [first, second, third] = three_queued(&store, &task);
    store.db.execute_batch("BEGIN").unwrap();
    store.db.execute("UPDATE sessions SET title='Outer write' WHERE id=?1", [&task]).unwrap();
    // The second position update fails after the first already ran.
    store.db.execute_batch(
        "CREATE TEMP TRIGGER fail_reorder BEFORE UPDATE OF position ON main.queued_messages WHEN NEW.position=1
         BEGIN SELECT RAISE(ABORT,'injected failure'); END;",
    ).unwrap();
    let order = [third.clone(), first.clone(), second.clone()];
    let error = reorder(&store, &task, &order).unwrap_err();
    assert!(error.contains("injected failure"), "{error}");
    assert!(!store.db.is_autocommit(), "only the savepoint rolled back; the caller's transaction is open");
    assert_eq!(texts(&store, &task), ["first", "second", "third"], "the first update was rolled back with its savepoint");

    store.db.execute_batch("DROP TRIGGER temp.fail_reorder").unwrap();
    reorder(&store, &task, &order).unwrap();
    assert!(!store.db.is_autocommit(), "a nested success leaves the caller to commit");
    store.db.execute_batch("COMMIT").unwrap();
    assert_eq!(texts(&store, &task), ["third", "first", "second"]);
    let title: String = store.db.query_row("SELECT title FROM sessions WHERE id=?1", [&task], |row| row.get(0)).unwrap();
    assert_eq!(title, "Outer write", "the caller's earlier write survived the failed savepoint");
}

/// A file store with one task, in a directory removed when dropped.
struct FileStore {
    store: Store,
    task: String,
    path: std::path::PathBuf,
}

impl Drop for FileStore {
    fn drop(&mut self) {
        if let Some(directory) = self.path.parent() {
            let _ = std::fs::remove_dir_all(directory);
        }
    }
}

fn file_store(tag: &str) -> FileStore {
    let directory = std::env::temp_dir().join(format!("pandacode-{tag}-{}", crate::storage::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("store.db");
    let store = Store::open(&path).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap();
    let task = store.create_session(&project.id, "claude", "sonnet", "full").unwrap().id;
    FileStore { store, task, path }
}

#[test]
fn reorder_under_another_writer_fails_busy_without_writing() {
    let fixture = file_store("reorder-busy");
    let (store, task) = (&fixture.store, fixture.task.as_str());
    let [first, second, third] = three_queued(store, task);
    store.db.busy_timeout(std::time::Duration::from_millis(50)).unwrap();
    let writer = rusqlite::Connection::open(&fixture.path).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();

    let started = std::time::Instant::now();
    let error = reorder(store, task, &[third, first, second]).unwrap_err();
    assert!(error.contains("locked") || error.contains("busy"), "{error}");
    assert!(started.elapsed() >= std::time::Duration::from_millis(40), "it waited for the busy timeout");
    assert!(store.db.is_autocommit(), "the failed BEGIN IMMEDIATE left no transaction open");
    writer.execute_batch("ROLLBACK").unwrap();
    assert_eq!(texts(store, task), ["first", "second", "third"], "nothing was written");
}

#[test]
fn reorder_waits_for_another_writer_then_reads_its_commit() {
    let fixture = file_store("reorder-wait");
    let (store, task) = (&fixture.store, fixture.task.as_str());
    let [first, second, third] = three_queued(store, task);
    // The competing transaction commits only when this connection requests its write lock.
    let writer = rusqlite::Connection::open(&fixture.path).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    writer.execute("UPDATE sessions SET title='Writer' WHERE id=?1", [task]).unwrap();
    store.commit_writer_on_busy(writer);

    let order = reorder(store, task, &[third, first, second]).expect("it waits for the lock instead of failing");
    assert_eq!(order.iter().map(|entry| entry.text.as_str()).collect::<Vec<_>>(), ["third", "first", "second"]);
    let title: String = store.db.query_row("SELECT title FROM sessions WHERE id=?1", [task], |row| row.get(0)).unwrap();
    assert_eq!(title, "Writer");
}
