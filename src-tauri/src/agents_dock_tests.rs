use super::{
    changes_dock, read_preferences, shape_snapshot, AgentsDockPreferences, Candidate,
    DockStatus,
};

static PREFERENCE_TESTS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[test]
fn the_widget_starts_off_and_stays_as_chosen_afterwards() {
    let fresh = read_preferences(None);
    assert!(!fresh.enabled && !fresh.pinned && fresh.keep_on_screen);

    // Saved before it became opt-in: off once, keeping everything else.
    let older = read_preferences(Some(
        br#"{"enabled":true,"keepOnScreen":false,"pinned":true,"position":{"x":7,"y":9}}"#,
    ));
    assert!(!older.enabled && !older.pinned && !older.keep_on_screen);
    assert_eq!(older.position.map(|at| (at.x, at.y)), Some((7, 9)));

    // Turned on since then, including after a save and a reload.
    let chosen = AgentsDockPreferences {
        enabled: true,
        pinned: true,
        ..older
    };
    let saved = serde_json::to_vec(&chosen).unwrap();
    let reloaded = read_preferences(Some(&saved));
    assert!(reloaded.enabled && reloaded.pinned);

    assert!(!read_preferences(Some(b"not json")).enabled);
}

#[test]
fn only_state_changes_wake_the_dock() {
    assert!(changes_dock("status"));
    assert!(changes_dock("done"));
    assert!(changes_dock("input_request"));
    assert!(!changes_dock("delta"));
    assert!(changes_dock("tool"));
    assert!(!changes_dock("thinking"));
}

#[test]
fn snapshot_reports_a_live_agent_with_pending_approvals() {
    let (state, project) = crate::concurrent_task_tests::test_state();
    let task = {
        let store = state.store.lock().unwrap();
        let task = store.create_session(&project, "codex", "default", "ask").unwrap();
        store.status(&task.id, "waiting").unwrap();
        task
    };
    let (input, _rx) = tokio::sync::mpsc::unbounded_channel();
    let agent = crate::RunningAgent::new(input, Default::default());
    agent.approvals.lock().unwrap().insert("pending approval".into());
    state.agents.lock().unwrap().insert(task.id.clone(), agent);

    let (snapshot, active) = super::snapshot(&state).unwrap();
    assert!(active);
    assert_eq!(snapshot.agents.len(), 1);
    assert_eq!(snapshot.agents[0].id, task.id);
    assert_eq!(snapshot.agents[0].status, DockStatus::WaitingForApproval);
}

