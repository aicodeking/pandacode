//! Connect git mutations beside Turn checks, and the hurried exit wait (review R59) that
//! refuses a timed-out exit as `RUN_SHUTTING_DOWN` like every other exit wait.
use super::{
    await_exits_here, lock_and_reserve_current_task_checkout_with, refuse_running_here,
    refuse_worktree_create_busy_in_state, CheckoutWait, RUNNING, WORKTREE_CREATE_BUSY,
};
use crate::checkout_busy::{
    prepare_checkout_for_checks, reserve_idle_checkouts, test_support::Checkout, CHECKS_RUNNING, OPERATION_RUNNING,
    RUN_SHUTTING_DOWN,
};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn test_state() -> crate::AppState {
    crate::AppState {
        store: Arc::new(Mutex::new(crate::storage::Store::open(Path::new(":memory:")).unwrap())),
        agents: Default::default(),
        terminals: Default::default(),
        shutdown: Default::default(),
    }
}

/// While only a Turn check reads the checkout, `git.stage`/`commit`/`push`/`switchBranch` say
/// so instead of "Wait for the agent to finish first."; an agent or a worktree operation keeps
/// the agent message, and the checkout lock + reservation path names the checks too.
#[tokio::test]
async fn git_mutations_name_turn_checks_and_keep_the_agent_message_for_agents() {
    let checkout = Checkout::new();
    let state = test_state();
    let root = checkout.pkg_a.clone();
    assert!(refuse_running_here(&state, &root).await.is_ok());

    let check = prepare_checkout_for_checks(&state, "checks", &checkout.pkg_b).await.unwrap();
    assert_eq!(refuse_running_here(&state, &root).await.err().as_deref(), Some(CHECKS_RUNNING));
    let locked = lock_and_reserve_current_task_checkout_with(
        || std::future::ready(Ok(root.clone())),
        CheckoutWait::Try,
        |root| reserve_idle_checkouts(&state, vec![root], RUNNING),
    )
    .await;
    assert_eq!(locked.err().as_deref(), Some(CHECKS_RUNNING));

    let session = {
        let store = state.store.lock().unwrap();
        let project = store.add_project(&checkout.root).unwrap();
        store.create_session(&project.id, "claude", "default", "full").unwrap()
    };
    let (tx, _rx) = crate::unbounded_channel();
    state.agents.lock().unwrap().insert(session.id.clone(), crate::RunningAgent::new(tx, Arc::default()));
    assert_eq!(refuse_running_here(&state, &root).await.err().as_deref(), Some(RUNNING), "an agent beside the check");
    state.agents.lock().unwrap().remove(&session.id);
    drop(check);

    let operation = reserve_idle_checkouts(&state, vec![checkout.root.clone()], "busy").await.unwrap();
    assert_eq!(refuse_running_here(&state, &root).await.err().as_deref(), Some(crate::checkout_busy::OPERATION_RUNNING));
    drop(operation);
    assert!(refuse_running_here(&state, &root).await.is_ok());
}

/// A user-initiated Connect mutation hurries the background reap the way a launch does (escalate
/// at `EXIT_WAIT`), instead of the patient Turn-check wait that let a slow exit hold Connect's
/// ordered lane for up to `EXIT_HARD_CAP`. The wait still ends when the exit does. The one
/// `EXIT_HARD_CAP` timer of this path is `checkout_busy::await_exits_within_hard_cap`, which
/// answers `RUN_SHUTTING_DOWN` like every exit wait; no second timer here maps a timeout to
/// `RUNNING`.
#[tokio::test]
async fn connect_git_waits_hurry_the_background_reap() {
    let source = include_str!("git_checkout.rs").replace("\r\n", "\n");
    let body = &source[source.find("async fn await_exits_here").unwrap()..];
    let body = &body[..body.find("\n}\n").unwrap()];
    assert!(body.contains("crate::providers::exit::await_exits_in_checkout(root)"), "hurries exits in the checkout");
    assert!(body.contains("crate::providers::await_exit(&id)"), "hurries sibling exits");
    assert!(!body.contains("patiently"), "never the patient wait");
    assert!(body.contains("crate::checkout_busy::await_exits_within_hard_cap("), "one shared cap bounds the whole wait");
    assert!(!body.contains("tokio::time::timeout("), "no second timer races the shared one");
    assert!(!body.contains("RUNNING"), "a timed-out exit is never reported as a running agent");

    let checkout = Checkout::new();
    let state = test_state();
    let id = format!("connect-hurry-{}", uuid::Uuid::new_v4().simple());
    let hold = crate::providers::hold_exit_in_cwd_for_test(&id, checkout.pkg_a.clone());
    let waiting = tokio::spawn({
        let root = checkout.root.clone();
        async move { await_exits_here(&test_state(), &root).await }
    });
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert!(!waiting.is_finished(), "waits for the exit in its checkout");
    drop(hold);
    let waited = tokio::time::timeout(Duration::from_secs(2), waiting).await.expect("ends with the exit").unwrap();
    assert!(waited.is_ok());
    assert!(refuse_running_here(&state, &checkout.root).await.is_ok());
}

