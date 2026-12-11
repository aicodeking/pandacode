//! Durable queue tests: validation, ordering, holds and delivery.
use super::*;
use crate::turn_origin::{self, Origin};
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
    let edited = update(&store, &second.id, "second, edited", &json!([]), Origin::Attended).unwrap();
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
    assert!(command[..command.find("\n}\n").unwrap()].contains("restore(&store, &with_native_origin(entry))"));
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

#[test]
fn an_unattended_entry_keeps_its_origin_through_take_and_restore() {
    let (store, task) = store();
    let theirs = add(&store, &task, "from a schedule", &json!([])).unwrap();
    let mine = insert(&store, &task, "typed here", &json!([]), Origin::Attended).unwrap();
    assert!(theirs.unattended && !mine.unattended);
    let taken = take(&store, &theirs.id).unwrap();
    assert!(taken.unattended, "the flag survives the take");
    let origin = |id: Option<&str>| turn_origin::send_origin(&task, id, None, Some(true));
    assert_eq!(origin(Some(&taken.id)), Origin::Unattended, "the send delivering the entry is unattended, whatever the webview says");
    assert_eq!(origin(None), Origin::Attended, "the composer's own send, in between");
    assert_eq!(origin(Some(&taken.id)), Origin::Unattended, "an interleaved send consumed nothing");
    // The webview's copy says attended; native code puts it back unattended.
    let restored = restore(&store, &with_native_origin(QueuedMessage { unattended: false, ..taken })).unwrap();
    assert!(restored.unattended);
    assert!(list(&store, Some(&task)).unwrap()[0].unattended);
    assert_eq!(origin(Some(&restored.id)), Origin::Unattended, "a restored entry's stale id is unknown: fails closed");
    // The user's own entry delivers attended, with or without the webview's flag.
    take(&store, &mine.id).unwrap();
    assert_eq!(turn_origin::send_origin(&task, Some(&mine.id), None, None), Origin::Attended);
    assert_eq!(origin(Some("never-taken")), Origin::Unattended);
}

#[test]
fn unattended_steers_are_refused_into_a_run_with_computer_tools() {
    let task = uuid::Uuid::new_v4().to_string();
    assert!(refuse_unattended_into_computer_run(&task, Origin::Unattended).is_ok(), "no run recorded");
    let guard = turn_origin::computer_run(&task, true);
    assert_eq!(refuse_unattended_into_computer_run(&task, Origin::Unattended).unwrap_err(), UNATTENDED_INTO_COMPUTER_RUN);
    assert!(refuse_unattended_into_computer_run(&task, Origin::Attended).is_ok(), "attended text still steers");
    assert_eq!(steer_refusal(UNATTENDED_INTO_COMPUTER_RUN, "Use queue_message."), UNATTENDED_INTO_COMPUTER_RUN);
    // A newer run's mark outlives the older run's end.
    let newer_guard = turn_origin::computer_run(&task, true);
    drop(guard);
    assert!(refuse_unattended_into_computer_run(&task, Origin::Unattended).is_err());
    drop(newer_guard);
    assert!(refuse_unattended_into_computer_run(&task, Origin::Unattended).is_ok(), "cleared when the run ends");
    let _plain = turn_origin::computer_run(&task, false);
    assert!(refuse_unattended_into_computer_run(&task, Origin::Unattended).is_ok(), "a run without computer tools takes unattended steers");
    // The composer's command is attended only with `attended: true`; the agent tool, Connect and bots steer unattended.
    let squash = |source: &str| source.split_whitespace().collect::<String>();
    let source = squash(include_str!("../message_queue.rs"));
    let command = &source[source.find("pubasyncfnsteer_task(").unwrap()..];
    let command = &command[..command.find("pub(crate)asyncfnsteer_task_from(").unwrap()];
    assert!(command.contains("steer_task_from(app,state,session_id,text,Origin::from_unattended(unattended))") && command.contains("None=>attended!=Some(true),"));
    assert!(squash(include_str!("../agent_tools.rs")).contains("message_queue::steer_task_from(app.clone(),state,target.id.clone(),string(&args,\"text\"),crate::turn_origin::Origin::Unattended)"));
    assert!(squash(include_str!("../remote/host.rs")).contains("message_queue::steer_task_from(app.clone(),state,session_id,text,crate::turn_origin::Origin::Unattended)"));
    assert!(squash(include_str!("../bots/gateway.rs")).contains("message_queue::steer_task_from(app.clone(),app.state::<AppState>(),session_id,text,crate::turn_origin::Origin::Unattended)"));
    // The run future holds both marks (`a_running_computer_run_keeps_its_mark_until_it_ends`), and the mark reads the host's computer tools.
    let lib = squash(include_str!("../lib.rs"));
    let start = &lib[lib.find("asyncfnstart_prepared_run(").unwrap()..];
    let start = &start[..start.find("fnstopped_before_provider(").unwrap()];
    assert!(start.contains("let(base_host,computer_run)=computer::tools::attach_run("), "{start:.300}");
    assert!(start.contains("computer_run:admitted_computer_run,"));
    assert!(start.contains("letrun=holding((computer_run,admitted_computer_run),asyncmove{"), "the marks live in the spawned run, not the setup");
    assert_eq!(start.matches("computer_run").count(), 6, "no other binding takes or drops a mark");
    let tools = squash(include_str!("../computer/tools.rs"));
    let attach = &tools[tools.find("pub(crate)fnattach_run(").unwrap()..];
    let attach = &attach[..attach.find("fnhas_computer_tools(").unwrap()];
    assert!(attach.contains("turn_origin::computer_run(session_id,has_computer_tools(host.as_ref()))"), "{attach}");
}

