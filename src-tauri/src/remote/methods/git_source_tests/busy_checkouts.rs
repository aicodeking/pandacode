//! Connect git calls beside pending exits, running agents, reservations and sibling checkouts.
use super::*;

#[tokio::test]
async fn pending_exit_refuses_sibling_git_mutations_and_worktree_create() {
    let dir = std::env::temp_dir().join(format!("pandacode-git-pending-{}", uuid::Uuid::new_v4().simple()));
    let root = dir.join("repo");
    let elsewhere = dir.join("other");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&root).unwrap();
    let first = store.create_session(&project.id, "claude", "default", "full").unwrap();
    let sibling = store.create_session(&project.id, "claude", "default", "full").unwrap();
    let state = crate::AppState {
        store: Arc::new(StdMutex::new(store)),
        agents: Arc::new(StdMutex::new(HashMap::new())),
        terminals: Arc::new(StdMutex::new(HashMap::new())),
        shutdown: std::sync::atomic::AtomicU8::new(0),
    };
    let sibling_root = task_root(&state, &sibling.id).await.unwrap();

    assert!(!is_running_in_state(&state, &first.id).unwrap());
    assert!(refuse_worktree_create_busy_in_state(&state, &sibling.id, &sibling_root).await.is_ok());

    let hold = crate::providers::hold_exit_for_test(&first.id);
    assert!(is_running_in_state(&state, &first.id).unwrap(), "pending exit counts as running for its own session");
    assert!(super::super::super::files::running_in_state(&state, &sibling_root).await.unwrap(), "git mutation guard reports busy for sibling session");
    assert!(
        tokio::time::timeout(
            Duration::from_millis(200),
            refuse_worktree_create_busy_in_state(&state, &sibling.id, &elsewhere),
        )
        .await
        .expect("unrelated checkout does not wait")
        .is_ok(),
        "unrelated checkout is unaffected",
    );
    let waiting = refuse_worktree_create_busy_in_state(&state, &sibling.id, &sibling_root);
    tokio::pin!(waiting);
    assert!(
        tokio::time::timeout(Duration::from_millis(80), &mut waiting).await.is_err(),
        "worktree.create waits while sibling exit is pending",
    );
    drop(hold);
    assert!(waiting.await.is_ok());
    crate::providers::await_exit(&first.id).await.unwrap();

    assert!(!is_running_in_state(&state, &first.id).unwrap());
    assert!(!super::super::super::files::running_in_state(&state, &sibling_root).await.unwrap());
    assert!(refuse_worktree_create_busy_in_state(&state, &sibling.id, &sibling_root).await.is_ok());

    // An unpersisted pending exit carrying cwd (e.g. worker/spare) also holds this checkout only.
    let ephemeral = format!("git-ephemeral-exit-{}", uuid::Uuid::new_v4().simple());
    let hold_cwd = crate::providers::hold_exit_in_cwd_for_test(&ephemeral, root.clone());
    assert!(
        tokio::time::timeout(
            Duration::from_millis(200),
            refuse_worktree_create_busy_in_state(&state, &sibling.id, &elsewhere),
        )
        .await
        .expect("unrelated checkout does not wait")
        .is_ok(),
    );
    let waiting = refuse_worktree_create_busy_in_state(&state, &sibling.id, &sibling_root);
    tokio::pin!(waiting);
    assert!(tokio::time::timeout(Duration::from_millis(80), &mut waiting).await.is_err());
    drop(hold_cwd);
    assert!(waiting.await.is_ok());
    crate::providers::await_exit(&ephemeral).await.unwrap();
    assert!(refuse_worktree_create_busy_in_state(&state, &sibling.id, &sibling_root).await.is_ok());
    let _ = std::fs::remove_dir_all(dir);
}

/// Merge waits patiently for another session's pending exit instead of refusing, then proceeds
/// once `hold` is released mid-wait.
async fn merge_waits_for_exit<H>(state: &crate::AppState, session_id: &str, hold: H) {
    const HOLD: Duration = Duration::from_millis(60);
    let started = std::time::Instant::now();
    let release = async move {
        tokio::time::sleep(HOLD).await;
        drop(hold);
    };
    let (merged, ()) = tokio::join!(crate::refuse_worktree_merge_busy(state, session_id), release);
    assert!(merged.is_ok(), "{merged:?}");
    assert!(started.elapsed() >= HOLD, "merge waited for the exit");
}

