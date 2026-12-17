//! User-facing storage reads keep healthy rows alongside unreadable saved data.
use super::tests_sessions::empty_session;
use super::*;

#[test]
fn damaged_tool_content_keeps_its_place_in_the_message_page() {
    let (store, task) = empty_session();
    let first = store
        .insert_message(&task.id, "user", "Run the check")
        .unwrap();
    let damaged = store.insert_message(&task.id, "tool", "tool").unwrap();
    store
        .db
        .execute(
            "UPDATE messages SET content=X'7C6F7574707574FF' WHERE id=?1",
            [damaged],
        )
        .unwrap();
    let readable = store.insert_message(&task.id, "tool", "tool").unwrap();
    let snapshot = r#"{"type":"tool_activity","status":"completed"}"#;
    store
        .db
        .execute(
            "UPDATE messages SET content=?1 WHERE id=?2",
            params![snapshot.as_bytes(), readable],
        )
        .unwrap();
    let last = store
        .insert_message(&task.id, "assistant", "Ready")
        .unwrap();
    let page = store.message_page(&task.id, None).unwrap();
    let messages: Vec<_> = page
        .messages
        .iter()
        .map(|m| (m.id, m.role.as_str(), m.content.as_str()))
        .collect();
    assert_eq!(
        messages,
        [
            (first, "user", "Run the check"),
            (damaged, "tool", "Saved message content is unavailable."),
            (readable, "tool", snapshot),
            (last, "assistant", "Ready")
        ]
    );
    assert!(!page.has_older);
    assert_eq!(
        store
            .db
            .query_row(
                "SELECT hex(content) FROM messages WHERE id=?1",
                [damaged],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
        "7C6F7574707574FF"
    );
}

#[test]
fn damaged_goal_is_marked_on_just_its_sidebar_row() {
    let (store, task) = empty_session();
    let other = store
        .create_session(&task.project_id, "codex", "default", "auto")
        .unwrap();
    store
        .db
        .execute(
            "UPDATE sessions SET goal_state=X'8CFF' WHERE id=?1",
            [&task.id],
        )
        .unwrap();
    let goal = r#"{"threadId":"t","objective":"Ship","status":"active","tokenBudget":null,"tokensUsed":0,"timeUsedSeconds":0,"createdAt":1,"updatedAt":2}"#;
    store
        .db
        .execute(
            "UPDATE sessions SET goal_state=?1 WHERE id=?2",
            params![goal, other.id],
        )
        .unwrap();
    let sessions = store.sessions().unwrap();
    assert_eq!(sessions.len(), 2);
    assert!(sessions
        .iter()
        .find(|s| s.id == task.id)
        .unwrap()
        .goal_state
        .is_none());
    let healthy = sessions.iter().find(|s| s.id == other.id).unwrap();
    assert_eq!(healthy.goal_state.as_ref().unwrap().objective, "Ship");
    assert_eq!(store.display_session(&task.id).unwrap().unreadable_fields, ["goalState"]);
}

const CHILD: &str = r#"{"id":"healthy","name":"Reviewer","prompt":"Check","status":"completed","response":"Café","tools":[],"startedAt":1,"updatedAt":2}"#;

#[test]
fn live_child_replacement_clears_only_its_own_unreadable_fields() {
    let (store, task) = empty_session();
    let store = std::sync::Mutex::new(store);
    let mut live = crate::subagent_state::SubagentState::default();
    let mut event = crate::event(&task.id, "subagent", "");
    event.data = Some(serde_json::from_str(CHILD).unwrap());
    live.record(&store, "run", &mut event).unwrap();
    let store = store.lock().unwrap();
    store.db.execute("UPDATE subagents SET content='{' WHERE session_id=?1", [&task.id]).unwrap();
    store.db.execute("INSERT INTO subagents(session_id,id,content,updated_at) VALUES(?1,'other','{',1)", [&task.id]).unwrap();
    let merged = ListedChildRow::merge_live(&live, store.listed_subagent_rows(&task.id).unwrap());
    let wire = serde_json::to_value(merged).unwrap();
    assert_eq!(wire[0]["id"], "run:healthy");
    assert_eq!(wire[0]["response"], "Café");
    assert!(wire[0].get("unreadableFields").is_none());
    assert_eq!(wire[1]["id"], "other");
    assert!(wire[1]["unreadableFields"].as_array().unwrap().contains(&serde_json::json!("status")));
}

#[test]
fn wrong_shape_child_does_not_hide_siblings_in_either_list() {
    let (store, task) = empty_session();
    // SQLite's substr would coerce a numeric prompt into a readable-looking string.
    let mistyped = CHILD.replace(r#""prompt":"Check""#, r#""prompt":7"#);
    store
        .save_subagent_rows(
            &task.id,
            &[
                ("healthy", CHILD, 2),
                ("broken", "{}", 3),
                ("mistyped", &mistyped, 4),
            ],
        )
        .unwrap();
    let rows = store.subagent_rows(&task.id).unwrap();
    assert_eq!(
        rows.iter().map(|r| (r.id.as_str(), r.name.as_str())).collect::<Vec<_>>(),
        [("mistyped", "Reviewer"), ("broken", "Unavailable"), ("healthy", "Reviewer")],
        "every child keeps its place and its readable name"
    );
    let listed = serde_json::to_value(store.listed_subagent_rows(&task.id).unwrap()).unwrap();
    assert_eq!(listed[0]["unreadableFields"], serde_json::json!(["prompt"]));
    // Full snapshots are merged over newer copies, so the full list is all or nothing.
    assert!(store.subagents(&task.id).unwrap_err().contains("unreadable"));
    assert_eq!(store.subagent(&task.id, "healthy").unwrap().unwrap().response, "Café");
}

#[test]
fn child_detail_and_lists_accept_utf8_json_stored_as_a_blob() {
    let (store, task) = empty_session();
    store
        .db
        .execute(
            "INSERT INTO subagents(session_id,id,content,updated_at) VALUES(?1,'healthy',?2,2)",
            params![task.id, CHILD.as_bytes()],
        )
        .unwrap();
    let detail = store.subagent(&task.id, "healthy").unwrap().unwrap();
    assert_eq!(detail.response, "Café");
    assert_eq!(
        store.subagents(&task.id).unwrap().as_slice(),
        std::slice::from_ref(&detail)
    );
    assert_eq!(
        store.subagent_rows(&task.id).unwrap(),
        [crate::subagent_state::SubagentRow::from(&detail)]
    );
    assert!(store.subagent(&task.id, "missing").unwrap().is_none());
}

#[test]
fn joined_summaries_decode_independently_and_preserve_message_ids() {
    let (store, task) = empty_session();
    let summary = r#"{"id":"change","files":[],"additions":0,"deletions":0,"truncated":false,"concurrent":false}"#;
    let wrong_shape = format!(r#"{{"unknown":"{}"}}"#, "x".repeat(2 * 1024 * 1024));
    let mut ids = Vec::new();
    for (name, json, blob) in [
        ("healthy", summary, false),
        ("blob", summary, true),
        ("empty", "{}", false),
        ("large", &wrong_shape, false),
    ] {
        let id = store.insert_message(&task.id, "changes", name).unwrap();
        store
            .db
            .execute(
                "INSERT INTO turn_changes(id,session_id,message_id,summary,created_at)
            VALUES(?1,?2,?3,CASE WHEN ?5 THEN CAST(?4 AS BLOB) ELSE ?4 END,1)",
                params![name, task.id, id, json, blob],
            )
            .unwrap();
        ids.push(id);
    }
    let page = store.message_page(&task.id, None).unwrap();
    assert_eq!(page.messages.iter().map(|m| m.id).collect::<Vec<_>>(), ids);
    assert_eq!(
        page.messages
            .iter()
            .map(|m| m.turn_changes.as_ref().map(|c| c.id.as_str()))
            .collect::<Vec<_>>(),
        [Some("change"), Some("change"), None, None]
    );
    assert!(store.db.query_row("SELECT typeof(summary)='blob' AND summary=CAST(?1 AS BLOB) FROM turn_changes WHERE id='blob'", [summary], |r| r.get::<_, bool>(0)).unwrap());
    assert!(store
        .db
        .query_row(
            "SELECT summary=?1 FROM turn_changes WHERE id='large'",
            [&wrong_shape],
            |r| r.get::<_, bool>(0)
        )
        .unwrap());
}

#[test]
fn damaged_handoff_after_the_page_leaves_the_saved_author_unavailable() {
    let (store, task) = empty_session();
    let answer = store
        .insert_message(&task.id, "assistant", "Answer")
        .unwrap();
    let handoff = store.insert_message(&task.id, "handoff", "notice").unwrap();
    store
        .db
        .execute("UPDATE messages SET content=X'FF' WHERE id=?1", [handoff])
        .unwrap();
    let page = store.listed_message_page(&task.id, Some(handoff)).unwrap();
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.messages[0].message.id, answer);
    assert!(page.messages[0].message.author_provider.is_none());
    assert_eq!(page.messages[0].unreadable_fields, ["authorProvider"]);
}

#[test]
fn a_readable_switch_naming_an_unknown_harness_keeps_its_text_and_leaves_the_author_unknown() {
    let (store, task) = empty_session();
    let earlier = store.insert_message(&task.id, "assistant", "Earlier answer").unwrap();
    // Saved by a build that knows a harness this one does not.
    let notice = r#"{"fromProvider":"claude","toProvider":"new-harness","summary":"Switched to a harness this build does not know."}"#;
    let switch = store.insert_message(&task.id, "handoff", notice).unwrap();
    let later = store.insert_message(&task.id, "assistant", "Later answer").unwrap();
    let page = || serde_json::to_value(store.listed_message_page(&task.id, None).unwrap()).unwrap()["messages"].as_array().unwrap().clone();
    let rows = page();
    assert_eq!(rows.iter().map(|row| row["id"].as_i64().unwrap()).collect::<Vec<_>>(), [earlier, switch, later]);
    assert_eq!(rows[1]["content"], notice, "the notice's own text is kept");
    assert!(rows[1].get("unreadableFields").is_none(), "{}", rows[1]);
    // Who answered before the switch is unknown; the task's own harness answers after it.
    assert!(rows[0].get("authorProvider").is_none());
    assert_eq!(rows[0]["unreadableFields"], serde_json::json!(["authorProvider"]));
    assert_eq!(rows[2]["authorProvider"], "claude");
    // Fork routing still declines the switch instead of choosing the current harness.
    assert!(store.provider_at_message(&task.id, earlier).unwrap_err().contains("unreadable"));
    assert_eq!(store.provider_at_message(&task.id, later).unwrap(), "claude");
    // A handoff row that is no switch at all is still shown as unavailable.
    let plain = store.insert_message(&task.id, "handoff", "notice").unwrap();
    let row = page().into_iter().find(|row| row["id"] == plain).unwrap();
    assert_eq!(row["content"], "Saved message content is unavailable.");
    assert_eq!(row["unreadableFields"], serde_json::json!(["content"]));
}

#[test]
fn sidebar_and_detail_isolate_unreadable_session_fields() {
    let (store, task) = empty_session();
    let other = store
        .create_session(&task.project_id, "codex", "default", "auto")
        .unwrap();
    store.db.execute("UPDATE sessions SET codex_settings=CAST('{\"enabled\":true}' AS BLOB),worktree_branch='main' WHERE id=?1", [&other.id]).unwrap();
    store
        .db
        .execute_batch("PRAGMA ignore_check_constraints=ON")
        .unwrap();
    store.db.execute("UPDATE sessions SET codex_settings=X'FF',resume_id=X'FF',worktree_path=X'FF',worktree_branch=X'FF',
        reasoning_effort=CAST(X'FF' AS TEXT),remote_device=X'FF',cloud=X'FF',task_description=X'FF' WHERE id=?1", [&task.id]).unwrap();
    store
        .db
        .execute_batch("PRAGMA ignore_check_constraints=OFF")
        .unwrap();
    let list = store.sessions().unwrap();
    assert_eq!(list.len(), 2);
    let sibling = list.iter().find(|s| s.id == other.id).unwrap();
    assert_eq!(sibling.codex_settings.as_ref().unwrap()["enabled"], true);
    assert_eq!(sibling.worktree_branch.as_deref(), Some("main"));
    for row in [
        list.into_iter().find(|s| s.id == task.id).unwrap(),
        store.display_session(&task.id).unwrap(),
    ] {
        assert!(row.codex_settings.is_none() && row.cloud.is_none());
        assert_eq!(row.remote_device.as_ref().unwrap().name, "Unreadable device");
        assert!(row.resume_id.is_none() && row.reasoning_effort.is_none());
        assert!(row.worktree_path.is_none() && row.worktree_branch.is_none());
        assert!(row.task_description.is_empty());
        for field in ["remoteDevice", "worktreePath", "cloud", "reasoningEffort", "resumeId", "worktreeBranch", "taskDescription", "codexSettings"] {
            assert!(row.unreadable_fields.contains(&field), "missing marker for {field}");
        }
    }
    assert!(store.db.query_row("SELECT codex_settings=X'FF' AND cloud=X'FF' AND worktree_branch=X'FF' FROM sessions WHERE id=?1",
        [&task.id], |r| r.get::<_, bool>(0)).unwrap());
}

#[test]
fn unreadable_link_and_search_fields_leave_other_results_available() {
    let (store, task) = empty_session();
    let other = store
        .create_session(&task.project_id, "codex", "default", "auto")
        .unwrap();
    store.db.execute("INSERT INTO task_links(session_id,kind,number,url,title,state) VALUES
        (?1,'issue',1,'url',X'FF',CAST(X'FF' AS TEXT)),(?1,'pull',2,X'FF','Bad URL','open'),(?2,'pull',3,'url','Sibling','open')",
        params![task.id, other.id]).unwrap();
    let listed = store.sessions().unwrap();
    for row in [
        listed.iter().find(|s| s.id == task.id).unwrap(),
        &store.display_session(&task.id).unwrap(),
    ] {
        let issue = row.issue.as_ref().unwrap();
        assert_eq!(issue.number, 1);
        assert_eq!((issue.title.as_str(), issue.state.as_str()), ("Unavailable", "unavailable"));
        assert_eq!(row.pull_request.as_ref().unwrap().url, "", "an unreadable URL keeps its link, labelled");
        assert!(row.unreadable_fields.contains(&"issue") && row.unreadable_fields.contains(&"pullRequest"));
    }
    assert!(listed.iter().find(|s| s.id == other.id).unwrap().unreadable_fields.is_empty());
    assert_eq!(
        store
            .project_links(&task.project_id)
            .unwrap()
            .iter()
            .map(|(_, _repo, l)| l.number)
            .collect::<Vec<_>>(),
        [1, 2, 3]
    );
    store
        .db
        .execute("UPDATE sessions SET title=X'FF' WHERE id=?1", [&task.id])
        .unwrap();
    store.db.execute("INSERT INTO messages(session_id,role,content,created_at) VALUES(?1,'user',CAST(X'6E6565646C65FF' AS TEXT),1)", [&task.id]).unwrap();
    store
        .message(&other.id, "assistant", "needle in another task")
        .unwrap();
    let found = store.search_tasks(&task.project_id, "needle", 10).unwrap();
    assert_eq!(found.len(), 2);
    let damaged = found.iter().find(|s| s["taskId"] == task.id).unwrap();
    assert_eq!(damaged["title"], "Unavailable");
    assert!(damaged["excerpt"].is_null());
    assert_eq!(damaged["unreadableFields"], serde_json::json!(["title", "excerpt"]));
    let healthy = found.iter().find(|s| s["taskId"] == other.id).unwrap();
    assert_eq!(healthy["excerpt"], "needle in another task");
}

#[test]
fn unreadable_identifiers_do_not_hide_healthy_list_entries() {
    let (store, task) = empty_session();
    store
        .db
        .execute(
            "INSERT INTO projects(id,name,path) VALUES('bad','Bad path',X'FF')",
            [],
        )
        .unwrap();
    let projects = store.listed_projects().unwrap();
    assert_eq!(projects.len(), 2);
    let damaged = projects.iter().find(|p| p.project.id == "bad").unwrap();
    assert_eq!(damaged.project.name, "Bad path");
    assert_eq!(damaged.unreadable_fields, ["path"]);
    store.db.execute("INSERT INTO sessions(id,project_id,title,provider,model,mode,status,created_at,updated_at,worktree_path,
        resume_at_reset,limited_until) VALUES(X'FE',?1,'Unknown provider',X'FF','model','ask','idle',1,1,X'FF',1,1)", [&task.project_id]).unwrap();
    store.db.execute("UPDATE sessions SET worktree_path='/healthy',resume_at_reset=1,limited_until=1 WHERE id=?1", [&task.id]).unwrap();
    store.db.execute("INSERT INTO messages(session_id,role,content,created_at) VALUES(X'FE','user','bad provider',1),(?1,'user','healthy provider',1)", [&task.id]).unwrap();
    store.db.execute("INSERT INTO task_usage_links(session_id,harness_id,created_at) VALUES(?1,CAST(X'FF' AS TEXT),1),(?1,'healthy',1)", [&task.id]).unwrap();
    store.db.execute("INSERT INTO remote_cursors(device,session,epoch,seq) VALUES('bad','task',X'FF',1),('host','task','epoch',2)", []).unwrap();
    let tasks = store.sessions().unwrap();
    assert_eq!(tasks.len(), 2);
    assert!(tasks.iter().any(|s| s.title == "Unknown provider" && s.unreadable_fields.contains(&"id")));
    assert!(store.project_worktrees(&task.project_id).is_err());
    assert_eq!(store.due_limit_resumes(2).unwrap(), [task.id.as_str()]);
    let mut activity = store.prompt_activity(0).unwrap();
    activity.sort();
    assert_eq!(activity, [(0, task.provider.clone(), 1), (0, "unavailable".into(), 1)], "no prompt is left out");
    assert!(store.usage_links(&task.id).unwrap_err().contains("unreadable"), "never an undercount");
    assert!(store.remote_cursors().unwrap_err().contains("unreadable"), "never a partial cursor set");
}

#[test]
fn unreadable_tool_candidate_still_advances_the_page_cursor() {
    let (store, task) = empty_session();
    let first = store
        .insert_message(&task.id, "tool", "screenshot")
        .unwrap();
    let damaged = store.insert_message(&task.id, "tool", "damaged").unwrap();
    store
        .db
        .execute(
            "UPDATE messages SET content=?1 WHERE id=?2",
            params![b"\xffscreenshot".as_slice(), damaged],
        )
        .unwrap();
    let page = store
        .tool_records_containing(&task.id, "screenshot", None, 1)
        .unwrap();
    assert_eq!(page, [(damaged, String::new())]);
    assert_eq!(
        store
            .tool_records_containing(&task.id, "screenshot", Some(page[0].0), 1)
            .unwrap(),
        [(first, "screenshot".into())]
    );
}

#[test]
fn unreadable_model_fields_leave_other_selections_in_the_export() {
    let (store, task) = empty_session();
    let first = store.insert_message(&task.id, "user", "One").unwrap();
    let second = store.insert_message(&task.id, "user", "Two").unwrap();
    store
        .record_requested_model(first, "codex", "first", None)
        .unwrap();
    store
        .record_requested_model(second, "codex", "healthy", None)
        .unwrap();
    store.db.execute("UPDATE task_model_runs SET requested_model=X'FE',requested_effort=X'FF',reported_model=CAST(X'FF' AS TEXT) WHERE turn_message_id=?1", [first]).unwrap();
    let mut output = String::new();
    store
        .append_model_export(&task.id, &mut output, 4096)
        .unwrap();
    assert_eq!(
        output.lines().filter(|line| line.starts_with("- ")).count(),
        2
    );
    assert!(output.contains("unavailable") && output.contains("healthy"));
}

#[test]
fn a_database_error_after_readable_rows_still_fails_the_list() {
    let (store, _) = empty_session();
    store.db.execute_batch("CREATE TEMP VIEW projects(id) AS SELECT 'first' UNION ALL SELECT json_extract('damaged','$')").unwrap();
    assert!(store.project_ids().unwrap_err().contains("malformed JSON"));
}

#[test]
fn startup_draft_registry_keeps_projects_with_unreadable_paths_and_refuses_unreadable_ids() {
    let path = std::env::temp_dir().join(format!("pandacode-draft-registry-{}.db", id()));
    let store = Store::open(&path).unwrap();
    store.db.execute("INSERT INTO projects(id,name,path) VALUES('keep','Readable',X'FF'),('gone','Removed','gone')", []).unwrap();
    store.remove_project("gone").unwrap();
    drop(store);
    let store = Store::open(&path).unwrap();
    let wire = serde_json::to_value(store.listed_projects().unwrap()).unwrap();
    assert_eq!(wire[0]["id"], "keep");
    assert_eq!(wire[0]["unreadableFields"], serde_json::json!(["path"]));
    let ids = store.project_ids().unwrap();
    assert_eq!(ids, ["keep"]);
    store.db.execute("INSERT INTO projects(id,name,path) VALUES(X'FE','Bad ID','other')", []).unwrap();
    assert!(store.project_ids().is_err(), "unreadable identities prevent draft pruning");
    assert_eq!(store.listed_projects().unwrap().len(), 2);
    store.db.execute("INSERT INTO sessions(id,project_id,title,provider,model,mode,status,created_at,updated_at)
                      VALUES(CAST('saved-thread' AS BLOB),'keep','Title','codex','default','ask','idle',1,1)", []).unwrap();
    assert!(store.missing_sessions(&["saved-thread".into(), "gone-thread".into()]).is_err(),
            "a changed storage class must not prune a thread's saved draft");
    store.db.execute("INSERT INTO sessions(id,project_id,title,provider,model,mode,status,created_at,updated_at)
                      VALUES('local','keep','Title','codex','default','ask','idle',1,1)", []).unwrap();
    let reader = Store::open_read_only(&path).unwrap();
    assert!(reader.listed_subagent_rows("local").unwrap().is_empty());
    drop(reader);
    drop(store);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn unreadable_route_keeps_an_active_task_running_in_both_sidebar_reads() {
    let (store, task) = empty_session();
    store.status(&task.id, "running").unwrap();
    for route in ["X'FF'", "CAST(X'FF' AS TEXT)"] {
        store.db.execute(&format!("UPDATE sessions SET remote_device={route}, created_at=X'FE',last_response_at=X'FD' WHERE id=?1"), [&task.id]).unwrap();
        assert!(store.local_recovery_status(&task.id).is_err());
        let listing = crate::reconcile_listed(&store, &Default::default(), store.sessions().unwrap());
        for row in [listing[0].clone(), crate::reconcile_inactive_task(&store, &Default::default(), store.display_session(&task.id).unwrap())] {
            assert_eq!(row.status, "running");
            assert_eq!(row.title, task.title);
            for name in ["createdAt", "lastResponseAt", "remoteDevice"] { assert!(row.unreadable_fields.contains(&name)); }
            assert!(!row.unreadable_fields.contains(&"lastPromptAt"));
        }
        assert!(store.session(&task.id).is_err());
        assert_eq!(store.display_session(&task.id).unwrap().status, "running");
    }
}

#[test]
fn unknown_permission_mode_remains_visible_and_cannot_authorize_work() {
    let (store, task) = empty_session();
    store.db.execute("UPDATE sessions SET mode='unknown' WHERE id=?1", [&task.id]).unwrap();
    let shown = store.sessions().unwrap().pop().unwrap();
    assert_eq!(shown.id, task.id);
    assert_eq!(shown.unreadable_fields, ["mode"]);
    assert!(store.session(&task.id).is_err());
}

#[test]
fn unreadable_device_on_idle_parent_preserves_running_child_and_goal() {
    let path = std::env::temp_dir().join(format!("pandacode-unknown-child-route-{}.db", id()));
    let store = Store::open(&path).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap();
    let task = store.create_session(&project.id, "codex", "default", "ask").unwrap();
    let goal = r#"{"status":"active"}"#;
    let child = CHILD.replace("completed", "running");
    store.db.execute("UPDATE sessions SET remote_device=X'FF',goal_state=?2 WHERE id=?1", params![task.id, goal]).unwrap();
    store.save_subagent_rows(&task.id, &[("healthy", &child, 2)]).unwrap();
    drop(store);
    let store = Store::open(&path).unwrap();
    assert_eq!(store.subagent(&task.id, "healthy").unwrap().unwrap().status, "running");
    let saved: String = store.db.query_row("SELECT goal_state FROM sessions WHERE id=?1", [&task.id], |r| r.get(0)).unwrap();
    assert_eq!(saved, goal);
    drop(store);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn deploy_checkout_uses_only_a_readable_local_route() {
    let (store, task) = empty_session();
    assert_eq!(store.task_checkout(&task.id).unwrap(), std::env::temp_dir().canonicalize().unwrap());
    for set in ["worktree_path=X'FF'", "worktree_path=CAST(X'FF' AS TEXT)", "worktree_path=NULL,remote_device=X'FF'", "remote_device='other'"] {
        store.db.execute(&format!("UPDATE sessions SET {set} WHERE id=?1"), [&task.id]).unwrap();
        assert!(store.task_checkout(&task.id).is_err(), "{set}");
    }
}

#[test]
fn unreadable_draft_flag_is_visible_on_the_row_and_refused_by_operational_reads() {
    let (store, task) = empty_session();
    store.db.execute_batch("PRAGMA ignore_check_constraints=ON;").unwrap();
    store.db.execute("UPDATE sessions SET draft=X'FF', pinned=2 WHERE id=?1", [&task.id]).unwrap();
    let rows = store.sessions().unwrap();
    assert_eq!(rows[0].id, task.id);
    assert_eq!(rows[0].unreadable_fields, ["pinned", "draft"]);
    assert!(store.session(&task.id).is_err());
    assert!(!store.is_empty_draft(&task.id).unwrap());
}

#[test]
fn child_settlement_failure_rolls_back_both_writes_for_a_confirmed_local_task() {
    let (store, task) = empty_session();
    store.status(&task.id, "running").unwrap();
    store.save_subagent_rows(&task.id, &[("healthy", &CHILD.replace("completed", "running"), 2)]).unwrap();
    store.db.execute_batch("CREATE TRIGGER reject_settlement BEFORE UPDATE ON subagents BEGIN SELECT RAISE(ABORT,'cannot settle child'); END;").unwrap();
    assert_eq!(crate::reconcile_listed(&store, &Default::default(), store.sessions().unwrap())[0].status, "interrupted");
    assert_eq!(store.session(&task.id).unwrap().status, "running");
    assert_eq!(store.subagent(&task.id, "healthy").unwrap().unwrap().status, "running");
}

#[test]
fn empty_draft_cleanup_keeps_unknown_routes_and_mistyped_history_keys() {
    let (store, task) = empty_session();
    store.mark_draft(&task.id).unwrap();
    store.db.execute("UPDATE sessions SET remote_device=X'FF' WHERE id=?1", [&task.id]).unwrap();
    assert!(!store.is_empty_draft(&task.id).unwrap());
    assert_eq!(store.discard_empty_drafts().unwrap(), 0);
    store.db.execute("UPDATE sessions SET remote_device=NULL WHERE id=?1", [&task.id]).unwrap();
    store.db.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
    store.db.execute("INSERT INTO messages(session_id,role,content,created_at) VALUES(CAST(?1 AS BLOB),'assistant','saved',1)", [&task.id]).unwrap();
    assert!(!store.is_empty_draft(&task.id).unwrap());
    assert_eq!(store.discard_empty_drafts().unwrap(), 0);
}

#[test]
fn unreadable_cloud_or_team_state_cannot_interrupt_an_active_task() {
    let (store, task) = empty_session();
    store.status(&task.id, "running").unwrap();
    for (sql, value) in [
        ("UPDATE sessions SET cloud=?2 WHERE id=?1", r#"{"provider":5}"#),
        ("INSERT INTO architect_teams(session_id,content) VALUES(?1,?2)", "{}"),
    ] {
        store.db.execute(sql, params![task.id, value]).unwrap();
        assert!(store.local_recovery_status(&task.id).is_err());
        assert_eq!(crate::reconcile_listed(&store, &Default::default(), store.sessions().unwrap())[0].status, "running");
        store.db.execute("UPDATE sessions SET cloud=NULL WHERE id=?1", [&task.id]).unwrap();
    }
}

#[test]
fn a_completed_team_prefix_does_not_authorize_project_deletion() {
    let (store, task) = empty_session();
    for bytes in [b"{\"status\":\"completed\"}\0tail".as_slice(), b"{\"status\":\"completed\",\"title\":\"\xFF\"}", b"{\"status\":\"unknown\"}"] {
        store.db.execute("INSERT OR REPLACE INTO architect_teams(session_id,content) VALUES(?1,CAST(?2 AS TEXT))",
            params![task.id, bytes]).unwrap();
        assert!(crate::remove_project_with_team_check(&store, &task.project_id).is_err());
        assert!(store.project(&task.project_id).is_ok());
        let saved: Vec<u8> = store.db.query_row("SELECT CAST(content AS BLOB) FROM architect_teams WHERE session_id=?1", [&task.id], |r| r.get(0)).unwrap();
        assert_eq!(saved, bytes);
    }
}
