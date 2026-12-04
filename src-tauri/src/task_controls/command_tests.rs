use super::*;
use std::path::Path;

fn state() -> AppState {
    AppState {
        store: Arc::new(Mutex::new(Store::open(Path::new(":memory:")).unwrap())),
        agents: Arc::new(Mutex::new(HashMap::new())),
        terminals: Arc::new(Mutex::new(HashMap::new())),
        shutdown: AtomicU8::new(0),
    }
}
/// A team with one worker session in full access under an "ask" lead.
fn worker_state() -> (AppState, String, String) {
    let state = state();
    let (lead, worker) = {
        let store = state.store.lock().unwrap();
        let project = store.add_project(&std::env::temp_dir()).unwrap();
        let lead = store.create_session(&project.id, "codex", "default", "ask").unwrap();
        let worker = store.create_session(&project.id, "codex", "default", "full").unwrap();
        store.resume(&worker.id, &uuid::Uuid::new_v4().to_string()).unwrap();
        store.db.execute("INSERT INTO architect_workers(parent_session_id,worker_id,session_id) VALUES(?1,'w1',?2)", rusqlite::params![lead.id, worker.id]).unwrap();
        (lead.id, worker.id)
    };
    (state, lead, worker)
}

#[test]
fn the_task_lease_both_fork_and_console_take_first_refuses_a_worker() {
    let (state, _lead, worker) = worker_state();
    let error = TaskLease::acquire(&state, &worker).err().unwrap();
    assert!(error.contains("managed by its architect"), "{error}");
}

#[test]
fn a_worker_session_gets_no_console() {
    let (state, _lead, worker) = worker_state();
    let error = console_task(&state, &worker).err().unwrap();
    assert!(error.contains("managed by its architect"), "{error}");
    // Checked again right before the console starts.
    let store = state.store.lock().unwrap();
    let session = store.session(&worker).unwrap();
    let error = verify_console_task(&store, &session).err().unwrap();
    assert!(error.contains("managed by its architect"), "{error}");
}

#[tokio::test]
async fn a_worker_session_cannot_be_forked_into_a_users_task() {
    let (state, _lead, worker) = worker_state();
    let error = fork_codex(&state, worker.clone(), None).await.err().unwrap();
    assert!(error.contains("managed by its architect"), "{error}");
    let tasks: i64 = state.store.lock().unwrap().db.query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0)).unwrap();
    assert_eq!(tasks, 2, "no new task was created");
}

