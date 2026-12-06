//! Shared fixtures for the `overlay` tests.
use super::*;

pub(super) fn fixture() -> (storage::Store, storage::Project) {
    let store = storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap();
    (store, project)
}

pub(super) fn task(store: &storage::Store, project: &storage::Project) -> storage::Session {
    store
        .create_session(&project.id, "codex", "default", "ask")
        .unwrap()
}

pub(super) fn team(store: &storage::Store, parent: &str, worker: &str, status: &str) {
    let content = serde_json::json!({"status":status,"workers":[{"id":"worker-1","sessionId":worker,"name":"Review accessibility","status":"running"}]}).to_string();
    store
        .db
        .execute(
            "INSERT INTO architect_teams(session_id,content) VALUES(?1,?2)",
            rusqlite::params![parent, content],
        )
        .unwrap();
    store.db.execute("INSERT INTO architect_workers(parent_session_id,worker_id,session_id) VALUES(?1,'worker-1',?2)",[parent,worker]).unwrap();
}

pub(super) fn app_state(store: storage::Store) -> AppState {
    AppState {
        store: std::sync::Arc::new(Mutex::new(store)),
        agents: std::sync::Arc::new(Mutex::new(Default::default())),
        terminals: std::sync::Arc::new(Mutex::new(Default::default())),
        shutdown: std::sync::atomic::AtomicU8::new(0),
    }
}

pub(super) fn running_agent() -> crate::RunningAgent {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    crate::RunningAgent::new(tx, std::sync::Arc::new(AtomicBool::new(false)))
}
