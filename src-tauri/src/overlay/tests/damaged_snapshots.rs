//! Damaged team snapshots in the launcher listing and thread status.
use super::*;

#[test]
fn unreadable_worker_label_uses_its_session_title_and_keeps_other_live_tasks() {
    let (store, project) = fixture();
    let parent = task(&store, &project);
    let worker = task(&store, &project);
    let other = task(&store, &project);
    team(&store, &parent.id, &worker.id, "running");
    let snapshot = r#"{"status":"running","workers":[{"id":"worker-1","name":"\ud800"}]}"#;
    store.db.execute("UPDATE architect_teams SET content=?1 WHERE session_id=?2", [snapshot, &parent.id]).unwrap();
    let live = [(worker.id.clone(), LiveTask::default()), (other.id.clone(), LiveTask::default())].into();
    let rows = summaries(&store, &live).unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows.iter().find(|r| r.id == worker.id).unwrap().title, worker.title);
    assert_eq!(rows.iter().find(|r| r.id == other.id).unwrap().title, other.title);
    assert_eq!(rows.iter().find(|r| r.id == parent.id).unwrap().status, "coordinating");
    assert_eq!(store.db.query_row("SELECT content FROM architect_teams WHERE session_id=?1", [&parent.id], |r| r.get::<_, String>(0)).unwrap(), snapshot);
}

#[test]
fn unreadable_coordinating_parent_id_keeps_its_live_worker() {
    let (store, project) = fixture();
    let parent = task(&store, &project);
    let worker = task(&store, &project);
    team(&store, &parent.id, &worker.id, "running");
    store.db.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
    for table_and_column in [("sessions", "id"), ("architect_teams", "session_id"), ("architect_workers", "parent_session_id")] {
        let (table, column) = table_and_column;
        store.db.execute(&format!("UPDATE {table} SET {column}=X'FF' WHERE {column}=?1"), [&parent.id]).unwrap();
    }
    store.db.execute_batch("PRAGMA foreign_keys=ON").unwrap();
    let rows = summaries(&store, &[(worker.id.clone(), LiveTask::default())].into()).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, worker.id);
    assert_eq!(rows[0].kind, "worker");
    assert!(rows[0].parent_session_id.is_none());
}

/// One damaged team snapshot must not fail the launcher listing or a thread read:
/// its team reads as inactive while a valid team beside it is unchanged.
#[test]
fn damaged_team_snapshots_never_fail_the_listing_or_thread_status() {
    let (store, project) = fixture();
    let parent = task(&store, &project);
    let worker = task(&store, &project);
    team(&store, &parent.id, &worker.id, "running");
    let mut damaged = Vec::new();
    for content in [
        rusqlite::types::Value::Text("{\"status\":\"running\",\"workers\":[".into()),
        rusqlite::types::Value::Blob(vec![0xde, 0xad, 0xbe, 0xef, 0x00]),
    ] {
        let lead = task(&store, &project);
        let member = task(&store, &project);
        store.db.execute("INSERT INTO architect_teams(session_id,content) VALUES(?1,?2)", rusqlite::params![lead.id, content]).unwrap();
        store.db.execute("INSERT INTO architect_workers(parent_session_id,worker_id,session_id) VALUES(?1,'worker-1',?2)", [&lead.id, &member.id]).unwrap();
        damaged.push((lead, member));
    }
    // A valid snapshot whose roster holds non-object entries beside the real worker.
    let odd_lead = task(&store, &project);
    let odd_member = task(&store, &project);
    let odd = serde_json::json!({"status":"running","workers":["not an object",7,null,[1],{"id":"worker-1","name":"Odd roster worker"}]}).to_string();
    store.db.execute("INSERT INTO architect_teams(session_id,content) VALUES(?1,?2)", [&odd_lead.id, &odd]).unwrap();
    store.db.execute("INSERT INTO architect_workers(parent_session_id,worker_id,session_id) VALUES(?1,'worker-1',?2)", [&odd_lead.id, &odd_member.id]).unwrap();
    let mut active = std::collections::HashMap::from([(worker.id.clone(), LiveTask::default())]);
    for (_, member) in &damaged {
        active.insert(member.id.clone(), LiveTask::default());
    }
    active.insert(odd_member.id.clone(), LiveTask::default());
    let rows = summaries(&store, &active).unwrap();
    assert_eq!(rows.len(), 6, "both valid architects plus every live worker");
    assert_eq!(rows.iter().find(|row| row.id == odd_lead.id).unwrap().status, "coordinating");
    assert_eq!(rows.iter().find(|row| row.id == odd_member.id).unwrap().title, "Odd roster worker", "non-object workers are skipped");
    assert_eq!(rows.iter().find(|row| row.id == parent.id).unwrap().status, "coordinating");
    assert_eq!(rows.iter().find(|row| row.id == worker.id).unwrap().title, "Review accessibility");
    for (lead, member) in &damaged {
        assert!(rows.iter().all(|row| row.id != lead.id), "a damaged team is not coordinating");
        let row = rows.iter().find(|row| row.id == member.id).unwrap();
        assert_eq!(row.title, member.title, "a damaged team falls back to the session title");
    }

    let state = app_state(store);
    {
        let mut agents = state.agents.lock().unwrap();
        agents.insert(worker.id.clone(), running_agent());
        for (_, member) in &damaged {
            agents.insert(member.id.clone(), running_agent());
        }
    }
    assert_eq!(thread_snapshot(&state, &parent.id, None, None, None).unwrap().status, "coordinating");
    for (lead, _) in &damaged {
        let status = thread_snapshot(&state, &lead.id, None, None, None).unwrap().status;
        assert_ne!(status, "coordinating", "a damaged team never reads as coordinating");
    }
}