#[test]
fn the_additive_unattended_column_marks_existing_entries_unattended() {
    let path = std::env::temp_dir().join(format!("pandacode-queue-{}.sqlite3", uuid::Uuid::new_v4()));
    {
        let store = Store::open(&path).unwrap();
        let project = store.add_project(&std::env::temp_dir()).unwrap();
        let task = store.create_session(&project.id, "claude", "sonnet", "full").unwrap().id;
        add(&store, &task, "queued before", &json!([])).unwrap();
        store.db.execute_batch("ALTER TABLE queued_messages DROP COLUMN unattended;").unwrap();
    }
    let store = Store::open(&path).unwrap();
    // Additive (storage/queued_unattended.rs): older releases keep opening the database.
    assert_eq!(store.db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0)).unwrap(), crate::storage::SCHEMA_VERSION);
    assert!(list(&store, None).unwrap()[0].unattended, "an unrecorded origin fails closed");
    drop(store);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_webview_supplied_origin_is_ignored() {
    // Deserialized from the webview: neither a missing nor a `false` flag counts.
    let entry: QueuedMessage = serde_json::from_value(json!({"id":"never-taken","sessionId":"s","position":0,"text":"t","attachments":[],"createdAt":1,"updatedAt":1,"unattended":true})).unwrap();
    assert!(with_native_origin(entry.clone()).unattended, "an entry native code never handed out fails closed");
    turn_origin::mark_taken(&entry.id, "s", Origin::Attended);
    assert!(!with_native_origin(QueuedMessage { unattended: true, ..entry }).unattended, "an attended take restores attended");
    let source = include_str!("../message_queue.rs");
    let command = &source[source.find("pub async fn queue_restore").unwrap()..];
    assert!(command[..command.find("\n}").unwrap()].contains("restore(&store, &with_native_origin(entry))"));
    let launch = include_str!("../turn_launch.rs");
    let send = &launch[launch.find("mod send_command {").unwrap()..];
    assert!(send[..send.find("\n}").unwrap()].contains("crate::turn_origin::send_origin(&session_id, queue_entry_id.as_deref(), follow_up, attended)") && send.contains("crate::turn_origin::delivered(queue_entry_id.as_deref());"));
    // A team thread's queued delivery goes through `architect_start` instead.
    let architect = include_str!("../architect.rs");
    let start = &architect[architect.find("pub async fn architect_start(").unwrap()..];
    let start = &start[..start.find("\n}").unwrap()];
    assert!(start.contains("let origin = crate::turn_origin::send_origin(&session_id, queue_entry_id.as_deref(), follow_up, attended);") && start.contains("None, origin).await?;") && start.contains("crate::turn_origin::delivered(queue_entry_id.as_deref());"), "{start}");
    // No per-task mark is left for a later send to pick up.
    assert!(!source.contains(concat!("PENDING", "_UNATTENDED")));
}

