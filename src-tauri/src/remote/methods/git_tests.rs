//! Connect git mutations beside Turn checks, and the hurried exit wait (review R59) that
//! refuses a timed-out exit as `RUN_SHUTTING_DOWN` like every other exit wait.
use super::{
    await_exits_here, checkout_locks, create_worktree, lock_and_reserve_current_task_checkout_with,
    lock_checkouts, refuse_blocked_with, refuse_running_here, refuse_worktree_create_busy_in_state,
    session_blocker_in_state, try_lock_checkouts, CheckoutWait, WorktreeCreate, RUNNING,
    WORKTREE_CREATE_BUSY,
};
use crate::checkout_busy::{
    checkout_identity, checkout_reserved, prepare_checkout_for_checks, reserve_idle_checkouts,
    test_support::Checkout, CHECKS_RUNNING, OPERATION_RUNNING, RUN_SHUTTING_DOWN,
};
use crate::workspace::Trust;
use std::path::{Path, PathBuf};
use std::process::Command;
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
fn within_one_cap(elapsed: Duration, result: crate::Result<()>) {
    let cap = crate::providers::EXIT_HARD_CAP;
    assert_eq!(result.err().as_deref(), Some(RUN_SHUTTING_DOWN));
    assert!((cap..cap * 3 / 2).contains(&elapsed), "one exit timeout, waited {elapsed:?}");
}

struct TestRepo {
    base: PathBuf,
    root: PathBuf,
}

impl TestRepo {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!("pandacode-git-tests-{}", uuid::Uuid::new_v4().simple()));
        let root = base.join("project");
        std::fs::create_dir_all(&root).unwrap();
        let root = std::fs::canonicalize(root).unwrap();
        for args in [
            vec!["init", "-b", "main"],
            vec!["config", "user.name", "Tests"],
            vec!["config", "user.email", "tests@example.invalid"],
            vec!["-c", "core.hooksPath=/dev/null", "-c", "commit.gpgSign=false", "commit", "--allow-empty", "-m", "Initial"],
        ] {
            assert!(Command::new("git").args(&args).current_dir(&root).output().unwrap().status.success(), "{args:?}");
        }
        Self { base, root }
    }
}

impl Drop for TestRepo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