#[test]
fn console_uses_refreshed_goal_and_rejects_changes_to_its_native_session() {
    let store = Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap();
    let task = store
        .create_session(&project.id, "codex", "default", "ask")
        .unwrap();
    let remote = uuid::Uuid::new_v4().to_string();
    store.resume(&task.id, &remote).unwrap();
    let expected = store.session(&task.id).unwrap();
    let mut goal = GoalState {
        thread_id: remote,
        objective: "Finish work".into(),
        status: "paused".into(),
        token_budget: None,
        tokens_used: 1,
        time_used_seconds: 1,
        created_at: 1,
        updated_at: 2,
    };
    store.record_goal(&task.id, Some(&goal)).unwrap();
    assert!(
        ensure_console_goal_inactive(store.session(&task.id).unwrap().goal_state.as_ref())
            .is_ok()
    );
    goal.status = "active".into();
    verify_console_task(&store, &expected).unwrap();
    store.record_goal(&task.id, Some(&goal)).unwrap();
    assert!(
        ensure_console_goal_inactive(store.session(&task.id).unwrap().goal_state.as_ref())
            .is_err()
    );
    store.record_goal(&task.id, None).unwrap();
    assert!(
        ensure_console_goal_inactive(store.session(&task.id).unwrap().goal_state.as_ref())
            .is_ok()
    );
    store
        .resume(&task.id, &uuid::Uuid::new_v4().to_string())
        .unwrap();
    assert!(verify_console_task(&store, &expected).is_err());
}
#[test]
fn independent_preference_changes_preserve_other_settings() {
    let saved = json!({"serviceTier":"fast","personality":"friendly"});
    let plan = json!({"collaborationMode":{"mode":"plan","settings":{"model":"actual-model"}}});
    let updated = merge_preference(Some(saved), &plan).unwrap();
    assert_eq!(updated["serviceTier"], "fast");
    assert_eq!(updated["personality"], "friendly");
    let updated = merge_preference(Some(updated), &json!({"serviceTier":null})).unwrap();
    assert_eq!(updated["collaborationMode"]["mode"], "plan");
    assert!(updated["serviceTier"].is_null());
    assert!(merge_preference(None, &json!({"approvalPolicy":"never"})).is_err());
}
#[test]
fn speed_preferences_parse_and_claude_accepts_only_fast() {
    let parse = |value: Value| serde_json::from_value::<TaskPreference>(value);
    assert!(matches!(parse(json!({"action":"speed","tier":"ultrafast"})), Ok(TaskPreference::Speed { tier: Some(tier) }) if tier == "ultrafast"));
    assert!(matches!(parse(json!({"action":"speed","tier":null})), Ok(TaskPreference::Speed { tier: None })));
    assert!(parse(json!({"action":"speed","tier":"fast","extra":1})).is_err());
    assert_eq!(claude_tier(TaskPreference::Fast { enabled: true }).unwrap().as_deref(), Some("fast"));
    assert_eq!(claude_tier(TaskPreference::Fast { enabled: false }).unwrap(), None);
    assert_eq!(claude_tier(TaskPreference::Speed { tier: Some("fast".into()) }).unwrap().as_deref(), Some("fast"));
    assert_eq!(claude_tier(TaskPreference::Speed { tier: None }).unwrap(), None);
    assert!(claude_tier(TaskPreference::Speed { tier: Some("priority".into()) }).is_err());
    assert!(claude_tier(TaskPreference::Plan { enabled: true }).is_err());
}
#[tokio::test]
async fn claude_fast_mode_preference_discards_warm_agent_only_on_valid_change() {
    let state = state();
    let sid = {
        let store = state.store.lock().unwrap();
        let project = store.add_project(&std::env::temp_dir()).unwrap();
        store.create_session(&project.id, "claude", "claude-opus-5-5", "ask").unwrap().id
    };
    providers::warm_launched(&sid);
    let before = providers::warm_epoch(&sid);
    assert_ne!(before, 0);
    // Invalid preferences fail without invalidating the existing warm spare or epoch.
    assert!(save_claude_preference(&state, &sid, TaskPreference::Speed { tier: Some("priority".into()) }).is_err());
    assert!(save_claude_preference(&state, &sid, TaskPreference::Plan { enabled: true }).is_err());
    assert_eq!(providers::warm_epoch(&sid), before);
    // Enabling fast mode mid-turn persists the tier, retires any stale spare, and advances the
    // epoch without zeroing it so the post-turn spare still spawns with fast mode enabled.
    #[cfg(unix)]
    let _serial = providers::spare_pool_test_lock().lock().await;
    #[cfg(unix)]
    let stale_pid = providers::insert_spare_in_cwd_for_test(&sid, std::env::temp_dir(), false);
    let before_enable = providers::warm_epoch(&sid);
    let enabled = save_claude_preference(&state, &sid, TaskPreference::Fast { enabled: true }).unwrap();
    assert_eq!(enabled.codex_settings.as_ref().map(|v| &v["serviceTier"]), Some(&json!("fast")));
    let after_enable = providers::warm_epoch(&sid);
    assert_ne!(after_enable, 0, "mid-turn /fast must not zero the running turn's warm epoch");
    assert!(after_enable > before_enable, "epoch must advance to invalidate prior spares");
    #[cfg(unix)]
    {
        assert!(!providers::has_spare_for_test(&sid));
        providers::await_exit(&sid).await.unwrap();
        assert!(providers::process_gone_for_test(stale_pid));
    }
    // Disabling fast mode persists null and advances the epoch again without zeroing it.
    let disabled = save_claude_preference(&state, &sid, TaskPreference::Fast { enabled: false }).unwrap();
    assert_eq!(disabled.codex_settings.as_ref().map(|v| &v["serviceTier"]), Some(&Value::Null));
    let after_disable = providers::warm_epoch(&sid);
    assert_ne!(after_disable, 0);
    assert!(after_disable > after_enable);
    // Rejects if the session's harness changed away from Claude before locking.
    state
        .store
        .lock()
        .unwrap()
        .configure(&sid, "codex", "default", None)
        .unwrap();
    assert!(save_claude_preference(&state, &sid, TaskPreference::Fast { enabled: true }).is_err());
}
#[test]
fn imported_task_lookup_includes_history_outside_the_sidebar_limit() {
    let store = Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap();
    let task = store
        .create_session(&project.id, "codex", "default", "ask")
        .unwrap();
    store.db.execute("UPDATE sessions SET resume_id='remote-existing',created_at=0,updated_at=0,archived=1 WHERE id=?1",[&task.id]).unwrap();
    for _ in 0..501 {
        store
            .create_session(&project.id, "codex", "default", "ask")
            .unwrap();
    }
    assert!(!store
        .sessions()
        .unwrap()
        .iter()
        .any(|entry| entry.id == task.id));
    assert_eq!(
        existing_codex_task(&store, "remote-existing").unwrap(),
        Some(task.id)
    );
}
#[tokio::test]
async fn preference_serialization_is_per_task_and_releases_on_cancellation() {
    let sid = uuid::Uuid::new_v4().to_string();
    let first = preference_gate(&sid).unwrap();
    let same = preference_gate(&sid).unwrap();
    let other = preference_gate("other-task").unwrap();
    assert!(Arc::ptr_eq(&first, &same));
    let held = first.lock().await;
    assert!(same.try_lock().is_err());
    assert!(other.try_lock().is_ok());
    drop(held);
    assert!(same.try_lock().is_ok());
}
#[test]
fn task_lease_preserves_other_owners_and_rejects_shutdown() {
    let state = state();
    let lease = TaskLease::acquire(&state, "one").unwrap();
    assert!(TaskLease::acquire(&state, "one").is_err());
    let (tx, _rx) = unbounded_channel();
    let replacement = RunningAgent::new(tx, Arc::new(AtomicBool::new(false)));
    let replacement_id = replacement.run_id.clone();
    state
        .agents
        .lock()
        .unwrap()
        .insert("one".into(), replacement);
    drop(lease);
    assert_eq!(state.agents.lock().unwrap()["one"].run_id, replacement_id);
    state.shutdown.store(1, Ordering::SeqCst);
    assert!(TaskLease::acquire(&state, "two").is_err());
    assert!(!state.agents.lock().unwrap().contains_key("two"));
}

