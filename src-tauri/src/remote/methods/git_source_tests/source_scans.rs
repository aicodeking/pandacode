//! Source scans for guard order that a unit test cannot drive. Each caller left here takes a
//! `Ctx`, which needs a `tauri::AppHandle` (the crate builds tauri without its `test` feature),
//! or holds its guards inside a `crate::blocking` closure that no test can hook. The orders a
//! test can drive (lock, reserve, revalidate; refuse a held checkout before the lock; refuse an
//! unvetted config before Git runs) are checked by running the code in `ordering.rs`.
use super::*;

#[test]
fn ordered_git_calls_refuse_a_busy_checkout_instead_of_waiting() {
    let root = std::env::temp_dir().join(format!("pandacode-git-lock-{}", uuid::Uuid::new_v4().simple()));
    let held = try_lock_checkouts(vec![root.clone()]).unwrap();
    assert_eq!(try_lock_checkouts(vec![root.clone()]).err().unwrap(), CHECKOUT_BUSY);
    drop(held);
    assert!(try_lock_checkouts(vec![root.clone()]).is_ok(), "free again once released");
    // A background holder blocks the try-lock the same way.
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let background = runtime.block_on(lock_checkouts(vec![root.clone()]));
    assert!(try_lock_checkouts(vec![root.clone()]).is_err());
    drop(background);
    // Scan kept for `git.discard` only: it takes a `Ctx`. `ordering.rs` shows `git.stage` and
    // `git.switchBranch` refusing a held Connect lock at once.
    let source = include_str!("../git.rs").replace("\r\n", "\n");
    let body = &source[source.find("impl Run for Discard").unwrap()..];
    let body = &body[..body.find("\n}\n").unwrap()];
    assert!(body.contains("lock_and_reserve_current_task_checkout_within("));
    assert!(body.contains("CheckoutWait::Try"));
    assert!(!body.contains("CheckoutWait::Wait"));
}

/// `git.status` reads through `status_for`, which switches the checkout's filters off with the
/// switch off. Scan kept because `Status::run` takes a `Ctx`; `ordering.rs` runs `git.stage
/// {all}` and `git.switchBranch` against a filter config, and
/// `a_pull_request_with_the_switch_off_refuses_before_its_status_runs_a_filter` runs `pull.create`.
#[test]
fn switch_off_git_refuses_unvetted_config_before_any_status() {
    let source = include_str!("../git.rs").replace("\r\n", "\n");
    let status = &source[source.find("impl Run for Status").unwrap()..];
    assert!(status[..status.find("\n}\n").unwrap()].contains("status_for(&root, trust)"));
}

/// Worktree merge/remove check for a running agent again once they hold
/// the checkout lock, since an agent may start while they wait for it. They check active own agent plus
/// any other session running or exiting in the affected checkout(s) while letting their own
/// pending exit reach the desktop helper's await/quiesce. Scan kept: both `run`s take a `Ctx`;
/// the guards themselves are run in `busy_checkouts.rs`.
#[test]
fn worktree_merge_and_remove_recheck_the_agent_after_the_checkout_lock() {
    let source = include_str!("../git.rs").replace("\r\n", "\n");
    for (method, lock, check) in [
        ("impl Run for WorktreeMerge", "lock_current_worktree_checkouts(", "crate::refuse_worktree_merge_busy(&ctx.state(), &self.session_id).await?"),
        ("impl Run for WorktreeRemove", "lock_current_worktree_checkouts(", "crate::refuse_worktree_remove_busy(&ctx.state(), &self.session_id).await?"),
    ] {
        let body = &source[source.find(method).unwrap()..];
        let body = &body[..body.find("\n}\n").unwrap()];
        let lock = body.find(lock).expect(method);
        assert!(body[..lock].contains(check), "{method} checks before the lock");
        assert!(body[lock..].contains(check), "{method} re-checks after the lock");
    }
}

/// Scan kept: the desktop command and `WorktreeMerge::run` need a `tauri::State` or a `Ctx`.
#[test]
fn worktree_merge_waits_for_exit_through_the_shared_helper() {
    let lib = include_str!("../../../lib.rs").replace("\r\n", "\n");
    let desktop = &lib[lib.find("async fn merge_worktree(").unwrap()..];
    let desktop = &desktop[..desktop.find("\n}\n").unwrap()];
    assert!(desktop.contains("merge_task_worktree(&state, session_id, workspace::Trust::Desktop).await"));
    let helper = &lib[lib.find("pub(crate) async fn merge_task_worktree(").expect("shared async merge helper")..];
    let helper = &helper[..helper.find("\n}\n").unwrap()];
    let guard = helper.find("guard_idle(").expect("shared idle checks before and after waiting");
    assert!(guard < helper.find("providers::await_exit(&session_id)").unwrap());
    assert!(helper.find(".await?;").unwrap() < helper.find("workspace::merge_worktree(").unwrap());
    assert!(helper.contains("workspace::merge_worktree(&main, &path, trust)"));
    let source = include_str!("../git.rs").replace("\r\n", "\n");
    let remote = &source[source.find("impl Run for WorktreeMerge").unwrap()..];
    let remote = &remote[..remote.find("\n}\n").unwrap()];
    assert!(remote.find("let _checkout = lock_current_worktree_checkouts(").unwrap() < remote.find("crate::merge_task_worktree(").unwrap());
    assert!(remote.contains("crate::merge_task_worktree(&ctx.state(), self.session_id, trust_of(&ctx)).await?"));
}