#[test]
fn a_follow_up_takes_its_runs_origin_and_fails_closed() {
    let task = uuid::Uuid::new_v4().to_string();
    let send_origin = |follow_up| turn_origin::send_origin(&task, None, follow_up, None).is_unattended();
    assert!(send_origin(Some(true)), "no run recorded: unattended");
    assert!(send_origin(None) && send_origin(Some(false)), "no flag: unattended");
    assert!(!turn_origin::send_origin(&task, None, None, Some(true)).is_unattended(), "the composer's own send");
    turn_origin::record_run(&task, Origin::Attended);
    assert!(!send_origin(Some(true)), "a follow-up of an attended run");
    turn_origin::record_run(&task, Origin::Unattended);
    assert!(send_origin(Some(true)), "a follow-up of an unattended run");
    assert!(turn_origin::send_origin(&task, None, Some(true), Some(true)).is_unattended(), "`attended` can't lift a follow-up");
    // Recorded once the launch is admitted, and queue_add takes the follow-up's origin.
    let lib = include_str!("../lib.rs");
    let launch = &lib[lib.find("async fn launch_operation_admitted(").unwrap()..];
    assert!(launch[..launch.find("\n}\n").unwrap()].contains("start_prepared_run(app, state, prepared, io, goal_reply, attachment_ids, attachment_text, origin).await"));
    let start = &lib[lib.find("async fn start_prepared_run(").unwrap()..];
    assert!(start[..start.find("\n}\n").unwrap()].contains("turn_origin::record_run(&session_id, origin);"));
    let source = include_str!("../message_queue.rs").split_whitespace().collect::<String>();
    let add = &source[source.find("pubasyncfnqueue_add(").unwrap()..];
    let add = &add[..add.find("#[tauri::command]").unwrap()];
    assert!(add.contains("letorigin=turn_origin::send_origin(&session_id,None,follow_up,attended);") && add.contains(",origin,)"), "{add}");
}