#[tokio::test]
async fn console_task_refuses_reserved_checkout_without_inserting_agent_lease() {
    let checkout = crate::checkout_busy::test_support::Checkout::new();
    let state = state();
    let (sid, nested_sid) = {
        let store = state.store.lock().unwrap();
        let project = store.add_project(&checkout.pkg_a).unwrap();
        let nested_project = store.add_project(&checkout.nested).unwrap();
        let main_task = store.create_session(&project.id, "codex", "default", "ask").unwrap();
        let nested_task = store.create_session(&nested_project.id, "codex", "default", "ask").unwrap();
        (main_task.id, nested_task.id)
    };
    let reservation = crate::checkout_busy::reserve_idle_checkouts(
        &state,
        vec![checkout.pkg_b.clone()],
        "busy",
    )
    .await
    .unwrap();

    let error = console_task(&state, &sid).err().unwrap();
    assert_eq!(error, CHECKOUT_RESERVED);
    assert!(
        state.agents.lock().unwrap().is_empty(),
        "refusing a reserved checkout must leave state.agents untouched"
    );

    let (nested_lease, _, _) = console_task(&state, &nested_sid).unwrap();
    assert!(state.agents.lock().unwrap().contains_key(&nested_sid));
    drop(nested_lease);
    assert!(state.agents.lock().unwrap().is_empty());

    drop(reservation);
    let (lease, _, _) = console_task(&state, &sid).unwrap();
    assert!(state.agents.lock().unwrap().contains_key(&sid));
    drop(lease);
    assert!(state.agents.lock().unwrap().is_empty());

    // A Turn check only reads its checkout, so it never refuses the console.
    let check = crate::checkout_busy::prepare_checkout_for_checks(&state, "checks", &checkout.pkg_b)
        .await
        .unwrap();
    let (lease, _, _) = console_task(&state, &sid).unwrap();
    drop(lease);
    drop(check);

    let source = include_str!("../task_controls.rs").replace("\r\n", "\n");
    let body = &source[source.find("fn console_task(").unwrap()..];
    let body = &body[..body.find("\n}\n").unwrap()];
    assert!(
        body.find("operation_reserved(").unwrap() < body.find("TaskLease::insert(").unwrap(),
        "console_task must check operation_reserved before inserting into state.agents"
    );
}