/// Council review: `git.discard` refuses while any agent works in the checkout (another task
/// on the same main checkout too). Its preflight shares the `files.write` check. Scan kept:
/// `Discard::run` takes a `Ctx`. `refuse_running_here` itself is run in `busy_checkouts.rs`.
#[test]
fn discard_refuses_while_any_agent_works_in_the_checkout() {
    let source = [include_str!("../git.rs"), include_str!("../git_checkout.rs")].concat().replace("\r\n", "\n");
    let body = &source[source.find("impl Run for Discard").unwrap()..];
    let body = &body[..body.find("\n}\n").unwrap()];
    assert!(!body.contains("refuse_running(&ctx"), "not only this task's agent");
    let lock = body.find("lock_and_reserve_current_task_checkout_within(").unwrap();
    assert!(body[..lock].contains("refuse_running_here_within(&ctx.state(), &root, &budget).await?"), "before the lock");
    let files = include_str!("../files_checkout.rs").replace("\r\n", "\n");
    let reserve = &files[files.find("async fn reserve_current_target_checkout").unwrap()..];
    let reserve = &reserve[..reserve.find("\n}\n").unwrap()];
    let check = reserve.find("active_agents_or_reserved_blocker(state, &roots)").unwrap();
    let wait = reserve.find("await_checkouts_exits(state, &checkouts, &roots, deadline)").unwrap();
    let atomic_reservation = reserve.find("reserve(roots.clone()).await").unwrap();
    assert!(check < wait && wait < atomic_reservation, "writes check all affected checkouts before waiting for exits and reserving them");
}

/// Round 21: `git.stage`, `git.switchBranch`, `git.commit`, `git.push` and `pull.create`
/// change or push the checkout, so like `git.discard` they refuse while any agent works or is
/// exiting in it (another task on the same main checkout too). Check before waiting on a lock.
/// Scan kept for `pull.create` only (`open_pull` takes a `Ctx`); `ordering.rs` runs the other
/// four against a running agent and a reservation with the Connect lock held.
#[test]
fn checkout_changes_refuse_while_any_agent_works_in_the_checkout() {
    let source = include_str!("../git.rs").replace("\r\n", "\n");
    let body = &source[source.find("async fn open_pull(").unwrap()..];
    let body = &body[..body.find("\n}\n").unwrap()];
    assert!(!body.contains("refuse_running(&ctx"), "not only this task's agent");
    let lock = body.find("lock_and_reserve_current_task_checkout_within(").unwrap();
    assert!(body[..lock].contains("refuse_running_here_within(&ctx.state(), &root, &budget).await?"), "before the lock");
}

/// Round 24: with no base, `pull.create` asks the base remote's HEAD first, then origin's.
/// Scan kept: `open_pull` takes a `Ctx`.
#[test]
fn pull_create_defaults_to_the_base_remotes_branch() {
    let source = include_str!("../git.rs").replace("\r\n", "\n");
    let body = &source[source.find("async fn open_pull(").unwrap()..];
    let body = &body[..body.find("\n}\n").unwrap()];
    assert!(body.find("crate::workspace::pull_base_default(&pin_root, trust)").unwrap() < body.find("crate::workspace::git_branches(&pin_root, trust)").unwrap());
}