#[test]
fn a_failed_unattended_steer_is_queued_again_unattended() {
    let (store, task) = store();
    let steer = |id: &str, status: &str| crate::providers::AgentEvent { session_id: task.clone(), kind: "steer".into(), text: format!("steer {id}"), request_id: None, data: Some(json!({"id": id, "status": status, "mode": "live"})), tool: None };
    turn_origin::steer_sent("theirs", &task);
    turn_origin::steer_sent("delivered", &task);
    let mut pending = steer("theirs", "pending");
    assert!(!settle_steer(&store, &mut pending), "still in flight");
    let mut failed = steer("theirs", "failed");
    assert!(settle_steer(&store, &mut failed));
    assert_eq!(failed.data.as_ref().unwrap()["requeued"], true);
    let queued = list(&store, Some(&task)).unwrap();
    assert_eq!((queued.len(), queued[0].text.as_str(), queued[0].unattended), (1, "steer theirs", true));
    assert!(!settle_steer(&store, &mut steer("theirs", "failed")), "once");
    assert!(!settle_steer(&store, &mut steer("delivered", "delivered")));
    assert!(!settle_steer(&store, &mut steer("delivered", "failed")), "a delivered steer is forgotten");
    // The composer's own steer is left to the webview.
    let mut mine = steer("mine", "failed");
    assert!(!settle_steer(&store, &mut mine));
    assert!(mine.data.as_ref().unwrap().get("requeued").is_none());
    assert_eq!(list(&store, Some(&task)).unwrap().len(), 1);
    assert!(include_str!("../lib.rs").contains("message_queue::settle_steer(&db, &mut e)"));
    // The webview queues again every failed steer native code did not, so nothing typed is lost: attended only for
    // its own (`known?.own || drawn`), otherwise with no origin, which native reads as unattended.
    let ops = include_str!("../../../src/message-queue-ops.ts");
    let event = &ops[ops.find("function steerEvent(").unwrap()..];
    let event = &event[..event.find("\n  }\n").unwrap()];
    assert!(event.contains("if (data.status === 'failed') {") && event.contains(".requeued) d.notifyError(") && event.contains("else void requeueSteer(") && event.contains("known?.submissionId, Boolean(known?.own || drawn));") && event.contains("if (settled.lost) d.notifyError(STEER_LOST);"), "{event}");
}

#[test]
fn the_webviews_automatic_follow_ups_say_so_and_its_own_failed_steer_does_not() {
    let main = include_str!("../../../src/main.ts");
    let ops = include_str!("../../../src/message-queue-ops.ts");
    let requeue = &ops[ops.find("async function requeueSteer(").unwrap()..];
    // Attended (`addQueueEntry`) only when this window sent the steer; otherwise `queue_add` without `attended`
    // (unattended, fails closed). Never a follow-up. `attended` defaults to false.
    let requeue = &requeue[..requeue.find("\n  }\n").unwrap()];
    assert!(requeue.contains("submissionId?: number, attended = false)") && requeue.contains("call<QueuedMessage>('queue_add', { sessionId, text, attachments: [] })")
      && requeue.contains("(attended ? addQueueEntry(sessionId, text) : unattended())") && !requeue.contains("followUp") && !requeue.contains("attended: true"), "{requeue}");
    let add = &ops[ops.find("function addQueueEntry(").unwrap()..];
    assert!(add[..add.find("\n  }\n").unwrap()].contains("'queue_add', { sessionId: id, text, attachments, attended: true }"));
    let limit = &main[main.find("async function continueAfterLimit(").unwrap()..];
    assert!(limit[..limit.find("\n}\n").unwrap()].contains("createdAt: at, updatedAt: at }, origin);"));
    // Only the timer's resume is automatic; a click on the banner is attended.
    assert!(main.contains("run(continueAfterLimit(task, undefined, { followUp: true }));") && main.contains("if (action === 'limit-continue') return continueAfterLimit(s, undefined, { attended: true });"));
    assert!(ops.contains("...(entry.id ? { queueEntryId: entry.id } : {}), ...origin });"));
    assert!(include_str!("../../../src/turn-checks.ts").contains("'queue_add', { sessionId, text: repairPrompt(report), attachments: [], followUp: true }"));
    // A queued entry's steer names it, so native code knows its origin.
    let steer = &ops[ops.find("async function steerQueued(").unwrap()..];
    assert!(steer[..steer.find("\n  }\n").unwrap()].contains("await steer(s, entry.text, entry.text, undefined, id);"));
    assert!(ops.contains("'steer_task', { sessionId: s.id, text, queueEntryId, attended: true }"));
    // A bot's steer is unattended.
    assert!(include_str!("../bots/gateway.rs").split_whitespace().collect::<String>().contains("session_id,text,crate::turn_origin::Origin::Unattended).await.is_ok()"));
}

