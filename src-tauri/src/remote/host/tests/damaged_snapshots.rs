//! `team_states` with damaged team snapshots.
use super::*;

#[test]
fn connect_and_desktop_decode_the_same_saved_messages() {
    let store = crate::storage::Store::open(std::path::Path::new(":memory:")).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap();
    let task = store.create_session(&project.id, "codex", "gpt", "ask").unwrap();
    let handoff = r#"{"fromProvider":"claude","toProvider":"codex","summary":"Résumé"}"#;
    for as_blob in [false, true] {
        for (role, content) in [("assistant", "Résumé 🐼"), ("handoff", handoff)] {
            let id = store.insert_message(&task.id, role, content).unwrap();
            if as_blob {
                store.db.execute("UPDATE messages SET content=CAST(content AS BLOB) WHERE id=?1", [id]).unwrap();
            }
        }
    }
    let bad = store.insert_message(&task.id, "handoff", "").unwrap();
    store.db.execute("UPDATE messages SET content=X'FF' WHERE id=?1", [bad]).unwrap();
    let desktop = store.messages(&task.id, None).unwrap();
    assert_eq!(desktop.iter().map(|msg| msg.content.as_str()).collect::<Vec<_>>(),
        ["Résumé 🐼", handoff, "Résumé 🐼", handoff, UNAVAILABLE_CONTENT]);
    for page in [MessagePaging::After { after_id: 0, limit: 5 }, MessagePaging::Tail { limit: 5 }, MessagePaging::Before { before_id: bad + 1, limit: 5 }] {
        let page = messages_page_with(&store.db, &task.id, page).unwrap();
        let rows = page["messages"].as_array().unwrap();
        assert_eq!(rows.len(), desktop.len());
        for (saved, remote) in desktop.iter().zip(rows) {
            assert_eq!(remote["id"], saved.id);
            assert_eq!(remote["content"], saved.content);
            if saved.id == bad {
                assert_eq!(remote["unreadableFields"], json!(["content"]));
            } else {
                assert!(remote.get("unreadableFields").is_none());
            }
        }
    }
    for (role, content, expected) in [
        ("assistant", &[0xff][..], UNAVAILABLE_CONTENT),
        ("user", "A 🐼".as_bytes(), "A 🐼"),
        ("handoff", &[0x17, b'q'], UNAVAILABLE_CONTENT), // SQLite JSONB string, valid UTF-8 bytes.
    ] {
        store.db.execute("UPDATE messages SET role=?2,content=?3 WHERE id=?1", rusqlite::params![bad, role, content]).unwrap();
        let desktop = store.messages(&task.id, None).unwrap();
        let remote = messages_page(&store.db, &task.id, bad - 1).unwrap();
        assert_eq!(desktop.last().unwrap().content, expected);
        assert_eq!(remote["messages"][0]["content"], expected);
    }
    store.db.execute("UPDATE messages SET role=X'FF',content='hidden',created_at=X'FF',turn_duration_ms=X'FF' WHERE id=?1", [bad]).unwrap();
    let remote = messages_page(&store.db, &task.id, bad - 1).unwrap();
    let row = &remote["messages"][0];
    assert_eq!(row["content"], UNAVAILABLE_CONTENT);
    assert_eq!(row["unreadableFields"], json!(["role", "createdAt", "turnDurationMs"]));
}