#[tokio::test]
async fn worktree_merge_and_remove_guards_allow_own_pending_exit_and_refuse_others() {
    let dir = std::env::temp_dir().join(format!("pandacode-wt-guards-{}", uuid::Uuid::new_v4().simple()));
    let main = dir.join("main");
    let wt = dir.join("wt");
    let elsewhere = dir.join("elsewhere");
    std::fs::create_dir_all(&main).unwrap();
    std::fs::create_dir_all(&wt).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&main).unwrap();
    let other_project = store.add_project(&elsewhere).unwrap();
    let wt_task = store.create_session(&project.id, "claude", "default", "full").unwrap();
    let wt_fork = store.create_session(&project.id, "claude", "default", "full").unwrap();
    let main_sibling = store.create_session(&project.id, "claude", "default", "full").unwrap();
    let unrelated = store.create_session(&other_project.id, "claude", "default", "full").unwrap();
    for sid in [&wt_task.id, &wt_fork.id] {
        store
            .db
            .execute(
                "UPDATE sessions SET worktree_path=?2, worktree_branch='pandacode/test' WHERE id=?1",
                rusqlite::params![sid, wt.to_string_lossy()],
            )
            .unwrap();
    }
    let state = crate::AppState {
        store: Arc::new(StdMutex::new(store)),
        agents: Arc::new(StdMutex::new(HashMap::new())),
        terminals: Arc::new(StdMutex::new(HashMap::new())),
        shutdown: std::sync::atomic::AtomicU8::new(0),
    };

    // Own pending exit is allowed through to await/quiesce, even though is_running reports true.
    let hold_self = crate::providers::hold_exit_in_cwd_for_test(&wt_task.id, wt.clone());
    assert!(is_running_in_state(&state, &wt_task.id).unwrap());
    assert!(crate::refuse_worktree_merge_busy(&state, &wt_task.id).await.is_ok(), "merge must let own pending exit reach await_exit");
    assert!(crate::refuse_worktree_remove_busy(&state, &wt_task.id).await.is_ok(), "remove must let own pending exit reach quiesce");
    drop(hold_self);
    crate::providers::await_exit(&wt_task.id).await.unwrap();

    // Active own agent refuses both merge and remove.
    let (tx, _rx) = crate::unbounded_channel();
    state.agents.lock().unwrap().insert(
        wt_task.id.clone(),
        crate::RunningAgent::new(tx, Arc::new(std::sync::atomic::AtomicBool::new(false))),
    );
    assert!(crate::refuse_worktree_merge_busy(&state, &wt_task.id).await.is_err());
    assert!(crate::refuse_worktree_remove_busy(&state, &wt_task.id).await.is_err());
    state.agents.lock().unwrap().remove(&wt_task.id);

    // A sibling's pending exit in `&main` is awaited by merge (not refused) and never holds remove of `&wt`.
    let hold_main = crate::providers::hold_exit_for_test(&main_sibling.id);
    assert!(crate::refuse_worktree_remove_busy(&state, &wt_task.id).await.is_ok(), "sibling in main does not hold worktree path");
    merge_waits_for_exit(&state, &wt_task.id, hold_main).await;
    crate::providers::await_exit(&main_sibling.id).await.unwrap();

    // A forked task's pending exit in `&wt` refuses remove; merge awaits it.
    let hold_fork = crate::providers::hold_exit_for_test(&wt_fork.id);
    assert!(crate::refuse_worktree_remove_busy(&state, &wt_task.id).await.is_err(), "forked task pending in wt must refuse remove");
    merge_waits_for_exit(&state, &wt_task.id, hold_fork).await;
    crate::providers::await_exit(&wt_fork.id).await.unwrap();

    // An unpersisted worker/spare exiting in `&main` is awaited by merge; in `&wt` it also refuses remove.
    let eph_main = format!("wt-eph-main-{}", uuid::Uuid::new_v4().simple());
    let hold_eph_main = crate::providers::hold_exit_in_cwd_for_test(&eph_main, main.clone());
    merge_waits_for_exit(&state, &wt_task.id, hold_eph_main).await;
    crate::providers::await_exit(&eph_main).await.unwrap();

    let eph_wt = format!("wt-eph-wt-{}", uuid::Uuid::new_v4().simple());
    let hold_eph_wt = crate::providers::hold_exit_in_cwd_for_test(&eph_wt, wt.clone());
    assert!(crate::refuse_worktree_remove_busy(&state, &wt_task.id).await.is_err());
    merge_waits_for_exit(&state, &wt_task.id, hold_eph_wt).await;
    crate::providers::await_exit(&eph_wt).await.unwrap();

    // Unrelated checkout never interferes.
    let hold_unrelated = crate::providers::hold_exit_for_test(&unrelated.id);
    assert!(crate::refuse_worktree_merge_busy(&state, &wt_task.id).await.is_ok());
    assert!(crate::refuse_worktree_remove_busy(&state, &wt_task.id).await.is_ok());
    drop(hold_unrelated);
    crate::providers::await_exit(&unrelated.id).await.unwrap();

    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn checkout_reservation_blocks_refuse_running_here_and_git_mutations() {
    let task = MovingTask::new();
    let reservation = crate::checkout_busy::reserve_idle_checkouts(
        &task.state,
        vec![task.main.clone()],
        "busy",
    )
    .await
    .unwrap();

    assert_eq!(refuse_running_here(&task.state, &task.main).await.unwrap_err(), crate::checkout_busy::OPERATION_RUNNING);
    assert!(refuse_worktree_create_busy_in_state(&task.state, &task.session_id, &task.main).await.is_err());
    assert_eq!(
        Stage { session_id: task.session_id.clone(), paths: None, unstage: false }
            .stage(&task.state, Trust::phone(false))
            .await
            .unwrap_err(),
        crate::checkout_busy::OPERATION_RUNNING
    );
    assert_eq!(
        Push { session_id: task.session_id.clone() }
            .push(&task.state, Trust::phone(true))
            .await
            .unwrap_err(),
        crate::checkout_busy::OPERATION_RUNNING
    );
    assert!(
        refuse_running_here(&task.state, &task.worktree.path).await.is_ok(),
        "linked worktree is an independent checkout"
    );

    drop(reservation);
    assert!(refuse_running_here(&task.state, &task.main).await.is_ok());
    assert!(refuse_worktree_create_busy_in_state(&task.state, &task.session_id, &task.main).await.is_ok());
}