/// Scan kept: `WorktreeCreate::run` takes a `Ctx` and wraps `create_worktree`; `create_worktree`
/// itself is also run in `git_tests.rs`.
#[test]
fn worktree_create_checks_checkout_before_the_lock_and_uses_its_busy_message() {
    let source = include_str!("../git.rs").replace("\r\n", "\n");
    let run = &source[source.find("impl Run for WorktreeCreate").unwrap()..];
    let run = &run[..run.find("\n}\n").unwrap()];
    assert!(run.contains("create_worktree(&ctx.state(), trust_of(&ctx), *self).await?"));
    let body = &source[source.find("async fn create_worktree(").unwrap()..];
    let body = &body[..body.find("\n}\n").unwrap()];
    let lock = body.find("lock_and_reserve_current_task_checkout_for(").unwrap();
    assert!(
        body[..lock].contains("refuse_worktree_create_busy_in_state_within(state, &this.session_id, &root, &budget).await?"),
        "before the lock",
    );
    assert!(body[lock..].contains("CheckoutWait::Wait"));
    assert!(body[lock..].contains("WORKTREE_CREATE_BUSY"));
    assert!(
        body[lock..].contains("session_blocker_in_state(state, &this.session_id)?")
            && body[lock..].contains("refuse_blocked_with(Some(blocker), WORKTREE_CREATE_BUSY)?"),
        "rechecks the task after waiting through Blocker::refusal while awaiting late exits",
    );
    assert!(!body[lock..].contains("Err(WORKTREE_CREATE_BUSY"), "never maps a post-lock pending exit to WORKTREE_CREATE_BUSY");
}

/// Each mutator moves both guards into its `crate::blocking` closure, so they are held while Git
/// runs. Scan kept: those closures cannot be hooked (only `git.switchBranch` takes an injectable
/// switch, checked in `connect_branch_switch_reaps_the_checkout_spare_before_git_runs`), and
/// discard, worktree create and pull create take a `Ctx`. The helper's lock, reserve, revalidate
/// order is run in `ordering.rs`.
#[test]
fn direct_git_mutators_hold_checkout_lock_and_reservation_inside_blocking() {
    let source = [include_str!("../git.rs"), include_str!("../git_checkout.rs")].concat().replace("\r\n", "\n");
    let body = |marker: &str| {
        let rest = &source[source.find(marker).unwrap()..];
        &rest[..rest.find("\n}\n").unwrap()]
    };

    for (marker, wait) in [
        ("async fn stage(", "CheckoutWait::Try"),
        ("impl Run for Discard", "CheckoutWait::Try"),
        ("async fn commit(", "CheckoutWait::Wait"),
        ("async fn push(", "CheckoutWait::Wait"),
        ("async fn switch(", "CheckoutWait::Try"),
        ("async fn create_worktree(", "CheckoutWait::Wait"),
        ("async fn open_pull(", "CheckoutWait::Wait"),
    ] {
        let fn_body = body(marker);
        let reserve = fn_body.find("lock_and_reserve_current_task_checkout_").expect(marker);
        let blocking = fn_body.find("crate::blocking(move ||").expect(marker);
        assert!(reserve < blocking, "{marker}: reserve before blocking");
        assert!(fn_body[reserve..blocking].contains(wait), "{marker}: uses {wait}");
        let block = &fn_body[blocking..];
        assert!(block.contains("let _checkout = checkout;"), "{marker}: moves checkout into blocking");
        assert!(block.contains("let _reservation = reservation;"), "{marker}: moves reservation into blocking");
    }

    // `commit` runs both git_commit and optional git_push in ONE blocking closure holding both guards.
    let commit_body = body("async fn commit(");
    assert_eq!(commit_body.matches("crate::blocking(move ||").count(), 1, "commit uses one blocking closure");
    let commit_block = &commit_body[commit_body.find("crate::blocking(move ||").unwrap()..];
    let hold_checkout = commit_block.find("let _checkout = checkout;").unwrap();
    let hold_res = commit_block.find("let _reservation = reservation;").unwrap();
    let do_commit = commit_block.find("crate::workspace::git_commit(").unwrap();
    let do_push = commit_block.find("crate::workspace::git_push(").unwrap();
    assert!(hold_checkout < do_commit && hold_res < do_commit && do_commit < do_push);

    // `open_pull` resolves base, validates repo, and pushes/opens PR in ONE blocking closure holding both guards.
    let pull_body = body("async fn open_pull(");
    let first_blocking = pull_body.find("crate::blocking(move ||").unwrap();
    let pull_block_end = first_blocking + pull_body[first_blocking..].find(".await?;").unwrap();
    let pull_block = &pull_body[first_blocking..pull_block_end];
    let hold_checkout = pull_block.find("let _checkout = checkout;").unwrap();
    let hold_res = pull_block.find("let _reservation = reservation;").unwrap();
    let default_base = pull_block.find("crate::workspace::pull_base_default(").unwrap();
    let check_repo = pull_block.find("crate::github::pull_create_repo(").unwrap();
    let open_pr = pull_block.find("crate::push_and_open_pull(").unwrap();
    assert!(hold_checkout < default_base && hold_res < default_base && default_base < check_repo && check_repo < open_pr);

    // Worktree merge/remove delegate reservation to `merge_task_worktree`/`remove_task_worktree` without double-reserving.
    for marker in ["impl Run for WorktreeMerge", "impl Run for WorktreeRemove"] {
        assert!(!body(marker).contains("reserve_idle_"), "{marker} must not double-reserve");
    }
}
