//! Cloud agents (docs/cloud-agents.md): a task whose agent runs detached on a cloud
//! machine, through the ordinary provider pipeline with a remote transport.
pub(crate) mod bridge;
pub(crate) mod credentials;
pub(crate) mod resume;
pub(crate) mod setup;
pub(crate) mod sync;
pub(crate) mod tasks;
pub(crate) mod transport;

use crate::{storage::Store, Result};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::OnceLock;
use tauri::Emitter;

pub use bridge::handle as handle_cloud_bridge;

/// `sessions.cloud` (docs/cloud-agents.md → State).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct State {
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boat_account: Option<String>,
    /// `provider:native`, once created.
    pub machine: Option<String>,
    pub remote_dir: Option<String>,
    /// The commit the machine's checkout started from.
    pub base: Option<String>,
    pub stage: String,
    pub detail: Option<String>,
    /// The active (or last) run in `~/.pandacode/runs/`; None once it was finalized.
    pub run_id: Option<String>,
    pub offset: u64,
    pub inbox_lines: u64,
    /// The user message that started the active run; a re-attach replaces what came after.
    pub turn_message: i64,
    /// The first prompt, kept until the machine is ready so Retry can send it.
    pub pending_prompt: Option<String>,
}

impl State {
    pub(crate) fn native(&self) -> Option<&str> {
        self.machine.as_deref().and_then(crate::cloud::split).map(|(_, native)| native)
    }
    /// A run that was started and has not been finalized: its output may still need saving
    /// or its changes pulling (whatever the stage, e.g. `syncing` when PandaCode quit).
    pub(crate) fn active(&self) -> bool {
        self.run_id.is_some()
    }
}

/// The webview's `cloud` field: `{provider, label, machine, stage, detail}`.
pub(crate) fn view(json: &str) -> Option<Value> {
    let state: State = serde_json::from_str(json).ok()?;
    let label = crate::cloud::sandbox::AGENT_PROVIDERS.iter().find(|(id, _)| *id == state.provider).map_or(state.provider.as_str(), |(_, label)| label);
    Some(json!({"provider": state.provider, "label": label, "machine": state.machine, "stage": state.stage, "detail": state.detail}))
}

pub(crate) fn load(store: &Store, session_id: &str) -> Result<Option<State>> {
    let json: Option<Option<String>> = store.db.query_row("SELECT cloud FROM sessions WHERE id=?1", [session_id], |r| r.get(0)).optional().map_err(|e| e.to_string())?;
    Ok(json.flatten().and_then(|json| serde_json::from_str(&json).ok()))
}

pub(crate) fn save(store: &Store, session_id: &str, state: Option<&State>) -> Result<()> {
    let json = state.map(serde_json::to_string).transpose().map_err(|e| e.to_string())?;
    store.db.execute("UPDATE sessions SET cloud=?2 WHERE id=?1", rusqlite::params![session_id, json]).map_err(|e| e.to_string())?;
    Ok(())
}

/// Cloud tasks with a run that was started and not finalized.
pub(crate) fn active_runs(store: &Store) -> Result<Vec<String>> {
    let mut statement = store.db.prepare("SELECT id,cloud FROM sessions WHERE cloud IS NOT NULL").map_err(|e| e.to_string())?;
    let rows = statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(|e| e.to_string())?;
    Ok(rows.filter_map(std::result::Result::ok).filter(|(_, json)| serde_json::from_str::<State>(json).is_ok_and(|s| s.active())).map(|(id, _)| id).collect())
}

static APP: OnceLock<tauri::AppHandle> = OnceLock::new();

/// Called once at startup: the transport and background work reach the store through it.
pub(crate) fn init(app: &tauri::AppHandle) {
    let _ = APP.set(app.clone());
    resume::start(app.clone());
}

pub(crate) fn app() -> Option<&'static tauri::AppHandle> {
    APP.get()
}

/// Changes a cloud task's state under the store lock, then tells the window.
pub(crate) fn update(app: &tauri::AppHandle, session_id: &str, change: impl FnOnce(&mut State)) -> Result<State> {
    use tauri::Manager;
    let state = {
        let app_state = app.state::<crate::AppState>();
        let store = app_state.store.lock().map_err(|e| e.to_string())?;
        let mut state = load(&store, session_id)?.ok_or("This task does not run on a cloud machine.")?;
        let before = state.clone();
        change(&mut state);
        if state == before {
            return Ok(state);
        }
        save(&store, session_id, Some(&state))?;
        if (&state.stage, &state.detail) == (&before.stage, &before.detail) {
            return Ok(state);
        }
        state
    };
    let _ = app.emit("cloud-agent://progress", json!({"sessionId": session_id, "stage": state.stage, "detail": state.detail}));
    let _ = app.emit("sessions-changed", ());
    Ok(state)
}

