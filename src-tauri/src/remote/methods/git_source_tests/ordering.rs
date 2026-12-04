//! Guard order, checked by running the code instead of reading its spelling: the Connect lock,
//! then the reservation, then a second read of the task's root; a held checkout refused before
//! the Connect lock is touched; an unvetted config refused before Git runs.
use super::*;
use crate::checkout_busy::{checkout_identity, checkout_reserved, reserve_idle_checkouts, OPERATION_RUNNING};

/// How many holders (the guard plus any waiter) share the Connect lock for `key`.
fn lock_holders(key: &Path) -> usize {
    checkout_locks().lock().unwrap().get(key).map_or(0, std::sync::Weak::strong_count)
}

async fn wait_until(what: &str, ready: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !ready() {
        assert!(std::time::Instant::now() < deadline, "timed out waiting until {what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

fn no_git_run(blocker: &'static str) -> impl FnOnce(&Path, &str, Trust) -> Result<crate::workspace::BranchList> + Send + 'static {
    move |_, _, _| panic!("{blocker}: the branch switch reached Git")
}

/// The task's root is read again only while both the Connect lock and the reservation are
/// held, so a desktop attach cannot land between the check and the change.
#[tokio::test]
async fn the_root_is_revalidated_while_both_guards_are_held() {
    let task = MovingTask::new();
    let key = checkout_identity(&task.main);
    let mut reads = 0;
    let (guard, reservation, root) = lock_and_reserve_current_task_checkout_with(
        || {
            reads += 1;
            if reads > 1 {
                assert_eq!(try_lock_checkouts(vec![key.clone()]).err().as_deref(), Some(CHECKOUT_BUSY), "lock held");
                assert!(checkout_reserved(&task.state.agents, &task.main), "reservation held");
            }
            std::future::ready(Ok(task.main.clone()))
        },
        CheckoutWait::Try,
        |root| reserve_idle_checkouts(&task.state, vec![root], RUNNING),
    )
    .await
    .unwrap();
    assert_eq!(reads, 2, "read once to pick the lock, once more under both guards");
    assert_eq!(root, task.main);
    drop(reservation);
    drop(guard);
    assert!(!checkout_reserved(&task.state.agents, &task.main));
    assert!(try_lock_checkouts(vec![key]).is_ok());
}

/// The real helper (root from the store, reservation by `reserve_idle_checkouts`) does not
/// reserve while it waits for the Connect lock, and when the desktop moved the task into its
/// worktree meanwhile it lets the main checkout go and returns the worktree, locked and reserved.
#[tokio::test]
async fn the_task_checkout_helper_reserves_after_the_lock_and_follows_a_move() {
    let task = MovingTask::new();
    let main_key = checkout_identity(&task.main);
    let main_lock = lock_checkouts(vec![main_key.clone()]).await;
    let locking = lock_and_reserve_current_task_checkout(&task.state, &task.session_id, CheckoutWait::Wait, RUNNING);
    let mover = async {
        wait_until("the helper waits for the main checkout's lock", || lock_holders(&main_key) >= 2).await;
        assert!(!checkout_reserved(&task.state.agents, &task.main), "no reservation before the lock");
        task.attach();
        drop(main_lock);
    };
    let (locked, ()) = tokio::join!(locking, mover);
    let (guard, reservation, root) = locked.unwrap();

    assert_eq!(root, task.worktree.path);
    assert!(checkout_reserved(&task.state.agents, &root));
    assert_eq!(try_lock_checkouts(vec![checkout_identity(&root)]).err().as_deref(), Some(CHECKOUT_BUSY));
    assert!(!checkout_reserved(&task.state.agents, &task.main), "the stale checkout was released");
    assert!(try_lock_checkouts(vec![main_key]).is_ok());
    drop(reservation);
    drop(guard);
}

/// `git.stage`, `git.commit`, `git.push` and `git.switchBranch` refuse while a running agent or
/// another operation's reservation holds the checkout, before they touch the Connect lock: with
/// that lock held elsewhere too, the waiting calls (commit, push) answer at once instead of
/// queueing, and the trying ones (stage, switch) name the blocker, not `CHECKOUT_BUSY`.
#[tokio::test]
async fn git_mutators_refuse_a_held_checkout_before_the_connect_lock() {
    let task = MovingTask::new();
    fixture_git(&task.main, &["branch", "next"]);
    std::fs::write(task.main.join("change.txt"), "change\n").unwrap();
    let head = fixture_git(&task.main, &["rev-parse", "HEAD"]);
    let trust = Trust::phone(true);
    let sid = || task.session_id.clone();
    let connect = lock_checkouts(vec![checkout_identity(&task.main)]).await;

    for blocker in ["agent", "operation"] {
        let (expected, reservation) = if blocker == "agent" {
            start_live_run(&task.state, &task.session_id);
            (RUNNING, None)
        } else {
            (OPERATION_RUNNING, Some(reserve_idle_checkouts(&task.state, vec![task.main.clone()], "busy").await.unwrap()))
        };
        let stage = Stage { session_id: sid(), paths: None, unstage: false };
        assert_eq!(refused_at_once(stage.stage(&task.state, trust)).await, expected, "{blocker}: stage");
        let commit_call = Commit { session_id: sid(), message: "Refused".into(), push: false, send_id: None };
        assert_eq!(refused_at_once(commit(&task.state, trust, commit_call)).await, expected, "{blocker}: commit");
        let push = Push { session_id: sid() };
        assert_eq!(refused_at_once(async { push.push(&task.state, trust).await }).await, expected, "{blocker}: push");
        let switch = SwitchBranch { session_id: sid(), branch: "next".into() };
        assert_eq!(refused_at_once(switch.switch(&task.state, trust, no_git_run(blocker))).await, expected, "{blocker}: switch");
        task.state.agents.lock().unwrap().remove(&task.session_id);
        drop(reservation);
    }

    // With nothing else holding the checkout, the Ordered-lane calls refuse the held lock at
    // once and the Background-lane ones wait their turn.
    let stage = Stage { session_id: sid(), paths: None, unstage: false };
    assert_eq!(refused_at_once(stage.stage(&task.state, trust)).await, CHECKOUT_BUSY);
    let switch = SwitchBranch { session_id: sid(), branch: "next".into() };
    assert_eq!(refused_at_once(switch.switch(&task.state, trust, no_git_run("lock"))).await, CHECKOUT_BUSY);
    let commit_call = Commit { session_id: sid(), message: "Waits".into(), push: false, send_id: None };
    let waited = tokio::time::timeout(Duration::from_millis(200), commit(&task.state, trust, commit_call)).await;
    assert!(waited.is_err(), "commit waits for the Connect lock");
    drop(connect);

    assert!(fixture_git(&task.main, &["diff", "--cached", "--name-only"]).is_empty(), "nothing staged");
    assert_eq!(fixture_git(&task.main, &["rev-parse", "HEAD"]), head, "nothing committed");
    assert_eq!(fixture_git(&task.main, &["branch", "--show-current"]), "main", "no branch switch");
}

/// With the switch off, `git.stage {all}` refuses a checkout whose config runs a program before
/// it lists the files (a status runs clean filters), and `git.switchBranch` refuses before the
/// checkout (which runs smudge filters).
#[tokio::test]
async fn switch_off_stage_all_and_branch_switch_refuse_unvetted_config_before_git_runs() {
    let task = MovingTask::new();
    fixture_git(&task.main, &["branch", "next"]);
    let marker = task.main.with_file_name("filter-ran");
    let program = format!("touch '{}'; cat", marker.display());
    std::fs::write(task.main.join(".gitattributes"), "* filter=x\n").unwrap();
    std::fs::write(task.main.join("change.txt"), "change\n").unwrap();
    fixture_git(&task.main, &["config", "filter.x.clean", &program]);
    fixture_git(&task.main, &["config", "filter.x.smudge", &program]);
    let trust = Trust::phone(false);

    let stage = Stage { session_id: task.session_id.clone(), paths: None, unstage: false };
    let refused = stage.stage(&task.state, trust).await.unwrap_err();
    assert!(refused.contains("filter.x") && refused.contains("stage files") && refused.contains("Full access"), "{refused}");
    let switch = SwitchBranch { session_id: task.session_id.clone(), branch: "next".into() };
    let refused = switch.switch(&task.state, trust, no_git_run("config")).await.unwrap_err();
    assert!(refused.contains("switch branches") && refused.contains("Full access"), "{refused}");
    assert!(!marker.exists(), "no filter ran");
    assert!(!checkout_reserved(&task.state.agents, &task.main), "a refusal releases the checkout");
    assert!(try_lock_checkouts(vec![checkout_identity(&task.main)]).is_ok());
}
