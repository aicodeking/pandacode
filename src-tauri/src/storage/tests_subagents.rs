//! Subagent storage: the thread's child list around damaged snapshots.
use super::tests_sessions::empty_session;
use super::*;

#[test]
fn subagent_rows_list_a_damaged_snapshot_as_unavailable() {
    let (store, task) = empty_session();
    let insert = |id: &str, content: &str, updated_at: i64| {
        store
            .db
            .execute(
                "INSERT INTO subagents(session_id,id,content,updated_at) VALUES(?1,?2,?3,?4)",
                params![task.id, id, content, updated_at],
            )
            .unwrap();
    };
    insert(
        "json",
        r#"{"id":"json","name":"Reviewer","prompt":"Check the diff","status":"completed","response":"Looks good","tools":[{"status":"completed"}],"startedAt":1,"updatedAt":2}"#,
        2,
    );
    insert(
        "json5",
        "{id:'json5',name:'Writer',prompt:'Draft notes',status:'running',response:'',tools:[],startedAt:1,updatedAt:3,}",
        3,
    );
    // Malformed text: json_extract on it fails the whole statement without the guard.
    insert("damaged", r#"{"id":"damaged","name":"Broken","status":"running""#, 4);
    let malformed = store.db.query_row(
        "SELECT json_extract(content,'$.name') FROM subagents WHERE id='damaged'",
        [],
        |row| row.get::<_, Option<String>>(0),
    );
    assert!(malformed.is_err(), "the damaged row really is malformed");

    let rows = store.subagent_rows(&task.id).expect("one damaged row never fails the list");
    let listed: Vec<(&str, &str, &str, i64)> = rows
        .iter()
        .map(|row| (row.id.as_str(), row.name.as_str(), row.status.as_str(), row.tool_count))
        .collect();
    assert_eq!(
        listed,
        [("damaged", "Unavailable", "unreadable", 0), ("json5", "Writer", "running", 0), ("json", "Reviewer", "completed", 1)],
        "the damaged child keeps its place, labelled"
    );
    assert_eq!(rows[0].response, "Saved child snapshot is unavailable.");
    assert_eq!((rows[0].started_at, rows[0].updated_at, rows[0].parent_id.as_ref()), (4, 4, None), "its own save time");
    let saved: String = store.db.query_row("SELECT content FROM subagents WHERE id='damaged'", [], |row| row.get(0)).unwrap();
    assert_eq!(saved, r#"{"id":"damaged","name":"Broken","status":"running""#, "listing never rewrites the snapshot");
}

#[test]
fn subagent_rows_of_an_empty_or_wholly_unreadable_task() {
    let (store, task) = empty_session();
    assert!(store.subagent_rows(&task.id).unwrap().is_empty());
    // A valid JSONB BLOB is not JSON text either, so it is listed like a damaged row.
    let jsonb: Vec<u8> = store
        .db
        .query_row(r#"SELECT jsonb('{"id":"jsonb","status":"running","tools":[]}')"#, [], |row| row.get(0))
        .unwrap();
    store.db.execute("INSERT INTO subagents(session_id,id,content,updated_at) VALUES(?1,'jsonb',?2,1)", params![task.id, jsonb]).unwrap();
    store.db.execute("INSERT INTO subagents(session_id,id,content,updated_at) VALUES(?1,'damaged','{\"id\":',2)", [&task.id]).unwrap();
    let rows = store.subagent_rows(&task.id).unwrap();
    assert_eq!(
        rows.iter().map(|row| (row.id.as_str(), row.name.as_str(), row.updated_at)).collect::<Vec<_>>(),
        [("damaged", "Unavailable", 2), ("jsonb", "Unavailable", 1)]
    );
}

#[test]
fn subagent_rows_label_undecodable_preview_text_and_keys() {
    let (store, task) = empty_session();
    // Valid JSON syntax around invalid UTF-8: SQLite's syntax check may accept the snapshot,
    // but the original bytes are unreadable and no projected field is used.
    let bad_name = [&br#"{"id":"bad-name","name":""#[..], b"\xFF", br#"","prompt":"p","status":"completed","response":"r","tools":[],"startedAt":1,"updatedAt":2}"#].concat();
    store
        .db
        .execute("INSERT INTO subagents(session_id,id,content,updated_at) VALUES(?1,'bad-name',CAST(?2 AS TEXT),2)", params![task.id, bad_name])
        .unwrap();
    let healthy = r#"{"id":"key","name":"Keyed","prompt":"p","status":"completed","response":"r","tools":[],"startedAt":1,"updatedAt":3}"#;
    store
        .db
        .execute("INSERT INTO subagents(session_id,id,content,updated_at) VALUES(?1,X'FF',?2,3)", params![task.id, healthy])
        .unwrap();
    let rows = store.subagent_rows(&task.id).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!((rows[0].id.as_str(), rows[0].name.as_str()), ("Unreadable ID ([FF])", "Keyed"), "a readable snapshot under an unreadable key");
    assert_eq!((rows[1].id.as_str(), rows[1].name.as_str(), rows[1].status.as_str()), ("bad-name", "Unavailable", "unreadable"));
}

#[test]
fn subagent_rows_preserve_individual_fields_and_reject_invalid_whole_values() {
    let (store, task) = empty_session();
    let partial = r#"{"id":"partial","parentId":5,"name":"Reviewer","prompt":"Check","status":false,"response":"Done","tools":[{}],"startedAt":7,"updatedAt":8}"#;
    let valid = r#"{"id":"valid","parentId":null,"name":"Reviewer","prompt":"Check","status":"completed","response":"Done","tools":[],"startedAt":1,"updatedAt":2}"#;
    store.save_subagent_rows(&task.id, &[("partial", partial, 8), ("valid", valid, 2)]).unwrap();
    for (id, suffix) in [("nul", b"\0suffix".as_slice()), ("invalid", b"/*\xff*/".as_slice())] {
        let bytes = [valid.as_bytes(), suffix].concat();
        store.db.execute("INSERT INTO subagents(session_id,id,content,updated_at) VALUES(?1,?2,CAST(?3 AS TEXT),1)", params![task.id, id, bytes]).unwrap();
    }

    let rows = serde_json::to_value(store.listed_subagent_rows(&task.id).unwrap()).unwrap();
    assert_eq!(rows[0]["id"], "partial");
    assert_eq!(rows[0]["name"], "Reviewer");
    assert_eq!(rows[0]["prompt"], "Check");
    assert_eq!(rows[0]["response"], "Done");
    assert_eq!(rows[0]["toolCount"], 1);
    assert_eq!(rows[0]["startedAt"], 7);
    assert_eq!(rows[0]["updatedAt"], 8);
    assert_eq!(rows[0]["status"], "unreadable");
    assert!(rows[0]["parentId"].is_null());
    assert_eq!(rows[0]["unreadableFields"], serde_json::json!(["parentId", "status"]));
    assert!(rows[1]["parentId"].is_null());
    assert!(rows[1].get("unreadableFields").is_none());
    for invalid in &rows.as_array().unwrap()[2..] {
        assert_eq!(invalid["status"], "unreadable");
        assert_eq!(invalid["name"], "Unavailable");
    }
}

#[test]
fn subagent_rows_seek_by_task() {
    let (store, _) = empty_session();
    let mut statement = store.db.prepare(&format!("EXPLAIN QUERY PLAN {}", super::subagents::SUBAGENT_ROWS_SQL)).unwrap();
    let plan: Vec<String> = statement
        .query_map(["task"], |row| row.get(3))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert!(
        plan.iter().any(|line| line.starts_with("SEARCH subagents USING INDEX") && line.ends_with("(session_id=?)")),
        "{plan:#?}"
    );
}

#[test]
fn finishing_a_turn_reads_past_a_damaged_goal() {
    let (store, task) = empty_session();
    // Each finish starts from a claimed turn (`in_progress`); `restore` is a context command's.
    let stage = |goal: rusqlite::types::Value, restore: Option<&str>| -> String {
        store.db.execute("UPDATE sessions SET goal_state=?2,status='running',task_stage='in_progress' WHERE id=?1", params![task.id, goal]).unwrap();
        store.finish_task_operation(&task.id, true, false, restore).expect("a damaged goal never fails the finish");
        let (stage, status): (String, String) = store.db.query_row("SELECT task_stage,status FROM sessions WHERE id=?1", [&task.id], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
        assert_eq!(status, "idle", "the run's status is saved whatever the goal holds");
        stage
    };
    let text = |goal: &str| rusqlite::types::Value::Text(goal.into());
    assert_eq!(stage(text(r#"{"status":"active"}"#), None), "in_progress", "an unfinished goal keeps the task in progress");
    assert_eq!(stage(text(r#"{"status":"complete"}"#), None), "review");
    assert_eq!(stage(rusqlite::types::Value::Null, None), "review", "no goal");
    assert_eq!(stage(rusqlite::types::Value::Blob(br#"{"status":"complete"}"#.to_vec()), None), "review", "UTF-8 JSON in a BLOB is readable");
    let jsonb: Vec<u8> = store.db.query_row(r#"SELECT jsonb('{"status":"complete"}')"#, [], |row| row.get(0)).unwrap();
    for damaged in [
        text(r#"{"status":"active""#),
        text(r#"{"status":5}"#),
        text(r#"{"status":"unknown"}"#),
        text("{}"),
        text("{\"status\":\"complete\"}\0suffix"),
        rusqlite::types::Value::Blob(b"{\"status\":\"complete\",\"objective\":\"\xff\"}".to_vec()),
        rusqlite::types::Value::Blob(jsonb),
    ] {
        assert_eq!(stage(damaged.clone(), None), "in_progress", "an unreadable goal moves no stage: {damaged:?}");
        assert_eq!(stage(damaged.clone(), Some("pending")), "pending", "a context command still restores its stage: {damaged:?}");
    }
    let kept: String = store.db.query_row("SELECT typeof(goal_state) FROM sessions WHERE id=?1", [&task.id], |row| row.get(0)).unwrap();
    assert_eq!(kept, "blob", "the unreadable goal is left as saved");
}

#[test]
fn a_turn_starts_under_an_unreadable_title_and_keeps_it() {
    let (store, task) = empty_session();
    store.db.execute("UPDATE sessions SET title=CAST(X'4E6577FF' AS TEXT) WHERE id=?1", [&task.id]).unwrap();
    store.begin_task_turn(&task.id, "Fix the build").expect("an unreadable title never blocks a turn");
    let (title, status): (Vec<u8>, String) = store
        .db
        .query_row("SELECT CAST(title AS BLOB),status FROM sessions WHERE id=?1", [&task.id], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap();
    assert_eq!((title.as_slice(), status.as_str()), (b"New\xFF".as_slice(), "running"));
    // A readable default title is still named from the first prompt.
    let other = store.create_session(&task.project_id, "claude", "sonnet", "auto").unwrap();
    store.begin_task_turn(&other.id, "Write the notes\nand more").unwrap();
    let named: String = store.db.query_row("SELECT title FROM sessions WHERE id=?1", [&other.id], |row| row.get(0)).unwrap();
    assert_eq!(named, "Write the notes");
}

#[test]
fn full_child_reads_fail_on_an_unreadable_snapshot() {
    let (store, task) = empty_session();
    let child = r#"{"id":"ok","name":"Reviewer","prompt":"Check","status":"completed","response":"Done","tools":[],"startedAt":1,"updatedAt":2}"#;
    store.save_subagent_rows(&task.id, &[("ok", child, 2), ("broken", "{\"id\":", 3)]).unwrap();
    // Merged over newer copies (`remote/mirror.rs`): a partial list could stand in for saved work.
    let error = store.subagents(&task.id).unwrap_err();
    assert!(error.contains("unreadable"), "{error}");
    assert_eq!(store.subagent(&task.id, "ok").unwrap().unwrap().response, "Done");
    let error = store.subagent(&task.id, "broken").unwrap_err();
    assert!(error.contains("unreadable"), "{error}");
    assert!(store.subagent(&task.id, "missing").unwrap().is_none(), "a missing child is not an error");
    store.db.execute("DELETE FROM subagents WHERE id='broken'", []).unwrap();
    assert_eq!(store.subagents(&task.id).unwrap().len(), 1);
}

#[test]
fn connect_cursors_are_read_and_saved_all_or_nothing() {
    let (store, _) = empty_session();
    store.save_remote_cursors("host", "epoch", &[("a".into(), 7), ("b".into(), 9)]).unwrap();
    let mut saved = store.remote_cursors().unwrap();
    saved.sort();
    assert_eq!(saved, [("host".into(), "a".into(), "epoch".into(), 7), ("host".into(), "b".into(), "epoch".into(), 9)]);
    // Clamping an out-of-range position to i64::MAX would skip every later event.
    let error = store.save_remote_cursors("host", "epoch", &[("a".into(), 8), ("b".into(), u64::MAX)]).unwrap_err();
    assert!(error.contains("out of range"), "{error}");
    let mut kept = store.remote_cursors().unwrap();
    kept.sort();
    assert_eq!(kept, saved, "nothing was written");
    store.db.execute("INSERT INTO remote_cursors(device,session,epoch,seq) VALUES('other','c',X'FF',1)", []).unwrap();
    let error = store.remote_cursors().unwrap_err();
    assert!(error.contains("unreadable"), "a partial set is never restored: {error}");
    assert!(store.save_remote_cursors("other", "new", &[]).unwrap_err().contains("unreadable"));
    assert!(store.save_remote_cursors("host", "new", &[("a".into(), 2)]).is_ok(), "a corrupt host does not block another");
    let epoch: Vec<u8> = store.db.query_row("SELECT epoch FROM remote_cursors WHERE device='other'", [], |row| row.get(0)).unwrap();
    assert_eq!(epoch, [0xff]);
    store.db.execute("DELETE FROM remote_cursors WHERE device='other'", []).unwrap();

    store.db.execute_batch("PRAGMA ignore_check_constraints=ON").unwrap();
    store.db.execute("UPDATE remote_cursors SET seq=-1 WHERE device='host'", []).unwrap();
    store.db.execute_batch("PRAGMA ignore_check_constraints=OFF").unwrap();
    assert!(store.remote_cursors().unwrap_err().contains("unreadable"));
    assert!(store.save_remote_cursors("host", "new", &[("b".into(), 0)]).unwrap_err().contains("unreadable"));
    let preserved: (String, String, i64) = store.db.query_row(
        "SELECT session,epoch,seq FROM remote_cursors WHERE device='host'", [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).unwrap();
    assert_eq!(preserved, ("a".into(), "new".into(), -1));
    store.db.execute("INSERT INTO remote_cursors(device,session,epoch,seq) VALUES(CAST('blob-host' AS BLOB),'a','e',1)", []).unwrap();
    assert!(store.save_remote_cursors("blob-host", "new", &[("a".into(), 2)]).unwrap_err().contains("unreadable"));
}

#[test]
fn due_resumes_leave_out_only_an_unaddressable_task() {
    let (store, task) = empty_session();
    store.db.execute("UPDATE sessions SET resume_at_reset=1,limited_until=1 WHERE id=?1", [&task.id]).unwrap();
    store.db.execute("INSERT INTO sessions(id,project_id,title,provider,model,mode,status,created_at,updated_at,resume_at_reset,limited_until)
        VALUES(X'FE',?1,'Bad id','claude','model','ask','idle',1,1,1,1)", [&task.project_id]).unwrap();
    assert_eq!(store.due_limit_resumes(2).unwrap(), [task.id.as_str()]);
}

fn session_state(store: &Store, sid: &str) -> (String, i64) {
    store
        .db
        .query_row(
            "SELECT status,(SELECT COUNT(*) FROM messages WHERE session_id=?1) FROM sessions WHERE id=?1",
            [sid],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
}

#[test]
fn begin_task_turn_reporting_nests_as_a_savepoint_in_an_open_transaction() {
    let (store, task) = empty_session();
    let other = store.create_session(&task.project_id, "claude", "sonnet", "auto").unwrap();
    store.db.execute_batch("BEGIN").unwrap();
    store.db.execute("UPDATE sessions SET title='Outer write' WHERE id=?1", [&other.id]).unwrap();
    // Fails the turn's message insert, after the claim already marked the task running.
    store
        .db
        .execute_batch(&format!(
            "CREATE TEMP TRIGGER fail_turn BEFORE INSERT ON main.messages WHEN NEW.session_id='{}'
             BEGIN SELECT RAISE(ABORT,'injected failure'); END;",
            task.id
        ))
        .unwrap();
    let error = store.begin_task_turn_reporting(&task.id, "First turn", None, &[]).unwrap_err();
    assert!(error.contains("injected failure"), "{error}");
    assert!(!store.db.is_autocommit(), "only the savepoint rolled back; the caller's transaction is open");
    assert_eq!(session_state(&store, &task.id), ("idle".to_string(), 0), "the claim was rolled back with its savepoint");

    store.db.execute_batch("DROP TRIGGER temp.fail_turn").unwrap();
    store.begin_task_turn_reporting(&task.id, "First turn", None, &[]).unwrap();
    assert!(!store.db.is_autocommit(), "a nested success leaves the caller to commit");
    store.db.execute_batch("COMMIT").unwrap();
    assert_eq!(session_state(&store, &task.id), ("running".to_string(), 1));
    let title: String = store.db.query_row("SELECT title FROM sessions WHERE id=?1", [&other.id], |row| row.get(0)).unwrap();
    assert_eq!(title, "Outer write", "the caller's earlier write survived the failed savepoint");
}

/// A temporary directory, removed when dropped.
struct TempDir(std::path::PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn begin_task_turn_reporting_waits_for_another_writer_then_reads_its_commit() {
    let directory = TempDir(std::env::temp_dir().join(format!("pandacode-turn-wait-{}", id())));
    std::fs::create_dir_all(&directory.0).unwrap();
    let path = directory.0.join("store.db");
    let store = Store::open(&path).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap();
    let task = store.create_session(&project.id, "claude", "sonnet", "auto").unwrap();
    // The competing transaction commits only when this connection requests its write lock.
    let writer = rusqlite::Connection::open(&path).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    writer.execute("UPDATE sessions SET title='Named by writer' WHERE id=?1", [&task.id]).unwrap();
    store.commit_writer_on_busy(writer);

    let result = store.begin_task_turn_reporting(&task.id, "First turn", None, &[]);
    result.expect("it waits for the lock instead of failing");
    assert!(store.db.is_autocommit());
    assert_eq!(session_state(&store, &task.id), ("running".to_string(), 1));
    let title: String = store.db.query_row("SELECT title FROM sessions WHERE id=?1", [&task.id], |row| row.get(0)).unwrap();
    assert_eq!(title, "Named by writer", "the title check read the committed rename");
}

#[test]
fn skipped_snapshots_are_reported_once_per_task_and_count() {
    let (task, other) = (id(), id());
    assert!(super::subagents::first_skip_report(&task, 1));
    assert!(!super::subagents::first_skip_report(&task, 1), "a persistently damaged row is logged once");
    assert!(super::subagents::first_skip_report(&task, 2), "a new count is logged");
    assert!(super::subagents::first_skip_report(&other, 1), "another task is logged");
}

#[test]
fn stop_is_saved_for_a_running_task_whose_saved_device_is_unreadable() {
    let (store, task) = empty_session();
    let stop_requested = |sid: &str| -> i64 { store.db.query_row("SELECT stop_requested FROM sessions WHERE id=?1", [sid], |r| r.get(0)).unwrap() };
    // Restart recovery keeps such a task as it is (it cannot tell where the task runs), so
    // nothing would ever end it: Stop must be able to.
    store.db.execute("UPDATE sessions SET status='running',remote_device=CAST(X'FF' AS TEXT) WHERE id=?1", [&task.id]).unwrap();
    store.request_stop(&task.id).unwrap();
    assert_eq!(stop_requested(&task.id), 1);
    // A device stored as bytes is not readable text either.
    store.db.execute("UPDATE sessions SET stop_requested=0,remote_device=X'686F7374' WHERE id=?1", [&task.id]).unwrap();
    store.request_stop(&task.id).unwrap();
    assert_eq!(stop_requested(&task.id), 1);
    // A remote run, or a start still waiting for its readable device, is not stopped here.
    for device in ["'host'", "CAST(X'FF' AS TEXT)"] {
        store.db.execute(&format!("UPDATE sessions SET stop_requested=0,remote_device={device},remote_session='h1' WHERE id=?1"), [&task.id]).unwrap();
        store.request_stop(&task.id).unwrap();
        assert_eq!(stop_requested(&task.id), 0, "a remote run ({device})");
    }
    store.db.execute("UPDATE sessions SET remote_device='host',remote_session=NULL WHERE id=?1", [&task.id]).unwrap();
    store.request_stop(&task.id).unwrap();
    assert_eq!(stop_requested(&task.id), 0, "a start still waiting for its host is cancelled, not recorded");
    // Only a running or waiting task takes a Stop.
    store.db.execute("UPDATE sessions SET remote_device=CAST(X'FF' AS TEXT),status='idle' WHERE id=?1", [&task.id]).unwrap();
    store.request_stop(&task.id).unwrap();
    assert_eq!(stop_requested(&task.id), 0);
}