#[test]
fn steering_an_unattended_entry_into_a_computer_run_is_refused() {
    let (store, task) = store();
    let theirs = add(&store, &task, "from a schedule", &json!([])).unwrap();
    let unattended = get(&store, &theirs.id).unwrap().unattended;
    let _guard = turn_origin::computer_run(&task, true);
    assert_eq!(refuse_unattended_into_computer_run(&task, Origin::from_unattended(unattended)).unwrap_err(), UNATTENDED_INTO_COMPUTER_RUN);
    assert_eq!(list(&store, Some(&task)).unwrap().len(), 1, "the entry stays queued");
    assert!(steer_unattended(&store, &task, Some(&theirs.id), Some(true)).unwrap(), "the entry's own origin, whatever the webview says");
    let source = include_str!("../message_queue.rs").split_whitespace().collect::<String>();
    let command = &source[source.find("pubasyncfnsteer_task(").unwrap()..];
    assert!(command[..command.find("pub(crate)asyncfnsteer_task_from(").unwrap()].contains("steer_unattended(&*state.store.lock().map_err(|e|e.to_string())?,&session_id,queue_entry_id.as_deref(),attended)?"));
}

#[test]
fn a_run_refuses_unattended_steers_from_admission_before_its_host_exists() {
    let (state, project_id) = crate::concurrent_task_tests::test_state();
    let task = state.store.lock().unwrap().create_session(&project_id, "claude", "sonnet", "full").unwrap().id;
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let stopped = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let admission = crate::RunAdmission { computer_tools: true, ..Default::default() };
    let prepared = crate::prepare_task_run_in_project(&state, task.clone(), Some("hi".into()), Vec::new(), tx, stopped, admission).unwrap();
    assert!(crate::run_requests::lock_agents(&state.agents).unwrap().contains_key(&task), "registered");
    assert_eq!(refuse_unattended_into_computer_run(&task, Origin::Unattended).unwrap_err(), UNATTENDED_INTO_COMPUTER_RUN, "no host was built");
    assert!(refuse_unattended_into_computer_run(&task, Origin::Attended).is_ok());
    drop(prepared);
    assert!(refuse_unattended_into_computer_run(&task, Origin::Unattended).is_ok(), "the mark ends with the run");
    // The mark is set before the run is visible to a steer, and checked under the same lock as the send.
    let lib = include_str!("../lib.rs");
    let prepare = &lib[lib.find("fn prepare_task_run_in_project(").unwrap()..];
    let mark = prepare.find("turn_origin::computer_run(&session_id, admission.computer_tools)").unwrap();
    assert!(mark < prepare.find("agents.insert(").unwrap());
    let launch = &lib[lib.find("async fn launch_operation_admitted(").unwrap()..];
    let launch = &launch[..launch.find("\n}\n").unwrap()];
    assert!(launch.contains("let computer_tools = !origin.is_unattended() && !cloud_agents::transport::is_cloud(&session_id);") && launch.contains("computer_tools,\n"));
    let source = include_str!("../message_queue.rs").split_whitespace().collect::<String>();
    let steer = &source[source.find("pub(crate)asyncfnsteer_task_from(").unwrap()..];
    let (locked, refused, sent) = (steer.find("lock_agents(&state.agents)").unwrap(), steer.find("refuse_unattended_into_computer_run(&session_id,origin)?").unwrap(), steer.find("agent.send(").unwrap());
    assert!(locked < refused && refused < sent);
}

#[test]
fn native_drains_leave_no_origin_record() {
    for (file, source) in [("headless", include_str!("../headless.rs")), ("gateway", include_str!("../bots/gateway.rs"))] {
        let take = source.find("message_queue::take(&store, &entry.id)").unwrap();
        let delivered = source.find("crate::turn_origin::delivered(Some(&entry.id));").unwrap();
        assert!(take < delivered && delivered - take < 300, "{file} forgets the take straight after it");
    }
    // The headless drain sends each entry with its own origin, never as attended.
    assert!(include_str!("../headless.rs").contains("crate::turn_origin::Origin::from_unattended(entry.unattended),"));
    let (store, task) = store();
    let entry = take(&store, &add(&store, &task, "drained", &json!([])).unwrap().id).unwrap();
    turn_origin::delivered(Some(&entry.id));
    assert!(turn_origin::take_back(&entry.id), "no record: a later restore fails closed");
}