/// Phone regression: the run returns as soon as it hands off to the reaper, and the phone
/// reloads `git.status` once right then. A pending exit alone must read idle once it ends,
/// not stick on "The agent is working"; a live run still reads running, without waiting.
#[tokio::test]
async fn status_waits_out_a_pending_exit_and_reports_a_live_run_at_once() {
    let task = MovingTask::new();
    assert!(!running_for_status(&task.state, &task.session_id).await.unwrap());

    let exiting = exit_finishing_after(&task.session_id, EXIT_DELAY);
    assert!(is_running_in_state(&task.state, &task.session_id).unwrap(), "the exit is pending");
    assert!(!running_for_status(&task.state, &task.session_id).await.unwrap(), "idle once the exit ends");
    exiting.await.unwrap();

    start_live_run(&task.state, &task.session_id);
    let running = tokio::time::timeout(Duration::from_secs(1), running_for_status(&task.state, &task.session_id)).await;
    assert!(running.expect("a live run answers without waiting").unwrap());
    task.state.agents.lock().unwrap().remove(&task.session_id);
}

/// `git.stage`, `git.commit` and `git.push` wait (bounded) for a background exit in the
/// checkout and then go ahead, as the desktop's checkout paths do; a live run is refused.
#[tokio::test]
async fn stage_commit_and_push_wait_out_a_pending_exit_and_refuse_a_live_run() {
    let task = MovingTask::new();
    let remote = task.main.with_file_name("remote.git");
    std::fs::create_dir(&remote).unwrap();
    fixture_git(&remote, &["init", "--bare", "-b", "main"]);
    let remote_url = crate::path_match::external_path(&remote);
    fixture_git(&task.main, &["remote", "add", "origin", remote_url.to_str().unwrap()]);
    fixture_git(&task.main, &["config", "commit.gpgSign", "false"]);
    std::fs::write(task.main.join("change.txt"), "change\n").unwrap();
    // Full access permits the test's local bare remote.
    let trust = Trust::phone(true);
    let stage = || Stage { session_id: task.session_id.clone(), paths: None, unstage: false };
    let commit_call = || Commit { session_id: task.session_id.clone(), message: "Phone commit".into(), push: false, send_id: None };
    let push = || Push { session_id: task.session_id.clone() };

    let exiting = exit_finishing_after(&task.session_id, EXIT_DELAY);
    assert_eq!(stage().stage(&task.state, trust).await.unwrap(), json!({"count": 1, "skipped": 0}));
    exiting.await.unwrap();
    assert_eq!(fixture_git(&task.main, &["diff", "--cached", "--name-only"]), "change.txt");

    let exiting = exit_finishing_after(&task.session_id, EXIT_DELAY);
    let reply = commit(&task.state, trust, commit_call()).await.unwrap();
    exiting.await.unwrap();
    assert_eq!(reply["pushed"], json!(false));
    assert_eq!(fixture_git(&task.main, &["log", "-1", "--format=%s"]), "Phone commit");

    let exiting = exit_finishing_after(&task.session_id, EXIT_DELAY);
    push().push(&task.state, trust).await.unwrap();
    exiting.await.unwrap();
    let head = fixture_git(&task.main, &["rev-parse", "HEAD"]);
    assert_eq!(fixture_git(&remote, &["rev-parse", "refs/heads/main"]), head);

    // A sibling task's exit in the same checkout is waited for too.
    let sibling = {
        let store = task.state.store.lock().unwrap();
        let project = store.session(&task.session_id).unwrap().project_id;
        store.create_session(&project, "claude", "default", "full").unwrap()
    };
    let exiting = exit_finishing_after(&sibling.id, EXIT_DELAY);
    assert!(refuse_running_here(&task.state, &task.main).await.is_ok(), "the sibling's exit ends within the cap");
    exiting.await.unwrap();

    // A live run in the checkout (this task's or a sibling's) is still refused, at once.
    std::fs::write(task.main.join("later.txt"), "later\n").unwrap();
    for live in [&task.session_id, &sibling.id] {
        start_live_run(&task.state, live);
        assert_eq!(refused_at_once(stage().stage(&task.state, trust)).await, RUNNING);
        assert_eq!(refused_at_once(commit(&task.state, trust, commit_call())).await, RUNNING);
        assert_eq!(refused_at_once(async { push().push(&task.state, trust).await }).await, RUNNING);
        task.state.agents.lock().unwrap().remove(live.as_str());
    }
    assert!(fixture_git(&task.main, &["diff", "--cached", "--name-only"]).is_empty(), "nothing staged while refused");
}