/// `RUNNING`.
#[tokio::test]
async fn connect_git_waits_hurry_the_background_reap() {
    let source = include_str!("git_checkout.rs").replace("\r\n", "\n");
    let body = &source[source.find("async fn await_exits_here_for").unwrap()..];
    let body = &body[..body.find("\n}\n").unwrap()];
    assert!(body.contains("crate::providers::await_exit(id)"), "hurries the named session's own exit");
    assert!(body.contains("crate::providers::exit::await_exits_in_checkout(root)"), "hurries exits in the checkout");
    assert!(body.contains("crate::providers::await_exit(&id)"), "hurries sibling exits");
    assert!(!body.contains("patiently"), "never the patient wait");
    assert!(body.contains("crate::checkout_busy::await_exits_within_budget("), "one shared budget bounds the whole wait");
    assert!(!body.contains("tokio::time::timeout("), "no second timer races the shared one");
    assert!(!body.contains("RUNNING"), "a timed-out exit is never reported as a running agent");
    let wt_guard = &source[source.find("async fn refuse_worktree_create_busy_in_state_within").unwrap()..];
    let wt_guard = &wt_guard[..wt_guard.find("\n}\n").unwrap()];
    assert!(wt_guard.contains("await_exits_here_for(state, root, Some(session_id), budget).await?"), "worktree.create shares the hurried exit wait");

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

/// Connect `worktree.create` waits for pending exits within one `EXIT_HARD_CAP`: an exit that
/// finishes within the cap lets creation proceed, an exit still going at the cap refuses with
/// `RUN_SHUTTING_DOWN`, a live agent refuses at once with `WORKTREE_CREATE_BUSY`, and the
/// post-lock check maps a pending exit to `RUN_SHUTTING_DOWN` while keeping `WORKTREE_CREATE_BUSY`
/// for a live agent.
#[tokio::test(start_paused = true)]
async fn worktree_create_waits_for_exits_and_maps_timeout_and_post_lock_blockers() {
    let repo = TestRepo::new();
    let state = test_state();
    let (task, sibling, second) = {
        let store = state.store.lock().unwrap();
        let project = store.add_project(&repo.root).unwrap();
        let task = store.create_session(&project.id, "claude", "default", "full").unwrap();
        let sibling = store.create_session(&project.id, "claude", "default", "full").unwrap();
        let second = store.create_session(&project.id, "claude", "default", "full").unwrap();
        (task, sibling, second)
    };
    let call = |session_id: &str, branch: &str| WorktreeCreate {
        session_id: session_id.to_owned(),
        branch: Some(branch.to_owned()),
        send_id: None,
    };

    // Live agent (the task's own or a sibling's, even beside a pending exit) -> WORKTREE_CREATE_BUSY at once.
    let bg_hold = crate::providers::hold_exit_for_test(&sibling.id);
    for live_id in [&task.id, &sibling.id] {
        let (tx, _rx) = crate::unbounded_channel();
        state.agents.lock().unwrap().insert(live_id.clone(), crate::RunningAgent::new(tx, Arc::default()));
        let started = tokio::time::Instant::now();
        let refused = create_worktree(&state, Trust::phone(false), call(&task.id, "live-agent")).await;
        assert_eq!(refused.err().as_deref(), Some(WORKTREE_CREATE_BUSY));
        assert!(started.elapsed() < Duration::from_secs(1), "live agent refuses without waiting");
        state.agents.lock().unwrap().remove(live_id);
    }

    // Sibling exit past EXIT_HARD_CAP -> RUN_SHUTTING_DOWN within one cap.
    let started = tokio::time::Instant::now();
    let refused = create_worktree(&state, Trust::phone(false), call(&task.id, "sibling-timeout")).await;
    within_one_cap(started.elapsed(), refused.map(drop));
    tokio::time::resume();
    drop(bg_hold);
    crate::providers::await_exit_patiently(&sibling.id).await.unwrap();

    // Own exit past EXIT_HARD_CAP -> RUN_SHUTTING_DOWN within one cap.
    let own_hold = crate::providers::hold_exit_for_test(&task.id);
    tokio::time::pause();
    let started = tokio::time::Instant::now();
    let refused = create_worktree(&state, Trust::phone(false), call(&task.id, "own-timeout")).await;
    within_one_cap(started.elapsed(), refused.map(drop));
    tokio::time::resume();
    drop(own_hold);
    crate::providers::await_exit_patiently(&task.id).await.unwrap();

    // Exit finishing within the cap -> waits for it, then worktree.create proceeds.
    let finishing_hold = crate::providers::hold_exit_for_test(&task.id);
    let creating = create_worktree(&state, Trust::phone(false), call(&task.id, "within-cap"));
    tokio::pin!(creating);
    assert!(
        tokio::time::timeout(Duration::from_millis(80), &mut creating).await.is_err(),
        "worktree.create waits for the pending exit instead of failing with RUN_SHUTTING_DOWN",
    );
    drop(finishing_hold);
    let reply = tokio::time::timeout(Duration::from_secs(10), creating)
        .await
        .expect("worktree.create finishes once the exit ends")
        .unwrap();
    assert_eq!(reply["sessionId"], task.id);
    assert_eq!(reply["moved"], true);
    assert_eq!(reply["branch"], "pandacode/within-cap");
    let moved_path = state.store.lock().unwrap().session(&task.id).unwrap().worktree_path.unwrap();
    assert!(Path::new(&moved_path).is_dir());
    assert!(!checkout_reserved(&state.agents, &repo.root));
    assert!(try_lock_checkouts(vec![checkout_identity(&repo.root)]).is_ok());

    // Post-lock blocker mapping: a pending exit says RUN_SHUTTING_DOWN; a live run keeps WORKTREE_CREATE_BUSY.
    let post_exit = crate::providers::hold_exit_for_test(&second.id);
    assert_eq!(
        refuse_blocked_with(session_blocker_in_state(&state, &second.id).unwrap(), WORKTREE_CREATE_BUSY)
            .err()
            .as_deref(),
        Some(RUN_SHUTTING_DOWN),
    );
    let (tx, _rx) = crate::unbounded_channel();
    state.agents.lock().unwrap().insert(second.id.clone(), crate::RunningAgent::new(tx, Arc::default()));
    assert_eq!(
        refuse_blocked_with(session_blocker_in_state(&state, &second.id).unwrap(), WORKTREE_CREATE_BUSY)
            .err()
            .as_deref(),
        Some(WORKTREE_CREATE_BUSY),
    );
    state.agents.lock().unwrap().remove(&second.id);
    drop(post_exit);
    crate::providers::await_exit_patiently(&second.id).await.unwrap();

    // End-to-end across a held Connect lock: activity starting while queued on the lock maps by blocker.
    let key = checkout_identity(&repo.root);
    let wait_for_lock_waiter = || async {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while checkout_locks().lock().unwrap().get(&key).map_or(0, std::sync::Weak::strong_count) < 2 {
            assert!(std::time::Instant::now() < deadline, "timed out waiting for create_worktree to reach the Connect lock");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };

    let held_lock = lock_checkouts(vec![key.clone()]).await;
    let queued = create_worktree(&state, Trust::phone(false), call(&second.id, "queued-exit-timeout"));
    let (queued_result, late_exit) = tokio::join!(queued, async {
        wait_for_lock_waiter().await;
        let late_exit = crate::providers::hold_exit_for_test(&second.id);
        tokio::time::pause();
        drop(held_lock);
        late_exit
    });
    tokio::time::resume();
    assert_eq!(queued_result.err().as_deref(), Some(RUN_SHUTTING_DOWN));
    drop(late_exit);
    crate::providers::await_exit_patiently(&second.id).await.unwrap();

    let held_lock = lock_checkouts(vec![key.clone()]).await;
    let queued = create_worktree(&state, Trust::phone(false), call(&second.id, "queued-live"));
    let (queued_result, ()) = tokio::join!(queued, async {
        wait_for_lock_waiter().await;
        let (tx, _rx) = crate::unbounded_channel();
        state.agents.lock().unwrap().insert(second.id.clone(), crate::RunningAgent::new(tx, Arc::default()));
        drop(held_lock);
    });
    assert_eq!(queued_result.err().as_deref(), Some(WORKTREE_CREATE_BUSY));
    state.agents.lock().unwrap().remove(&second.id);

    // An exit registered while queued on the Connect lock that finishes within the cap is awaited
    // instead of failing at 0 ms with RUN_SHUTTING_DOWN.
    let held_lock = lock_checkouts(vec![key.clone()]).await;
    let queued = create_worktree(&state, Trust::phone(false), call(&second.id, "queued-exit-finishes"));
    let (queued_result, ()) = tokio::join!(queued, async {
        wait_for_lock_waiter().await;
        let late_exit = crate::providers::hold_exit_for_test(&second.id);
        drop(held_lock);
        tokio::time::sleep(Duration::from_millis(80)).await;
        drop(late_exit);
    });
    let reply = queued_result.expect("post-lock pending exit finishing within cap lets worktree.create succeed");
    assert_eq!(reply["sessionId"], second.id);
    assert_eq!(reply["moved"], true);
}

#[tokio::test]
async fn connect_git_shares_one_exit_budget_across_preflight_and_post_lock_reserve() {
    let checkout = Checkout::new();
    let state = test_state();
    let session = {
        let store = state.store.lock().unwrap();
        let project = store.add_project(&checkout.pkg_a).unwrap();
        store.create_session(&project.id, "claude", "default", "full").unwrap()
    };
    let budget = super::ExitBudget::new();
    let exit_a = format!("connect-budget-a-{}", uuid::Uuid::new_v4());
    let exit_b = format!("connect-budget-b-{}", uuid::Uuid::new_v4());
    let hold_a = crate::providers::hold_exit_in_cwd_for_test(&exit_a, checkout.pkg_b.clone());

    let started = tokio::time::Instant::now();
    let preflight = super::refuse_running_here_within(&state, &checkout.pkg_a, &budget);
    tokio::pin!(preflight);
    assert!(tokio::time::timeout(Duration::from_millis(50), &mut preflight).await.is_err());
    tokio::time::pause();
    tokio::time::advance(crate::providers::EXIT_HARD_CAP * 3 / 4).await;
    tokio::time::resume();
    drop(hold_a);
    preflight.await.unwrap();

    // A second exit starts before post-lock reservation: only the remaining quarter-cap is left.
    let hold_b = crate::providers::hold_exit_in_cwd_for_test(&exit_b, checkout.pkg_b.clone());
    let post_lock = super::lock_and_reserve_current_task_checkout_within(
        &state,
        &session.id,
        CheckoutWait::Wait,
        RUNNING,
        &budget,
    );
    tokio::pin!(post_lock);
    assert!(tokio::time::timeout(Duration::from_millis(50), &mut post_lock).await.is_err());
    tokio::time::pause();
    let result = post_lock.await;
    let elapsed = started.elapsed();
    tokio::time::resume();
    assert_eq!(result.err().as_deref(), Some(RUN_SHUTTING_DOWN));
    assert!(
        (crate::providers::EXIT_HARD_CAP..crate::providers::EXIT_HARD_CAP * 5 / 4).contains(&elapsed),
        "preflight and post-lock waits must share one EXIT_HARD_CAP, waited {elapsed:?}",
    );

    drop(hold_b);
    crate::providers::await_exit_patiently(&exit_a).await.unwrap();
    crate::providers::await_exit_patiently(&exit_b).await.unwrap();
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

    // Only Turn checks hold the checkout -> CHECKS_RUNNING (without waiting on pending exits).
    let check = prepare_checkout_for_checks(&state, "checks", &checkout.pkg_b).await.unwrap();
    let pending = crate::providers::hold_exit_for_test(&sibling.id);
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), refuse_worktree_create_busy_in_state(&state, &task.id, &root))
            .await
            .expect("Turn checks refuse before waiting for exits")
            .err()
            .as_deref(),
        Some(CHECKS_RUNNING),
    );
    drop(pending);
    crate::providers::await_exit(&sibling.id).await.unwrap();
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

    // A sibling pending exit in the checkout past EXIT_HARD_CAP -> RUN_SHUTTING_DOWN.
    let sibling_hold = crate::providers::hold_exit_for_test(&sibling.id);
    assert_eq!(reserve_attempt().await.err().as_deref(), Some(RUN_SHUTTING_DOWN));
    tokio::time::pause();
    let started = tokio::time::Instant::now();
    let refused = refuse_worktree_create_busy_in_state(&state, &task.id, &root).await;
    within_one_cap(started.elapsed(), refused);
    tokio::time::resume();
    drop(sibling_hold);
    crate::providers::await_exit(&sibling.id).await.unwrap();

    // The task's own pending exit past EXIT_HARD_CAP -> RUN_SHUTTING_DOWN.
    let own_hold = crate::providers::hold_exit_for_test(&task.id);
    tokio::time::pause();
    let started = tokio::time::Instant::now();
    let refused = refuse_worktree_create_busy_in_state(&state, &task.id, &root).await;
    within_one_cap(started.elapsed(), refused);
    let started = tokio::time::Instant::now();
    let refused = refuse_worktree_create_busy_in_state(&state, &task.id, &checkout.nested).await;
    within_one_cap(started.elapsed(), refused);
    tokio::time::resume();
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