#[test]
fn bot_launches_are_unattended() {
    for (file, source) in [("gateway", include_str!("../bots/gateway.rs")), ("failover", include_str!("../bots/failover.rs"))] {
        assert!(!source.contains("launch_task_in_project("), "{file}");
        assert!(source.contains("crate::launch_unattended("), "{file}");
    }
    let launches = include_str!("../turn_launch.rs");
    let launch = &launches[launches.find("pub(crate) async fn launch_unattended(").unwrap()..];
    assert!(launch[..launch.find("\n}\n").unwrap()].contains("origin: Origin::Unattended,"));
}

#[test]
fn a_failed_unattended_steer_the_queue_refuses_is_reported_lost() {
    let (store, task) = store();
    for n in 0..MAX_PER_TASK {
        add(&store, &task, &format!("entry {n}"), &json!([])).unwrap();
    }
    turn_origin::steer_sent("full", &task);
    let mut failed = crate::providers::AgentEvent { session_id: task.clone(), kind: "steer".into(), text: "lost steer".into(), request_id: None, data: Some(json!({"id": "full", "status": "failed", "mode": "live"})), tool: None };
    assert!(!settle_steer(&store, &mut failed));
    let data = failed.data.unwrap();
    assert_eq!((data["lost"].as_bool(), data.get("requeued")), (Some(true), None));
    assert_eq!(list(&store, Some(&task)).unwrap().len() as i64, MAX_PER_TASK);
}

#[test]
fn a_remote_edit_makes_an_attended_entry_unattended() {
    let (store, task) = store();
    let mine = insert(&store, &task, "typed here", &json!([]), Origin::Attended).unwrap();
    assert!(!update(&store, &mine.id, "edited here", &json!([]), Origin::Attended).unwrap().unattended, "the desktop's own edit");
    update(&store, &mine.id, "rewritten by a phone", &json!([]), Origin::Unattended).unwrap();
    assert!(get(&store, &mine.id).unwrap().unattended);
    assert!(get(&store, &mine.id).map(|entry| entry.text).unwrap() == "rewritten by a phone");
    assert!(update(&store, &mine.id, "edited here again", &json!([]), Origin::Attended).unwrap().unattended, "no edit makes it attended again");
    let taken = take(&store, &mine.id).unwrap();
    assert!(taken.unattended);
    assert_eq!(turn_origin::send_origin(&task, Some(&taken.id), None, Some(true)), Origin::Unattended, "its delivery is unattended");
    // Connect's edit is unattended; only the desktop's queue_update is attended.
    let squash = |source: &str| source.split_whitespace().collect::<String>();
    let composer = squash(include_str!("../remote/methods/composer.rs"));
    let calls: Vec<_> = composer.split("message_queue::update(").skip(1).collect();
    assert!(!calls.is_empty() && calls.iter().all(|call| call[..call.find(')').unwrap()].ends_with(",crate::turn_origin::Origin::Unattended")), "{calls:?}");
    let source = squash(include_str!("../message_queue.rs"));
    let command = &source[source.find("pubasyncfnqueue_update(").unwrap()..];
    assert!(command[..command.find("#[tauri::command]").unwrap()].contains(",ifattended==Some(false){Origin::Unattended}else{Origin::Attended},)"));
}