/// Sets the stage and detail shown on the task.
pub(crate) fn stage(app: &tauri::AppHandle, session_id: &str, stage: &str, detail: Option<&str>) {
    let result = update(app, session_id, |state| {
        state.stage = stage.into();
        state.detail = detail.map(str::to_owned);
    });
    if let Err(error) = result {
        eprintln!("Cloud agents: could not save a task's progress: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boat_task_api_round_trips_without_changing_the_cloud_view() {
        let api = "https://boat.example/api/v1";
        let state = State { provider: "boat".into(), api_url: Some(api.into()), boat_account: Some("id:u1|login:octocat".into()), stage: "ready".into(), ..State::default() };
        let mut wire = serde_json::to_value(&state).unwrap();
        assert_eq!(wire["apiUrl"], api);
        assert_eq!(wire["boatAccount"], "id:u1|login:octocat");
        assert_eq!(serde_json::from_value::<State>(wire.clone()).unwrap(), state);
        let visible = json!({"provider": "boat", "label": "boat", "machine": null, "stage": "ready", "detail": null});
        assert_eq!(view(&wire.to_string()), Some(visible.clone()));

        wire.as_object_mut().unwrap().remove("apiUrl");
        wire.as_object_mut().unwrap().remove("boatAccount");
        let legacy: State = serde_json::from_value(wire.clone()).unwrap();
        assert!(legacy.api_url.is_none() && legacy.boat_account.is_none());
        assert_eq!(serde_json::to_value(legacy).unwrap(), wire);
        assert_eq!(view(&wire.to_string()), Some(visible));
    }

    #[test]
    fn bridge_spec_api_round_trips_and_defaults_to_none() {
        let api = "https://boat.example/api/v1";
        let spec = bridge::Spec { provider: "boat".into(), api_url: Some(api.into()), boat_account: Some("id:u1|login:octocat".into()), ..bridge::Spec::default() };
        let mut wire = serde_json::to_value(spec).unwrap();
        assert_eq!(wire["apiUrl"], api);
        assert_eq!(wire["boatAccount"], "id:u1|login:octocat");
        assert_eq!(serde_json::from_value::<bridge::Spec>(wire.clone()).unwrap().api_url.as_deref(), Some(api));

        wire.as_object_mut().unwrap().remove("apiUrl");
        wire.as_object_mut().unwrap().remove("boatAccount");
        let legacy: bridge::Spec = serde_json::from_value(wire.clone()).unwrap();
        assert!(legacy.api_url.is_none() && legacy.boat_account.is_none());
        assert_eq!(serde_json::to_value(legacy).unwrap(), wire);
    }

    #[test]
    fn boat_task_rejects_a_replaced_or_unrecorded_endpoint() {
        use crate::cloud::{boat, sandbox};

        const CHILD_DIR: &str = "PANDACODE_TEST_BOAT_TASK_API_CHILD_DIR";
        if let Some(dir) = std::env::var_os(CHILD_DIR) {
            crate::secret_store::setup(std::path::Path::new(&dir));
            let connect = |api: &str, key: &str, account: Option<&str>| {
                crate::cloud::set_secret("boat_key", &json!({"v": 1, "key": key, "apiUrl": api, "account": account}).to_string()).unwrap();
            };
            let server_a = "https://boat-a.example/api/v1";
            let server_b = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            server_b.set_nonblocking(true).unwrap();
            let api_b = format!("https://{}/api/v1", server_b.local_addr().unwrap());
            let account = Some("id:u1|team:alpha|login:octocat");
            connect(server_a, "key-a", account);
            let binding = boat::connected_binding().unwrap();
            let task = State { provider: "boat".into(), api_url: Some(format!("{}/", binding.api_url)), boat_account: Some(binding.account), ..State::default() };
            let bound_api = task.api_url.as_deref();
            let bound_account = task.boat_account.as_deref();
            let sandbox = |api, account| sandbox::connected_for(&task.provider, api, account);

            connect(server_a, "key-rotated", account);
            assert!(sandbox(bound_api, bound_account).is_ok());
            assert!(sandbox(bound_api, Some("id:u1|login:octocat")).is_err());
            for other in ["id:u1|team:alpha|login:someone-else", "id:u2|team:alpha|login:octocat", "id:u1|team:beta|login:octocat"] {
                connect(server_a, "key-b", Some(other));
                assert!(sandbox(bound_api, bound_account).err().unwrap().contains("different boat account or server instance"));
            }
            connect(server_a, "key-legacy", None);
            assert!(boat::connected_binding().is_err());
            assert!(sandbox(bound_api, bound_account).is_err());
            connect(&api_b, "key-b", account);
            let error = sandbox(bound_api, bound_account).err().unwrap();
            assert!(error.contains(server_a) && error.contains(&api_b), "{error}");
            for (api, account) in [(None, bound_account), (bound_api, None)] {
                assert!(sandbox(api, account).err().unwrap().contains("legacy boat task"));
            }
            assert_eq!(server_b.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
            // A pre-upgrade user-only match proves neither a team nor a key binding.
            connect(server_a, "key-legacy", Some("id:u1|login:octocat"));
            assert!(boat::connected_binding().is_err());
            assert!(sandbox(Some(server_a), Some("id:u1|login:octocat")).is_err());

            let (proxy, seen) = crate::cloud::http::mock::serve(|request, _| match request.path.as_str() {
                "/api/v1/me" => (200, r#"{"user":{"id":"u1","login":"octocat"}}"#),
                "/v1/me" => (404, "{}"),
                "/api/v1/sandboxes?limit=1" => (200, r#"{"sandboxes":[]}"#),
                _ => panic!("unexpected Boat request: {}", request.path),
            });
            let proxy = format!("{proxy}/api/v1");
            // Persist the same endpoint under the HTTPS scheme required of saved connections.
            let saved_api = proxy.replacen("http://", "https://", 1);
            let key_a = "bk_live_alpha_ABCDEFGH";
            let key_b = "bk_live_beta_ZYXWVUTS";
            let login = |key: &str| {
                crate::cloud::http::block(boat::Boat::new(Some(proxy.clone()), key.into()).login()).unwrap().account
            };
            let account_a = login(key_a);
            let account_b = login(key_b);
            assert_ne!(account_a, account_b);
            assert_eq!(login(key_a), account_a);
            for (account, key) in [(&account_a, key_a), (&account_b, key_b)] {
                assert!(account.starts_with("id:u1|key:") && account.ends_with("|login:octocat"));
                assert!(key.as_bytes().windows(8).all(|fragment| !account.contains(std::str::from_utf8(fragment).unwrap())));
            }
            connect(&saved_api, key_a, Some(&account_a));
            let binding = boat::connected_binding().unwrap();
            let task = State { provider: "boat".into(), api_url: Some(binding.api_url), boat_account: Some(binding.account), ..State::default() };
            let task_sandbox = || sandbox::connected_for(&task.provider, task.api_url.as_deref(), task.boat_account.as_deref());
            assert!(task_sandbox().is_ok());
            connect(&saved_api, key_b, Some(&account_b));
            assert!(task_sandbox().err().unwrap().contains("different boat account or server instance"));
            connect(&saved_api, key_a, Some(&account_a));
            assert!(task_sandbox().is_ok());
            let seen = seen.lock().unwrap();
            assert_eq!(seen.len(), 9);
            assert!(seen.iter().all(|request| request.method == "GET"));
            return;
        }

        // The app data directory is initialized once, so isolate this test's saved connection.
        let dir = std::env::temp_dir().join(format!("pandacode-boat-task-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", concat!(module_path!(), "::boat_task_rejects_a_replaced_or_unrecorded_endpoint").trim_start_matches("pandacode_lib::")])
            .env(CHILD_DIR, &dir)
            .output()
            .unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        let output = String::from_utf8_lossy(&child.stdout);
        assert!(child.status.success() && output.contains("1 passed"), "{output}{}", String::from_utf8_lossy(&child.stderr));
    }

    #[test]
    fn version_27_adds_the_cloud_column_and_the_session_shows_it() {
        let path = std::env::temp_dir().join(format!("pandacode-cloud-{}.sqlite3", uuid::Uuid::new_v4()));
        {
            let store = Store::open(&path).unwrap();
            store.db.execute_batch("ALTER TABLE sessions DROP COLUMN cloud; PRAGMA user_version=26;").unwrap();
        }
        let store = Store::open(&path).unwrap();
        assert_eq!((crate::storage::SCHEMA_VERSION, store.db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0)).unwrap()), (crate::storage::SCHEMA_VERSION, crate::storage::SCHEMA_VERSION));
        let project = store.add_project(&std::env::temp_dir()).unwrap();
        let task = store.create_session(&project.id, "claude", "sonnet", "full").unwrap();
        assert_eq!(task.cloud, None);
        let state = State { provider: "e2b".into(), machine: Some("e2b:abc".into()), stage: "running".into(), run_id: Some("r".into()), ..State::default() };
        save(&store, &task.id, Some(&state)).unwrap();
        assert_eq!(load(&store, &task.id).unwrap(), Some(state.clone()));
        assert_eq!(state.native(), Some("abc"));
        assert_eq!(store.session(&task.id).unwrap().cloud, Some(json!({"provider": "e2b", "label": "E2B", "machine": "e2b:abc", "stage": "running", "detail": null})));
        assert_eq!(active_runs(&store).unwrap(), vec![task.id.clone()]);
        // Quitting while the changes come back keeps the run re-attachable.
        save(&store, &task.id, Some(&State { stage: "syncing".into(), ..state.clone() })).unwrap();
        assert_eq!(active_runs(&store).unwrap(), vec![task.id.clone()]);
        save(&store, &task.id, Some(&State { stage: "ready".into(), run_id: None, ..state })).unwrap();
        assert!(active_runs(&store).unwrap().is_empty());
        drop(store);
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }
}