#[test]
fn snapshot_narrows_candidates_while_preserving_active_teams_and_reconciliation() {
    let (state, project) = crate::concurrent_task_tests::test_state();
    let (pinned_team, live_run, stale_run, idle_task) = {
        let store = state.store.lock().unwrap();
        let idle = store.create_session(&project, "codex", "default", "ask").unwrap();
        let pinned_team = store.create_session(&project, "claude", "sonnet", "ask").unwrap();
        store.pin_session(&pinned_team.id, true).unwrap();
        store.save_team(&pinned_team.id, r#"{"status":"waiting","workers":[]}"#, "waiting").unwrap();

        let live_run = store.create_session(&project, "codex", "default", "ask").unwrap();
        store.status(&live_run.id, "running").unwrap();

        let stale_run = store.create_session(&project, "codex", "default", "ask").unwrap();
        store.status(&stale_run.id, "running").unwrap();

        // Worker sessions must remain excluded from the dock.
        let worker = store.create_session(&project, "codex", "default", "full").unwrap();
        store.status(&worker.id, "running").unwrap();
        store.db.execute(
            "INSERT INTO architect_workers(parent_session_id,worker_id,session_id) VALUES(?1,'w1',?2)",
            rusqlite::params![pinned_team.id, worker.id],
        ).unwrap();

        (pinned_team, live_run, stale_run, idle)
    };
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    state.agents.lock().unwrap().insert(live_run.id.clone(), crate::RunningAgent::new(tx, Default::default()));

    let (snapshot, active) = super::snapshot(&state).unwrap();
    assert!(active);
    let ids: Vec<_> = snapshot.agents.iter().map(|a| a.id.as_str()).collect();
    // Pinned active team sorts first (SIDEBAR_ORDER), followed by the live running task.
    assert_eq!(ids, [pinned_team.id.as_str(), live_run.id.as_str()]);
    assert_eq!(snapshot.agents[0].status, DockStatus::Running);
    assert_eq!(snapshot.agents[1].status, DockStatus::Running);
    assert!(!ids.contains(&idle_task.id.as_str()));
    assert!(!ids.contains(&stale_run.id.as_str()));

    // The stale running row was reconciled to interrupted in SQLite.
    let store = state.store.lock().unwrap();
    assert_eq!(store.session(&stale_run.id).unwrap().status, "interrupted");
}

#[test]
fn snapshot_shapes_live_runs_and_omits_inactive_sessions() {
    let snapshot = shape_snapshot(
        vec![
            Candidate {
                id: "task-running".into(),
                title: "Polish onboarding".into(),
                project_name: "PandaCode".into(),
                provider: "codex".into(),
                model: "gpt-5.6-sol".into(),
                status: "running".into(),
                waiting_for_input: false,
                waiting_for_approval: false,
                started_at_ms: 4_000,
            },
            Candidate {
                id: "task-approval".into(),
                title: "Build gallery".into(),
                project_name: "Gallery".into(),
                provider: "claude".into(),
                model: "sonnet".into(),
                status: "waiting".into(),
                waiting_for_input: false,
                waiting_for_approval: true,
                started_at_ms: 1_000,
            },
            Candidate {
                id: "task-input".into(),
                title: "Review copy".into(),
                project_name: "Website".into(),
                provider: "pi".into(),
                model: "anthropic/sonnet".into(),
                status: "waiting".into(),
                waiting_for_input: true,
                waiting_for_approval: false,
                started_at_ms: 9_500,
            },
            Candidate {
                id: "task-idle".into(),
                title: "Finished".into(),
                project_name: "PandaCode".into(),
                provider: "codex".into(),
                model: "default".into(),
                status: "idle".into(),
                waiting_for_input: false,
                waiting_for_approval: false,
                started_at_ms: 0,
            },
        ],
        12_000,
    );

    assert_eq!(snapshot.agents.len(), 3);
    assert_eq!(snapshot.agents[0].id, "task-running");
    assert_eq!(snapshot.agents[0].status, DockStatus::Running);
    assert_eq!(snapshot.agents[0].elapsed_seconds, 8);
    assert_eq!(snapshot.agents[1].status, DockStatus::WaitingForApproval);
    assert_eq!(snapshot.agents[2].status, DockStatus::WaitingForInput);
    assert!(!snapshot.agents.iter().any(|agent| agent.id == "task-idle"));
}

#[tokio::test]
async fn a_disabled_dock_waits_without_a_timer_until_turned_on() {
    let _serial = PREFERENCE_TESTS.lock().await;
    super::set_dock_enabled(false);
    assert!(!super::dock_enabled());
    let idle = tokio::time::timeout(std::time::Duration::from_millis(50), super::DOCK_WAKE.notified()).await;
    assert!(idle.is_err(), "nothing wakes a disabled dock");
    // Turned on before the emitter waits: the stored permit still wakes it.
    super::set_dock_enabled(true);
    assert!(super::dock_enabled());
    let woke = tokio::time::timeout(std::time::Duration::from_secs(1), super::DOCK_WAKE.notified()).await;
    assert!(woke.is_ok());
    super::set_dock_enabled(false);
    super::DOCK_WAKE.notified().await;
}

#[tokio::test(start_paused = true)]
async fn mirror_activity_wakes_an_enabled_idle_dock_without_waiting_for_a_timer() {
    let _serial = PREFERENCE_TESTS.lock().await;
    super::set_dock_enabled(true);
    super::DOCK_WAKE.notified().await;
    let refresh = super::wait_for_refresh(&super::DOCK_WAKE, false);
    tokio::pin!(refresh);
    assert!(futures_util::poll!(&mut refresh).is_pending());
    tokio::time::advance(super::FALLBACK_REFRESH * 2).await;
    assert!(futures_util::poll!(&mut refresh).is_pending());
    let started = tokio::time::Instant::now();
    super::notify_activity();
    assert!(futures_util::poll!(&mut refresh).is_ready());
    assert_eq!(started.elapsed(), std::time::Duration::ZERO);

    super::set_dock_enabled(false);
    super::DOCK_WAKE.notified().await;
    super::notify_activity();
    let refresh = super::wait_for_refresh(&super::DOCK_WAKE, false);
    assert!(tokio::time::timeout(super::FALLBACK_REFRESH * 2, refresh).await.is_err());
}

#[tokio::test(start_paused = true)]
async fn only_active_agents_arm_the_dock_fallback_refresh() {
    use super::{wait_for_refresh, FALLBACK_REFRESH};
    use std::time::Duration;
    use tokio::time::{timeout, Instant};

    let wake = tokio::sync::Notify::new();
    assert!(timeout(FALLBACK_REFRESH * 2, wait_for_refresh(&wake, false)).await.is_err());
    let started = Instant::now();
    wake.notify_one();
    wait_for_refresh(&wake, false).await;
    assert_eq!(started.elapsed(), Duration::ZERO);
    timeout(FALLBACK_REFRESH + Duration::from_secs(1), wait_for_refresh(&wake, true))
        .await.unwrap();
    assert!(started.elapsed() >= FALLBACK_REFRESH);
}

#[test]
fn a_run_outside_the_displayed_dock_rows_still_needs_refreshes() {
    use super::{snapshot, AppState};
    use crate::RunningAgent;
    use std::{path::Path, sync::{Arc, Mutex}};

    let state = AppState {
        store: Arc::new(Mutex::new(crate::Store::open(Path::new(":memory:")).unwrap())),
        agents: Default::default(),
        terminals: Default::default(),
        shutdown: Default::default(),
    };
    let (input, _receiver) = tokio::sync::mpsc::unbounded_channel();
    state.agents.lock().unwrap().insert(
        "unlisted".into(),
        RunningAgent::new(input, Arc::new(Default::default())),
    );
    let (visible, active) = snapshot(&state).unwrap();
    assert!(visible.agents.is_empty());
    assert!(active);
    state.agents.lock().unwrap().clear();
    assert!(!snapshot(&state).unwrap().1);
}

#[tokio::test]
async fn concurrent_saves_publish_the_same_preferences_in_memory_and_on_disk() {
    use super::{dock_enabled, set_dock_enabled, DockState, DOCK_WAKE};
    use std::sync::{atomic::AtomicU64, Barrier, Mutex};
    use std::time::Duration;

    let _serial = PREFERENCE_TESTS.lock().await;
    let directory = std::env::temp_dir().join(format!("pandacode-dock-{}", crate::storage::id()));
    std::fs::create_dir(&directory).unwrap();
    let state = DockState {
        path: directory.join("agents-dock.json"),
        preferences: Mutex::new(Default::default()),
        moves: AtomicU64::new(0),
    };
    set_dock_enabled(false);
    state.save().unwrap();
    let start = Barrier::new(3);
    std::thread::scope(|scope| {
        for enabled in [true, false] {
            let (state, start) = (&state, &start);
            scope.spawn(move || {
                start.wait();
                for _ in 0..32 {
                    let saved = state.save_preferences(enabled, !enabled).unwrap();
                    assert_eq!((saved.enabled, saved.keep_on_screen), (enabled, !enabled));
                }
            });
        }
        start.wait();
        for _ in 0..64 {
            let prefs = state.preferences.lock().unwrap();
            let bytes = std::fs::read(&state.path).unwrap();
            let saved = read_preferences(Some(&bytes));
            assert_eq!(dock_enabled(), prefs.enabled);
            assert_eq!((saved.enabled, saved.keep_on_screen), (prefs.enabled, prefs.keep_on_screen));
        }
    });
    std::fs::remove_dir_all(directory).unwrap();
    set_dock_enabled(false);
    let _ = tokio::time::timeout(Duration::ZERO, DOCK_WAKE.notified()).await;
}

#[tokio::test]
async fn notify_shutdown_wakes_disabled_emitter_loop_and_exits_cleanly() {
    use std::sync::atomic::{AtomicU8, Ordering};

    let _serial = PREFERENCE_TESTS.lock().await;
    super::set_dock_enabled(false);
    let _ = tokio::time::timeout(std::time::Duration::ZERO, super::DOCK_WAKE.notified()).await;

    let shutdown = AtomicU8::new(1);
    let emits = std::cell::Cell::new(0usize);
    super::run_emitter_loop(
        &shutdown,
        &super::DOCK_WAKE,
        super::dock_enabled,
        || {
            emits.set(emits.get() + 1);
            Some(false)
        },
    )
    .await;
    assert_eq!(emits.get(), 0, "already shutting down must exit without waiting or emitting");

    shutdown.store(0, Ordering::SeqCst);
    let emitter = super::run_emitter_loop(
        &shutdown,
        &super::DOCK_WAKE,
        super::dock_enabled,
        || {
            emits.set(emits.get() + 1);
            Some(false)
        },
    );
    tokio::pin!(emitter);
    assert!(futures_util::poll!(emitter.as_mut()).is_pending());
    shutdown.store(1, Ordering::SeqCst);
    super::notify_shutdown();
    assert!(futures_util::poll!(emitter).is_ready(), "notify_shutdown must wake a disabled dock emitter");
    assert_eq!(emits.get(), 0);
}