#[tokio::test]
async fn a_steer_that_timed_out_or_failed_is_not_queued_again() {
    let (store, task) = store();
    let failed = |id: &str| crate::providers::AgentEvent { session_id: task.clone(), kind: "steer".into(), text: "late".into(), request_id: None, data: Some(json!({"id": id, "status": "failed", "mode": "live"})), tool: None };
    // No reply in time: the sender keeps its copy.
    turn_origin::steer_sent("slow", &task);
    let (_tx, rx) = tokio::sync::oneshot::channel();
    assert!(await_steer("slow", rx, std::time::Duration::from_millis(1)).await.unwrap_err().contains("in time"));
    assert!(!settle_steer(&store, &mut failed("slow")));
    // An error reply: the sender re-queues its own copy.
    turn_origin::steer_sent("refused", &task);
    let (tx, rx) = tokio::sync::oneshot::channel();
    tx.send(Err("busy".into())).unwrap();
    assert_eq!(await_steer("refused", rx, STEER_TIMEOUT).await.unwrap_err(), "busy");
    assert!(!settle_steer(&store, &mut failed("refused")));
    // A dropped reply too.
    turn_origin::steer_sent("dropped", &task);
    let (tx, rx) = tokio::sync::oneshot::channel::<Result<serde_json::Value>>();
    drop(tx);
    assert!(await_steer("dropped", rx, STEER_TIMEOUT).await.is_err());
    assert!(!settle_steer(&store, &mut failed("dropped")));
    assert!(list(&store, Some(&task)).unwrap().is_empty(), "nothing was queued twice");
    // An accepted steer is still settled.
    turn_origin::steer_sent("taken", &task);
    let (tx, rx) = tokio::sync::oneshot::channel();
    tx.send(Ok(json!({"steered": true}))).unwrap();
    assert!(await_steer("taken", rx, STEER_TIMEOUT).await.is_ok());
    assert!(settle_steer(&store, &mut failed("taken")));
}

#[test]
fn a_queued_entry_steered_into_another_task_is_unattended() {
    let (store, a) = store();
    let project = store.session(&a).unwrap().project_id;
    let b = store.create_session(&project, "claude", "sonnet", "full").unwrap().id;
    let entry = insert(&store, &a, "typed here", &json!([]), Origin::Attended).unwrap();
    let _run = turn_origin::computer_run(&b, true);
    let into_b = steer_unattended(&store, &b, Some(&entry.id), Some(true)).unwrap();
    assert!(into_b, "another task's entry steers unattended");
    assert!(refuse_unattended_into_computer_run(&b, Origin::from_unattended(into_b)).is_err());
    assert!(!steer_unattended(&store, &a, Some(&entry.id), None).unwrap(), "its own task keeps its origin");
    assert!(steer_unattended(&store, &a, Some(&entry.id), Some(false)).unwrap() && steer_unattended(&store, &a, None, Some(false)).unwrap(), "a web tab's steer");
    assert!(steer_unattended(&store, &a, Some("gone"), Some(true)).is_err(), "an unknown entry refuses");
}

/// `start_prepared_run` returns right after spawning its run; the run's marks must outlive
/// that return (they did not after the 0.3.184 merge) and clear only when the run ends.
#[tokio::test]
async fn a_running_computer_run_keeps_its_mark_until_it_ends() {
    let task = format!("computer-run-lifetime-{}", uuid::Uuid::new_v4());
    let (finish, finished) = tokio::sync::oneshot::channel::<()>();
    let run = {
        // What `start_prepared_run` builds before it returns: the marks and the run future.
        let admitted = turn_origin::computer_run(&task, true);
        let host_mark = turn_origin::computer_run(&task, true);
        crate::holding((host_mark, admitted), async move { finished.await.ok() })
    };
    let handle = tokio::spawn(run);
    tokio::task::yield_now().await;
    assert!(turn_origin::has_computer_run(&task), "the setup returned; the run still holds its mark");
    assert!(refuse_unattended_into_computer_run(&task, Origin::Unattended).is_err());
    finish.send(()).unwrap();
    assert_eq!(handle.await.unwrap(), Some(()));
    assert!(!turn_origin::has_computer_run(&task), "cleared when the run ends");
}
