//! `dismiss_error_messages` takes the write lock up front (`in_transaction_immediate`): inside a
//! caller's transaction it nests as a savepoint, and against another connection's write lock it
//! waits for the busy timeout and fails before writing anything, or for the other writer's
//! commit and then acts on the committed rows.
//! Below those, message reads around unreadable saved values (beside `tests_messages.rs`, which
//! is near the 800-line limit): no row is left out, and no lost field reads as a real value.
use super::super::tests_sessions::empty_session;
use super::super::*;

/// Two error rows in `sid`, by id.
fn two_errors(store: &Store, sid: &str) -> [i64; 2] {
    store.message(sid, "error", "first").unwrap();
    store.message(sid, "error", "second").unwrap();
    let ids: Vec<i64> = store.messages(sid, None).unwrap().iter().filter(|m| m.role == "error").map(|m| m.id).collect();
    ids.try_into().unwrap()
}

fn error_count(store: &Store, sid: &str) -> i64 {
    store.db.query_row("SELECT COUNT(*) FROM messages WHERE session_id=?1 AND role='error'", [sid], |row| row.get(0)).unwrap()
}

#[test]
fn dismissing_errors_nests_as_a_savepoint_in_an_open_transaction() {
    let (store, task) = empty_session();
    let [first, second] = two_errors(&store, &task.id);
    store.db.execute_batch("BEGIN").unwrap();
    store.db.execute("UPDATE sessions SET title='Outer write' WHERE id=?1", [&task.id]).unwrap();
    // The second delete fails after the first already ran.
    store
        .db
        .execute_batch(&format!(
            "CREATE TEMP TRIGGER fail_dismiss BEFORE DELETE ON main.messages WHEN OLD.id={second}
             BEGIN SELECT RAISE(ABORT,'injected failure'); END;"
        ))
        .unwrap();
    let error = store.dismiss_error_messages(&task.id, &[first, second]).unwrap_err();
    assert!(error.contains("injected failure"), "{error}");
    assert!(!store.db.is_autocommit(), "only the savepoint rolled back; the caller's transaction is open");
    assert_eq!(error_count(&store, &task.id), 2, "the first delete was rolled back with its savepoint");

    store.db.execute_batch("DROP TRIGGER temp.fail_dismiss").unwrap();
    assert_eq!(store.dismiss_error_messages(&task.id, &[first, second]).unwrap(), 2);
    assert!(!store.db.is_autocommit(), "a nested success leaves the caller to commit");
    store.db.execute_batch("COMMIT").unwrap();
    assert_eq!(error_count(&store, &task.id), 0);
    let title: String = store.db.query_row("SELECT title FROM sessions WHERE id=?1", [&task.id], |row| row.get(0)).unwrap();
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
fn dismissing_errors_under_another_writer_fails_busy_without_writing() {
    let directory = TempDir(std::env::temp_dir().join(format!("pandacode-dismiss-busy-{}", id())));
    std::fs::create_dir_all(&directory.0).unwrap();
    let path = directory.0.join("store.db");
    let store = Store::open(&path).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap();
    let task = store.create_session(&project.id, "claude", "sonnet", "auto").unwrap();
    let errors = two_errors(&store, &task.id);
    store.db.busy_timeout(std::time::Duration::from_millis(50)).unwrap();

    let writer = rusqlite::Connection::open(&path).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    let started = std::time::Instant::now();
    let error = store.dismiss_error_messages(&task.id, &errors).unwrap_err();
    assert!(error.contains("locked") || error.contains("busy"), "{error}");
    assert!(started.elapsed() >= std::time::Duration::from_millis(40), "it waited for the busy timeout");
    assert!(store.db.is_autocommit(), "the failed BEGIN IMMEDIATE left no transaction open");
    writer.execute_batch("ROLLBACK").unwrap();
    assert_eq!(error_count(&store, &task.id), 2, "nothing was written");

    assert_eq!(store.dismiss_error_messages(&task.id, &errors).unwrap(), 2, "it succeeds once the lock is free");
}

#[test]
fn dismissing_errors_waits_for_another_writer_then_acts_on_its_commit() {
    let directory = TempDir(std::env::temp_dir().join(format!("pandacode-dismiss-wait-{}", id())));
    std::fs::create_dir_all(&directory.0).unwrap();
    let path = directory.0.join("store.db");
    let store = Store::open(&path).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap();
    let task = store.create_session(&project.id, "claude", "sonnet", "auto").unwrap();
    let [first, second] = two_errors(&store, &task.id);
    // The competing transaction commits only when this connection requests its write lock.
    let writer = rusqlite::Connection::open(&path).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    writer.execute("DELETE FROM messages WHERE id=?1", [first]).unwrap();
    let third: i64 = writer
        .query_row("INSERT INTO messages(session_id,role,content,created_at) VALUES(?1,'error','third',0) RETURNING id", [&task.id], |row| row.get(0))
        .unwrap();
    store.commit_writer_on_busy(writer);

    let result = store.dismiss_error_messages(&task.id, &[first, second, third]);
    assert_eq!(result, Ok(2), "it deleted the committed rows: the writer's insert, not its delete");
    assert!(store.db.is_autocommit());
    assert_eq!(error_count(&store, &task.id), 0);
}

/// Inserts a message row from raw SQL values, CHECK constraints off, and returns its id.
fn raw_message(store: &Store, sid: &str, role: &str, content: &str) -> i64 {
    store.db.execute_batch("PRAGMA ignore_check_constraints=ON").unwrap();
    let id: i64 = store
        .db
        .query_row(&format!("INSERT INTO messages(session_id,role,content,created_at) VALUES(?1,{role},{content},1) RETURNING id"), [sid], |row| row.get(0))
        .unwrap();
    store.db.execute_batch("PRAGMA ignore_check_constraints=OFF").unwrap();
    id
}

#[test]
fn transcript_rows_decode_utf8_blobs_and_label_unreadable_values() {
    let (store, task) = empty_session();
    let blob = raw_message(&store, &task.id, "'user'", "CAST('Hello' AS BLOB)");
    let broken = raw_message(&store, &task.id, "'assistant'", "CAST(X'6869FF6869' AS TEXT)");
    let hidden = raw_message(&store, &task.id, "CAST(X'FF' AS TEXT)", "'private prompt'");
    let page = store.message_page(&task.id, None).unwrap();
    let rows: Vec<_> = page.messages.iter().map(|m| (m.id, m.role.as_str(), m.content.as_str())).collect();
    assert_eq!(
        rows,
        [
            (blob, "user", "Hello"),
            // Never replacement characters standing in for the saved reply.
            (broken, "assistant", "Saved message content is unavailable."),
            // An unreadable role could be an app-origin prompt: only the notice shows.
            (hidden, "system", "Saved message content is unavailable."),
        ]
    );
    let json = serde_json::to_value(store.listed_message_page(&task.id, None).unwrap().messages).unwrap();
    assert!(json[0].get("unreadableFields").is_none());
    assert_eq!(json[1]["unreadableFields"], serde_json::json!(["content", "authorProvider"]));
    assert_eq!(json[2]["unreadableFields"], serde_json::json!(["role"]));
    assert!(store.message_page(&task.id, Some(hidden)).unwrap().messages.iter().all(|m| m.id < hidden));
}

#[test]
fn transcript_marks_bad_optional_fields_separately_from_null() {
    let (store, task) = empty_session();
    let intact = store.insert_message(&task.id, "user", "First").unwrap();
    let damaged = store.insert_message(&task.id, "user", "Second").unwrap();
    store.db.execute("UPDATE messages SET turn_duration_ms='bad',created_at=X'FF' WHERE id=?1", [damaged]).unwrap();
    store.db.execute_batch("PRAGMA ignore_check_constraints=ON").unwrap();
    store.db.execute("INSERT INTO turn_changes(id,session_id,message_id,summary,created_at) VALUES('change',?1,?2,X'FF',1)", params![task.id, damaged]).unwrap();
    store.db.execute_batch("PRAGMA ignore_check_constraints=OFF").unwrap();
    let page = serde_json::to_value(store.listed_message_page(&task.id, None).unwrap()).unwrap();
    assert_eq!(page["messages"][0]["id"], intact);
    assert!(page["messages"][0].get("unreadableFields").is_none());
    let row = &page["messages"][1];
    assert_eq!(row["id"], damaged);
    assert_eq!(row["content"], "Second");
    assert!(row["turnDurationMs"].is_null());
    assert!(row.get("turnChanges").is_none());
    assert_eq!(row["unreadableFields"], serde_json::json!(["createdAt", "turnDurationMs", "turnChanges"]));
}

#[test]
fn damaged_handoff_refuses_fork_routing_and_preserves_the_transcript() {
    let (store, task) = empty_session();
    let earlier = store.insert_message(&task.id, "assistant", "First response").unwrap();
    store.configure(&task.id, "codex", "default", None).unwrap();
    let handoff = store.db.last_insert_rowid();
    let later = store.insert_message(&task.id, "assistant", "Second response").unwrap();
    assert_eq!(store.provider_at_message(&task.id, earlier).unwrap(), task.provider);
    store.db.execute("UPDATE messages SET content=CAST(CAST(content AS BLOB) || X'00FF' AS TEXT) WHERE id=?1", [handoff]).unwrap();
    assert!(store.provider_at_message(&task.id, earlier).unwrap_err().contains("unreadable"));
    assert!(crate::conversation_fork::at_message(&store, &task.id, earlier).unwrap_err().contains("unreadable"));
    assert_eq!(store.provider_at_message(&task.id, later).unwrap(), "codex");
    for before in [None, Some(handoff)] {
        let page = serde_json::to_value(store.listed_message_page(&task.id, before).unwrap()).unwrap();
        let row = &page["messages"][0];
        assert_eq!(row["id"], earlier);
        assert_eq!(row["content"], "First response");
        assert!(row.get("authorProvider").is_none());
        assert_eq!(row["unreadableFields"], serde_json::json!(["authorProvider"]));
    }
}

#[test]
fn full_message_reads_refuse_unreadable_bytes() {
    let (store, task) = empty_session();
    let blob = raw_message(&store, &task.id, "'user'", "CAST('Hello' AS BLOB)");
    assert_eq!(store.message_content(&task.id, blob).unwrap(), "Hello");
    let broken = raw_message(&store, &task.id, "'assistant'", "CAST(X'6869FF' AS TEXT)");
    let error = store.message_content(&task.id, broken).unwrap_err();
    assert!(error.contains("unreadable"), "{error}");
    let hidden = raw_message(&store, &task.id, "CAST(X'FF' AS TEXT)", "'private prompt'");
    let error = store.message_content(&task.id, hidden).unwrap_err();
    assert!(error.contains("unreadable"), "{error}");
    let tool = raw_message(&store, &task.id, "'tool'", "CAST(X'FF' AS TEXT)");
    assert!(store.message_content(&task.id, tool).unwrap_err().contains("Choose a saved"));
}

#[test]
fn retry_requires_a_readable_error_prompt_and_turn_boundary() {
    let (store, task) = empty_session();
    let prompt = store.insert_message(&task.id, "user", "Do it").unwrap();
    raw_message(&store, &task.id, "'error'", "CAST(X'7B22FF' AS TEXT)");
    assert!(store.last_failed_turn(&task.id).unwrap_err().contains("saved error is unreadable"));
    let error = store.insert_message(&task.id, "error", "boom").unwrap();
    let failed = store.last_failed_turn(&task.id).unwrap().unwrap();
    assert_eq!((failed.message_id, failed.text.as_str(), failed.error_id), (prompt, "Do it", error));
    assert_eq!((failed.failure, failed.login_command), (None, None));
    raw_message(&store, &task.id, "CAST(X'FF' AS TEXT)", "'later turn'");
    assert!(store.last_failed_turn(&task.id).unwrap_err().contains("message role is unreadable"));
    // Retrying sends the prompt again as saved: never a lossy copy.
    raw_message(&store, &task.id, "'user'", "CAST(X'446FFF' AS TEXT)");
    store.insert_message(&task.id, "error", "boom").unwrap();
    let refused = store.last_failed_turn(&task.id).unwrap_err();
    assert!(refused.contains("cannot be sent again"), "{refused}");
    store.insert_message(&task.id, "coordination", "Private coordination turn").unwrap();
    store.insert_message(&task.id, "error", "boom").unwrap();
    assert!(store.last_failed_turn(&task.id).unwrap().is_none(), "a coordination failure cannot replay an older user prompt");
}

#[test]
fn search_results_keep_their_place_and_name_unreadable_fields() {
    let (store, task) = empty_session();
    store
        .db
        .execute("UPDATE sessions SET title='needle healthy' WHERE id=?1", [&task.id])
        .unwrap();
    store.db.execute("INSERT INTO sessions(id,project_id,title,provider,model,mode,status,created_at,updated_at)
        VALUES(X'FE',?1,'needle damaged','claude','m','ask','idle',1,1)", [&task.project_id]).unwrap();
    store.db.execute("INSERT INTO messages(session_id,role,content,created_at) VALUES(X'FE','user',CAST('a needle in a blob' AS BLOB),1)", []).unwrap();
    let found = store.search_tasks(&task.project_id, "needle", 10).unwrap();
    assert_eq!(found.len(), 2);
    let damaged = found.iter().find(|s| s["taskId"].is_null()).unwrap();
    assert_eq!(damaged["unreadableFields"], serde_json::json!(["taskId"]));
    assert_eq!(damaged["title"], "needle damaged");
    assert_eq!(damaged["excerpt"], "a needle in a blob", "UTF-8 in a BLOB is readable");
    let healthy = found.iter().find(|s| s["taskId"] == task.id.as_str()).unwrap();
    assert!(healthy.get("unreadableFields").is_none());
}

#[test]
fn prompt_activity_counts_every_prompt_under_a_label_when_unreadable() {
    let (store, task) = empty_session();
    for (id, provider) in [("bad-a", "X'FE'"), ("bad-b", "X'FF'")] {
        store.db.execute(&format!("INSERT INTO sessions(id,project_id,title,provider,model,mode,status,created_at,updated_at)
            VALUES('{id}',?1,'t',{provider},'m','ask','idle',1,1)"), [&task.project_id]).unwrap();
    }
    let hour = 3_600_000_i64;
    for (sid, at) in [(task.id.as_str(), 5 * hour), ("bad-a", 5 * hour), ("bad-b", 5 * hour + 1), (task.id.as_str(), 6 * hour)] {
        store.db.execute("INSERT INTO messages(session_id,role,content,created_at) VALUES(?1,'user','p',?2)", params![sid, at]).unwrap();
    }
    // A REAL creation time still names its hour.
    store.db.execute("INSERT INTO messages(session_id,role,content,created_at) VALUES(?1,'user','p',?2)", params![task.id, 6.0 * hour as f64 + 0.5]).unwrap();
    let mut activity = store.prompt_activity(0).unwrap();
    activity.sort();
    assert_eq!(activity, [(5, "claude".to_string(), 1), (5, "unavailable".to_string(), 2), (6, "claude".to_string(), 2)]);
}

#[test]
fn task_links_keep_labels_and_name_their_unreadable_fields() {
    let (store, task) = empty_session();
    store.db.execute("INSERT INTO task_links(session_id,kind,number,url,title,state,checked_at) VALUES
        (?1,'issue',1,'https://example.test/1',X'FF',CAST(X'FF' AS TEXT),'soon'),(?1,'pull',2,X'FF','Bad URL','open',1)", [&task.id]).unwrap();
    let detail = store.display_session(&task.id).unwrap();
    let listed = store.sessions().unwrap().into_iter().find(|s| s.id == task.id).unwrap();
    for row in [&detail, &listed] {
        let issue = row.issue.as_ref().unwrap();
        assert_eq!((issue.number, issue.title.as_str(), issue.state.as_str(), issue.checked_at), (1, "Unavailable", "unavailable", 0));
        let pull = row.pull_request.as_ref().expect("an unreadable URL keeps the link in its place");
        assert_eq!((pull.number, pull.url.as_str(), pull.title.as_str()), (2, "", "Bad URL"));
        assert!(row.unreadable_fields.contains(&"issue") && row.unreadable_fields.contains(&"pullRequest"), "{:?}", row.unreadable_fields);
    }
    let numbers: Vec<i64> = store.project_links(&task.project_id).unwrap().iter().map(|(_, _repo, link)| link.number).collect();
    assert_eq!(numbers, [1, 2], "a refresh still sees every link it can address");
    // A refresh needs each link's number: one it cannot read fails the batch instead of hiding.
    let other = store.create_session(&task.project_id, "codex", "default", "auto").unwrap();
    store.db.execute("INSERT INTO task_links(session_id,kind,number,url) VALUES(?1,'issue',X'01','url')", [&other.id]).unwrap();
    let error = store.project_links(&task.project_id).unwrap_err();
    assert!(error.contains("unreadable"), "{error}");
    let other = store.display_session(&other.id).unwrap();
    assert!(other.issue.is_none() && other.unreadable_fields.contains(&"issue"), "{:?}", other.unreadable_fields);
}

#[test]
fn usage_links_fail_rather_than_undercount() {
    let (store, task) = empty_session();
    store.resume(&task.id, "healthy").unwrap();
    assert_eq!(store.usage_links(&task.id).unwrap(), ["healthy"]);
    store.db.execute("INSERT INTO task_usage_links(session_id,harness_id,created_at) VALUES(?1,CAST(X'FF' AS TEXT),1)", [&task.id]).unwrap();
    let error = store.usage_links(&task.id).unwrap_err();
    assert!(error.contains("unreadable"), "{error}");
}

#[test]
fn model_export_labels_unreadable_fields_instead_of_dropping_or_misreporting() {
    let (store, task) = empty_session();
    let [damaged, reported, unreported] = ["One", "Two", "Three"].map(|text| store.insert_message(&task.id, "user", text).unwrap());
    for turn in [damaged, reported, unreported] {
        store.record_requested_model(turn, "codex", "gpt-6", Some("high")).unwrap();
    }
    store.record_reported_model(reported, "gpt-6").unwrap();
    store.db.execute("UPDATE messages SET created_at=X'00' WHERE id=?1", [damaged]).unwrap();
    store.db.execute("UPDATE task_model_runs SET requested_effort=X'FF',reported_model=CAST(X'FF' AS TEXT) WHERE turn_message_id=?1", [damaged]).unwrap();
    let mut output = String::new();
    store.append_model_export(&task.id, &mut output, 4096).unwrap();
    let lines: Vec<&str> = output.lines().filter(|line| line.starts_with("- ")).collect();
    assert_eq!(lines.len(), 3, "{output}");
    assert!(lines[0].starts_with("- time unavailable · Lead · `codex` · requested `gpt-6` · reported model unavailable · effort unavailable"), "{}", lines[0]);
    assert!(lines[1].ends_with("· reported `gpt-6` · effort `high`"), "{}", lines[1]);
    assert!(lines[2].ends_with("· model unreported · effort `high`"), "{}", lines[2]);
}