#[test]
fn routing_reads_distinguish_missing_rows_from_unreadable_destinations() {
    let store = crate::storage::Store::open(std::path::Path::new(":memory:")).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap();
    let task = store.create_session(&project.id, "codex", "gpt", "ask").unwrap();
    assert!(task_reads::pull(&store, &task.id).unwrap().is_none());
    store.db.execute("INSERT INTO task_links(session_id,kind,number,url,state,checked_at)
        VALUES(?1,'pull',2,'https://github.com/org/repo/pull/2','open',X'FF')", [&task.id]).unwrap();
    assert_eq!(task_reads::pull(&store, &task.id).unwrap().unwrap().number, 2);
    store.db.execute("UPDATE task_links SET url=X'FF' WHERE session_id=?1", [&task.id]).unwrap();
    assert!(task_reads::pull(&store, &task.id).is_err());
    assert!(!task_reads::team_active(&store, &task.id).unwrap());
    store.db.execute("INSERT INTO architect_teams VALUES(?1,'{status:\"running\",revision:\"damaged\"}')", [&task.id]).unwrap();
    assert!(task_reads::team_active(&store, &task.id).unwrap());
    store.db.execute("UPDATE architect_teams SET content=X'FF' WHERE session_id=?1", [&task.id]).unwrap();
    // A snapshot whose status does not read is no active team: Stop goes through `stop_session`,
    // which stops the saved team and falls back to its run when the snapshot no longer decodes.
    assert!(!task_reads::team_active(&store, &task.id).unwrap());
    store.db.execute("UPDATE architect_teams SET content='{\"status\":\"later\"}' WHERE session_id=?1", [&task.id]).unwrap();
    assert!(task_reads::team_active(&store, &task.id).unwrap_err().contains("Unknown saved team status"));
    store.db.execute("UPDATE sessions SET title=X'FF',updated_at=X'FF' WHERE id=?1", [&task.id]).unwrap();
    assert!(require_local(&store, &task.id).is_ok());
    assert_eq!(task_reads::checkout(&store, &task.id).unwrap().project_id, project.id);
    store.db.execute("UPDATE sessions SET remote_device=X'FF' WHERE id=?1", [&task.id]).unwrap();
    assert!(require_local(&store, &task.id).is_err());
    assert!(task_reads::checkout(&store, &task.id).is_err());
}

#[test]
fn connect_stop_routes_interrupted_and_stopped_teams_as_inactive() {
    let store = crate::storage::Store::open(std::path::Path::new(":memory:")).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap();
    let task = store.create_session(&project.id, "codex", "gpt", "ask").unwrap();
    // Restart recovery keeps a team and its workers, changing only the statuses.
    store.db.execute(
        "INSERT INTO architect_teams(session_id,content) VALUES(?1,'{\"status\":\"running\",\"workers\":[{\"id\":\"w\",\"status\":\"stopped\"}]}')",
        [&task.id],
    ).unwrap();
    assert!(task_reads::team_active(&store, &task.id).unwrap());
    for status in ["interrupted", "stopped"] {
        store.db.execute("UPDATE architect_teams SET content=json_set(content,'$.status',?2) WHERE session_id=?1", rusqlite::params![task.id, status]).unwrap();
        assert!(!task_reads::team_active(&store, &task.id).unwrap(), "{status} routes Stop to stop_session");
    }
}

#[test]
fn message_pages_keep_damaged_tools_and_readable_blob_tools_in_order() {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch(r#"CREATE TABLE sessions(id TEXT, title TEXT);
        CREATE TABLE messages(id INTEGER PRIMARY KEY, session_id TEXT, role TEXT, content TEXT, created_at INTEGER, turn_duration_ms INTEGER);
        INSERT INTO sessions VALUES('s','Task');
        INSERT INTO messages VALUES(1,'s','user','Check',1,NULL),(2,'s','tool',X'7C6F7574707574FF',2,NULL),
            (3,'s','tool',CAST('{"status":"complete"}' AS BLOB),3,NULL),(4,'s','assistant','Done',4,NULL);"#).unwrap();
    for page in [MessagePaging::After { after_id: 0, limit: 4 }, MessagePaging::Tail { limit: 4 }, MessagePaging::Before { before_id: 5, limit: 4 }] {
        let page = messages_page_with(&db, "s", page).unwrap();
        let rows = page["messages"].as_array().unwrap();
        assert_eq!(rows.iter().map(|row| row["content"].as_str().unwrap()).collect::<Vec<_>>(),
            ["Check", "Saved message content is unavailable.", r#"{"status":"complete"}"#, "Done"]);
        assert_eq!(rows[1]["id"], 2);
    }
    assert_eq!(db.query_row("SELECT hex(content) FROM messages WHERE id=2", [], |r| r.get::<_, String>(0)).unwrap(), "7C6F7574707574FF");
}

#[test]
fn unreadable_attachment_ids_leave_other_page_attachments_available() {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE message_attachments(message_id INTEGER,session_id TEXT,id TEXT,kind TEXT,name TEXT,mime TEXT,bytes INTEGER,width INTEGER,height INTEGER);
        INSERT INTO message_attachments VALUES (1,'s',X'FF','image','bad.png','image/png',4,1,1),(1,'s','good','image','good.png','image/png',4,1,1);").unwrap();
    let attachments = page_attachments(&db, "s", &[json!({"id":1})]).unwrap();
    assert_eq!(attachments[&1].len(), 1);
    assert_eq!(attachments[&1][0]["id"], "good");
}

#[test]
fn worker_history_keeps_messages_with_unreadable_tool_content_or_summary() {
    let store = crate::storage::Store::open(std::path::Path::new(":memory:")).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap();
    let parent = store.create_session(&project.id, "claude", "sonnet", "full").unwrap();
    let child = store.create_session(&project.id, "codex", "gpt", "full").unwrap();
    let mut team = team_fixture(vec![worker_fixture("w1", "running")]);
    team.session_id = parent.id.clone();
    team.workers[0].session_id = child.id.clone();
    store.db.execute("INSERT INTO architect_teams VALUES(?1,?2)", rusqlite::params![parent.id, serde_json::to_string(&team).unwrap()]).unwrap();
    let tool = store.insert_message(&child.id, "tool", "").unwrap();
    let change = store.insert_message(&child.id, "changes", "").unwrap();
    let assistant = store.insert_message(&child.id, "assistant", "Done").unwrap();
    let handoff = r#"{"fromProvider":"claude","toProvider":"codex","summary":"Résumé"}"#;
    let switch = store.insert_message(&child.id, "handoff", handoff).unwrap();
    store.db.execute("UPDATE messages SET content=CAST(content AS BLOB) WHERE id IN (?1,?2)", [assistant, switch]).unwrap();
    store.db.execute("UPDATE messages SET content=X'FF' WHERE id=?1", [tool]).unwrap();
    store.db.execute("INSERT INTO turn_changes(id,session_id,message_id,summary,created_at,diff_bytes) VALUES('bad',?1,?2,'{}',0,0)", rusqlite::params![child.id, change]).unwrap();
    let page = worker_messages(&store, &parent.id, "w1", 0, None, 10).unwrap();
    let rows = page["messages"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0]["content"], "Saved message content is unavailable.");
    assert_eq!(rows[0]["unreadableFields"], json!(["content"]));
    assert!(rows[1]["turnChanges"].is_null());
    assert_eq!(rows[1]["unreadableFields"], json!(["turnChanges"]));
    assert_eq!(rows[2]["content"], "Done");
    assert_eq!(rows[2]["authorProvider"], "claude");
    assert_eq!(rows[3]["content"], handoff);
}

#[test]
fn unreadable_subscription_title_keeps_both_subscribed_sessions() {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE sessions(id TEXT,status TEXT,title TEXT,last_prompt_at INTEGER,remote_device TEXT);
        CREATE TABLE messages(id INTEGER,session_id TEXT);
        INSERT INTO sessions VALUES('a','idle',X'FF',NULL,NULL),('b','waiting','Review',7,NULL);").unwrap();
    let rows = subscribed_rows(&db, &["a".into(), "b".into()]).unwrap();
    assert_eq!(rows["a"].0, "idle");
    assert_eq!(rows["a"].1, "Title unavailable");
    assert_eq!(rows["b"], ("waiting".into(), "Review".into(), 0, Some(7)));
}

#[test]
fn unreadable_desktop_thread_keeps_the_bot_and_its_neighbors() {
    let store = crate::storage::Store::open(std::path::Path::new(":memory:")).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap();
    let session = store.create_session(&project.id, "codex", "gpt", "ask").unwrap();
    for id in ["a", "b"] {
        store.db.execute("INSERT INTO bots(id,name,project_id,provider,model,mode,created_at,updated_at)
            VALUES(?1,?1,?2,'codex','gpt','ask',0,0)", [id, &project.id]).unwrap();
    }
    store.db.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
    store.db.execute("INSERT INTO bot_threads(bot_id,channel_id,external_id,session_id,updated_at)
        VALUES('a','desktop','desktop',X'FF',0),('b','desktop','desktop',?1,0)", [&session.id]).unwrap();
    store.db.execute_batch("PRAGMA foreign_keys=ON").unwrap();
    let state = AppState { store: std::sync::Arc::new(std::sync::Mutex::new(store)),
        agents: Default::default(), terminals: Default::default(), shutdown: Default::default() };
    let listing = bots_list(&state).unwrap();
    let bots = listing["bots"].as_array().unwrap();
    assert_eq!(bots.len(), 2);
    assert!(bots.iter().find(|b| b["id"] == "a").unwrap()["desktopSession"].is_null());
    assert_eq!(bots.iter().find(|b| b["id"] == "b").unwrap()["desktopSession"], session.id);
}

#[test]
fn a_bad_team_revision_leaves_healthy_states_in_the_batch() {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch(r#"CREATE TABLE architect_teams(session_id TEXT PRIMARY KEY, content TEXT);
        INSERT INTO architect_teams VALUES ('bad','{"status":"running","revision":"17"}'),
                                          ('good','{"status":"waiting","revision":4}');"#).unwrap();
    let states = team_states(&db, &["bad", "good"]).unwrap();
    assert_eq!(states["good"], team_state("waiting", 0, 4));
    assert!(!states["bad"].active());
}

#[test]
fn an_unreadable_snapshot_invalidates_a_cached_running_team() {
    let id = "cached-then-truncated";
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute("CREATE TABLE architect_teams(session_id TEXT PRIMARY KEY, content TEXT)", []).unwrap();
    db.execute("INSERT INTO architect_teams VALUES(?1,?2)", [id, r#"{"status":"running","revision":17}"#]).unwrap();
    assert_eq!(observed_team_states(&db, &[id]).unwrap()[id], team_state("running", 0, 17));

    db.execute("UPDATE architect_teams SET content='{' WHERE session_id=?1", [id]).unwrap();
    assert!(!observed_team_states(&db, &[id]).unwrap()[id].active());
    db.execute("UPDATE architect_teams SET content=?2 WHERE session_id=?1", [id, r#"{"status":"paused","revision":0}"#]).unwrap();
    assert_eq!(observed_team_states(&db, &[id]).unwrap()[id], team_state("paused", 0, 0));
}

#[test]
fn team_states_read_damaged_snapshots_as_inactive_without_failing() {
    let mut team = team_fixture(vec![worker_fixture("w1", "running"), worker_fixture("w2", "completed")]);
    team.status = "running".into();
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute("CREATE TABLE architect_teams(session_id TEXT PRIMARY KEY, content TEXT NOT NULL)", []).unwrap();
    db.execute("INSERT INTO architect_teams VALUES(?1,?2)", rusqlite::params![team.session_id, serde_json::to_string(&team).unwrap()]).unwrap();
    db.execute("INSERT INTO architect_teams VALUES('truncated','{\"status\":\"running\",\"workers\":[')", []).unwrap();
    db.execute("INSERT INTO architect_teams VALUES('garbage',X'DEADBEEF00')", []).unwrap();
    db.execute("INSERT INTO architect_teams VALUES('odd-workers','{\"status\":\"running\",\"workers\":[\"not an object\"]}')", []).unwrap();
    let states = team_states(&db, &["team-session", "truncated", "garbage", "odd-workers"]).unwrap();
    assert_eq!(states["team-session"], TeamState::of(&team), "a valid row is unchanged");
    assert_eq!(states["team-session"].active_workers, 1);
    for damaged in ["truncated", "garbage"] {
        assert_eq!(states[damaged], TeamState::default(), "{damaged} has no readable revision");
        assert!(!states[damaged].active());
    }
    assert_eq!(states["odd-workers"], team_state("running", 0, 0), "a non-object worker is not counted");
}