#[tokio::test]
async fn sibling_subfolder_projects_share_one_checkout_lock_via_checkout_identity() {
    let checkout = crate::checkout_busy::test_support::Checkout::new();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let proj_a = store.add_project(&checkout.pkg_a).unwrap();
    let proj_b = store.add_project(&checkout.pkg_b).unwrap();
    let proj_nested = store.add_project(&checkout.nested).unwrap();
    let task_a = store.create_session(&proj_a.id, "claude", "default", "full").unwrap();
    let task_b = store.create_session(&proj_b.id, "claude", "default", "full").unwrap();
    let task_nested = store.create_session(&proj_nested.id, "claude", "default", "full").unwrap();
    let state = crate::AppState {
        store: Arc::new(StdMutex::new(store)),
        agents: Arc::new(StdMutex::new(HashMap::new())),
        terminals: Arc::new(StdMutex::new(HashMap::new())),
        shutdown: std::sync::atomic::AtomicU8::new(0),
    };

    let root_a = task_root(&state, &task_a.id).await.unwrap();
    let root_b = task_root(&state, &task_b.id).await.unwrap();
    assert_ne!(root_a, root_b);

    let (guard_a, reservation_a, locked_a) =
        lock_and_reserve_current_task_checkout(&state, &task_a.id, CheckoutWait::Try, RUNNING)
            .await
            .unwrap();
    assert_eq!(locked_a, root_a);
    assert_eq!(
        lock_and_reserve_current_task_checkout(&state, &task_b.id, CheckoutWait::Try, RUNNING)
            .await
            .err()
            .as_deref(),
        Some(CHECKOUT_BUSY),
        "sibling subfolder projects of one Git repo must share one checkout mutex"
    );
    let (guard_nested, reservation_nested, _) =
        lock_and_reserve_current_task_checkout(&state, &task_nested.id, CheckoutWait::Try, RUNNING)
            .await
            .unwrap();
    drop(reservation_nested);
    drop(guard_nested);
    drop(reservation_a);
    drop(guard_a);

    let (guard_b, reservation_b, locked_b) =
        lock_and_reserve_current_task_checkout(&state, &task_b.id, CheckoutWait::Try, RUNNING)
            .await
            .unwrap();
    assert_eq!(locked_b, root_b);
    drop(reservation_b);
    drop(guard_b);

    // `worktree_checkout_keys` also resolves the main subfolder project to its Git checkout root.
    state
        .store
        .lock()
        .unwrap()
        .db
        .execute(
            "UPDATE sessions SET worktree_path=?2, worktree_branch='pandacode/x' WHERE id=?1",
            rusqlite::params![task_a.id, checkout.nested.to_string_lossy()],
        )
        .unwrap();
    let keys = worktree_checkout_keys(&state, &task_a.id).await.unwrap();
    assert_eq!(
        keys,
        [
            crate::checkout_busy::checkout_identity(&checkout.root),
            crate::checkout_busy::checkout_identity(&checkout.nested),
        ]
    );
}