/// A run that has finished but whose exit outlasts `EXIT_HARD_CAP` refuses a Connect git
/// mutation with `RUN_SHUTTING_DOWN` within that one cap, the answer of every exit wait (Turn
/// checks, saves, merges): never `RUNNING`, which would send the user looking for an agent
/// that is not there. The clock resumes before the exit ends (`crate::blocking` runs on
/// Tauri's runtime, which a paused clock does not wait for).
#[tokio::test(start_paused = true)]
async fn connect_git_exit_wait_times_out_as_run_shutting_down_within_one_cap() {
    fn within_one_cap(elapsed: Duration, result: crate::Result<()>) {
        let cap = crate::providers::EXIT_HARD_CAP;
        assert_eq!(result.err().as_deref(), Some(RUN_SHUTTING_DOWN));
        assert!((cap..cap * 3 / 2).contains(&elapsed), "one exit timeout, waited {elapsed:?}");
    }
    let checkout = Checkout::new();
    let state = test_state();
    let id = format!("connect-timeout-{}", uuid::Uuid::new_v4().simple());
    let hold = crate::providers::hold_exit_in_cwd_for_test(&id, checkout.pkg_a.clone());

    let started = tokio::time::Instant::now();
    let result = await_exits_here(&state, &checkout.root).await;
    within_one_cap(started.elapsed(), result);
    let started = tokio::time::Instant::now();
    let result = refuse_running_here(&state, &checkout.root).await;
    within_one_cap(started.elapsed(), result);
    tokio::time::resume();

    drop(hold);
    crate::providers::await_exit_patiently(&id).await.unwrap();
    assert!(await_exits_here(&state, &checkout.root).await.is_ok());
    assert!(refuse_running_here(&state, &checkout.root).await.is_ok());
}

#[tokio::test]
async fn worktree_create_uses_blocker_specific_refusals() {
    let checkout = Checkout::new();
    let state = test_state();
    let (task, sibling) = {
        let store = state.store.lock().unwrap();
        let project = store.add_project(&checkout.pkg_a).unwrap();
        let task = store.create_session(&project.id, "claude", "default", "full").unwrap();
        let sibling = store.create_session(&project.id, "claude", "default", "full").unwrap();
        (task, sibling)
    };
    let root = checkout.pkg_a.clone();
    let reserve_attempt = || {
        lock_and_reserve_current_task_checkout_with(
            || std::future::ready(Ok(root.clone())),
            CheckoutWait::Try,
            |root| reserve_idle_checkouts(&state, vec![root], WORKTREE_CREATE_BUSY),
        )
    };

    // Only Turn checks hold the checkout -> CHECKS_RUNNING.
    let check = prepare_checkout_for_checks(&state, "checks", &checkout.pkg_b).await.unwrap();
    assert_eq!(
        refuse_worktree_create_busy_in_state(&state, &task.id, &root).await.err().as_deref(),
        Some(CHECKS_RUNNING),
    );
    assert_eq!(reserve_attempt().await.err().as_deref(), Some(CHECKS_RUNNING));

    // A live sibling agent (even alongside Turn checks) keeps WORKTREE_CREATE_BUSY.
    let (tx, _rx) = crate::unbounded_channel();
    state.agents.lock().unwrap().insert(sibling.id.clone(), crate::RunningAgent::new(tx, Arc::default()));
    assert_eq!(
        refuse_worktree_create_busy_in_state(&state, &task.id, &root).await.err().as_deref(),
        Some(WORKTREE_CREATE_BUSY),
    );
    assert_eq!(reserve_attempt().await.err().as_deref(), Some(WORKTREE_CREATE_BUSY));
    state.agents.lock().unwrap().remove(&sibling.id);
    drop(check);

    // An active operation -> OPERATION_RUNNING.
    let operation = reserve_idle_checkouts(&state, vec![checkout.pkg_b.clone()], "busy").await.unwrap();
    assert_eq!(
        refuse_worktree_create_busy_in_state(&state, &task.id, &root).await.err().as_deref(),
        Some(OPERATION_RUNNING),
    );
    assert_eq!(reserve_attempt().await.err().as_deref(), Some(OPERATION_RUNNING));
    drop(operation);

    // A sibling pending exit in the checkout -> RUN_SHUTTING_DOWN.
    let sibling_hold = crate::providers::hold_exit_for_test(&sibling.id);
    assert_eq!(
        refuse_worktree_create_busy_in_state(&state, &task.id, &root).await.err().as_deref(),
        Some(RUN_SHUTTING_DOWN),
    );
    assert_eq!(reserve_attempt().await.err().as_deref(), Some(RUN_SHUTTING_DOWN));
    drop(sibling_hold);
    crate::providers::await_exit(&sibling.id).await.unwrap();

    // The task's own pending exit -> RUN_SHUTTING_DOWN.
    let own_hold = crate::providers::hold_exit_for_test(&task.id);
    assert_eq!(
        refuse_worktree_create_busy_in_state(&state, &task.id, &root).await.err().as_deref(),
        Some(RUN_SHUTTING_DOWN),
    );
    assert_eq!(
        refuse_worktree_create_busy_in_state(&state, &task.id, &checkout.nested).await.err().as_deref(),
        Some(RUN_SHUTTING_DOWN),
    );
    drop(own_hold);
    crate::providers::await_exit(&task.id).await.unwrap();

    // The task's own live agent -> WORKTREE_CREATE_BUSY.
    let (tx, _rx) = crate::unbounded_channel();
    state.agents.lock().unwrap().insert(task.id.clone(), crate::RunningAgent::new(tx, Arc::default()));
    assert_eq!(
        refuse_worktree_create_busy_in_state(&state, &task.id, &root).await.err().as_deref(),
        Some(WORKTREE_CREATE_BUSY),
    );
    state.agents.lock().unwrap().remove(&task.id);

    assert!(refuse_worktree_create_busy_in_state(&state, &task.id, &root).await.is_ok());
}
