use super::test_support::Checkout;
use super::{
    active_agent_or_reserved_blocker, active_agent_or_reserved_in_state, any_checkout_busy_excluding,
    any_checkout_busy_or_reserved_excluding, any_checkout_reserved, any_operation_reserved, any_same_checkout,
    any_subtree_busy_excluding, any_subtree_busy_or_reserved_excluding, checkout_blocker_excluding, checkout_identity,
    checkout_reserved, ensure_checkouts_idle, ensure_subtrees_idle, operation_reserved, prepare_checkout_for_checks,
    prepare_task_checkout_for_checks_with, refuse_worktree_merge_busy, refuse_worktree_remove_busy, reserve_entry,
    reserve_for_test, reserve_idle_checkouts, reserve_idle_checkouts_after_publish_for_test, reserve_idle_subtrees,
    resolve_path, subtree_reserved, Blocker, Reservation, ReservationKind, ReservationOwner, ReservationScope,
    TaskChecksError, CHECKS_RUNNING, OPERATION_RUNNING, RUN_SHUTTING_DOWN,
};
use crate::{providers, AppState, RunningAgent};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

fn test_state() -> AppState {
    AppState {
        store: Arc::new(Mutex::new(crate::storage::Store::open(Path::new(":memory:")).unwrap())),
        agents: Default::default(),
        terminals: Default::default(),
        shutdown: Default::default(),
    }
}

/// A task on `checkout.root` whose worktree is the nested linked worktree.
fn worktree_task(state: &AppState, checkout: &Checkout) -> crate::storage::Session {
    let store = state.store.lock().unwrap();
    let project = store.add_project(&checkout.root).unwrap();
    let task = store.create_session(&project.id, "claude", "default", "full").unwrap();
    let sql = "UPDATE sessions SET worktree_path=?2, worktree_branch='pandacode/x' WHERE id=?1";
    store.db.execute(sql, rusqlite::params![task.id, checkout.nested.to_string_lossy()]).unwrap();
    task
}

async fn finish_exit_while_waiting<F: std::future::Future>(operation: F, pending_exit: Box<dyn std::any::Any + Send>) -> F::Output {
    tokio::pin!(operation);
    assert!(tokio::time::timeout(Duration::from_millis(200), &mut operation).await.is_err(),
        "the operation must wait for the pending exit");
    drop(pending_exit);
    tokio::time::timeout(Duration::from_secs(5), operation).await.expect("the operation must finish after the exit")
}

#[tokio::test]
async fn desktop_switch_branch_refuses_and_holds_checkout_reservations() {
    let checkout = Checkout::new();
    let state = test_state();
    let (project, task) = {
        let store = state.store.lock().unwrap();
        let project = store.add_project(&checkout.root).unwrap();
        let task = store.create_session(&project.id, "claude", "default", "ask").unwrap();
        (project, task)
    };
    let busy = reserve_idle_checkouts(&state, vec![checkout.pkg_b.clone()], "busy").await.unwrap();
    let pending = providers::hold_exit_in_cwd_for_test(&task.id, checkout.pkg_b.clone());
    for session_id in [None, Some(task.id.as_str())] {
        let refused = tokio::time::timeout(Duration::from_secs(2), crate::switch_branch(
            &state, &project.id, session_id, "next".into(), crate::workspace::Trust::Desktop,
        )).await.expect("the active reservation must refuse before waiting for the exit").unwrap_err();
        assert_eq!(refused, OPERATION_RUNNING);
    }
    drop(busy);

    let agents = state.agents.clone();
    let sibling = checkout.pkg_b.clone();
    let switched = crate::switch_branch_with(
        &state, &project.id, Some(&task.id), "next".into(), crate::workspace::Trust::Desktop,
        move |root, branch, _| {
            assert!(checkout_reserved(&agents, root));
            assert!(checkout_reserved(&agents, &sibling));
            Ok(crate::workspace::BranchList {
                current: branch.into(),
                branches: vec![branch.into()],
                default_branch: String::new(),
            })
        },
    );
    let switched = finish_exit_while_waiting(switched, pending).await.unwrap();
    assert_eq!(switched.current, "next");
    assert!(!checkout_reserved(&state.agents, &checkout.root));
}

#[cfg(unix)]
#[tokio::test]
async fn desktop_branch_switch_reaps_the_checkout_spare_before_git_runs() {
    let _serial = providers::spare_pool_test_lock().lock().await;
    let checkout = Checkout::new();
    let state = test_state();
    let project = state.store.lock().unwrap().add_project(&checkout.pkg_a).unwrap();
    let spare = format!("desktop-switch-spare-{}", uuid::Uuid::new_v4());
    let pid = providers::insert_spare_in_cwd_for_test(&spare, checkout.pkg_b.clone(), false);
    let agents = state.agents.clone();
    let spare_at_switch = spare.clone();
    let switched = crate::switch_branch_with(
        &state, &project.id, None, "next".into(), crate::workspace::Trust::Desktop,
        move |root, branch, _| {
            if !providers::process_gone_for_test(pid) || providers::has_spare_for_test(&spare_at_switch) {
                return Err("The pooled spare must exit before switching branches.".into());
            }
            assert!(checkout_reserved(&agents, root));
            Ok(crate::workspace::BranchList {
                current: branch.into(),
                branches: vec![branch.into()],
                default_branch: String::new(),
            })
        },
    ).await;
    providers::quiesce(&spare).await.unwrap();
    assert_eq!(switched.unwrap().current, "next");
}

#[tokio::test]
async fn desktop_attach_worktree_reserves_source_until_the_task_moves() {
    let checkout = Checkout::new();
    let state = test_state();
    let task = {
        let store = state.store.lock().unwrap();
        let project = store.add_project(&checkout.root).unwrap();
        store.create_session(&project.id, "claude", "default", "ask").unwrap()
    };
    let busy = reserve_idle_checkouts(&state, vec![checkout.pkg_b.clone()], "busy").await.unwrap();
    let pending = providers::hold_exit_in_cwd_for_test(&task.id, checkout.pkg_b.clone());
    let refused = tokio::time::timeout(
        Duration::from_secs(2), crate::attach_worktree_in_state(&state, &task.id, "next".into(), None, false),
    ).await.expect("the active reservation must refuse before waiting for the exit");
    assert_eq!(refused.err().as_deref(), Some(OPERATION_RUNNING));
    assert!(state.store.lock().unwrap().session(&task.id).unwrap().worktree_path.is_none());
    drop(busy);

    let (source_hold, at_creation) = tokio::sync::oneshot::channel();
    let (continue_creation, released) = std::sync::mpsc::channel();
    let agents = state.agents.clone();
    let agents_at_save = state.agents.clone();
    let source = checkout.root.clone();
    let nested = checkout.nested.clone();
    let attach = crate::attach_worktree_in_state_with(
        &state, &task.id, "next".into(), None, false,
        move |root, branch, _, _| {
            assert!(checkout_reserved(&agents, root));
            source_hold.send(()).unwrap();
            released.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(checkout_reserved(&agents, root));
            Ok(crate::workspace::Worktree { path: nested, branch: branch.into() })
        },
        move |store, sid, path, branch| {
            assert!(checkout_reserved(&agents_at_save, &source));
            let saved = store.attach_worktree(sid, path, branch)?;
            assert!(checkout_reserved(&agents_at_save, &source));
            Ok(saved)
        },
    );
    let save = async {
        at_creation.await.unwrap();
        assert!(reserve_idle_checkouts(&state, vec![checkout.root.clone()], "busy").await.is_err());
        assert!(state.store.lock().unwrap().session(&task.id).unwrap().worktree_path.is_none());
        continue_creation.send(()).unwrap();
    };
    let (saved, ()) = tokio::join!(finish_exit_while_waiting(attach, pending), save);
    let saved = saved.unwrap();
    let root = state.store.lock().unwrap().workspace_root(&task.project_id, Some(&task.id)).unwrap();
    assert_eq!(root, checkout.nested.canonicalize().unwrap());
    assert_eq!(saved.worktree_branch.as_deref(), Some("next"));
    assert!(!checkout_reserved(&state.agents, &checkout.root));
}

#[tokio::test]
async fn task_check_reservation_follows_a_move_during_exit_wait() {
    let checkout = Checkout::new();
    let state = test_state();
    let task = {
        let store = state.store.lock().unwrap();
        let project = store.add_project(&checkout.root).unwrap();
        store.create_session(&project.id, "claude", "default", "ask").unwrap()
    };
    let main = checkout.root.canonicalize().unwrap();
    let nested = checkout.nested.canonicalize().unwrap();
    let pending = providers::hold_exit_for_test(&task.id);
    let (signal_root_read, root_read) = tokio::sync::oneshot::channel();
    let mut signal_root_read = Some(signal_root_read);
    let mut resolutions = 0;
    let prepare = super::prepare_task_checkout_for_checks_with(&state, &task.id, || {
        resolutions += 1;
        let root = state.store.lock().unwrap().workspace_root(&task.project_id, Some(&task.id));
        match resolutions {
            1 => signal_root_read.take().unwrap().send(()).unwrap(),
            2 => assert!(checkout_reserved(&state.agents, &main)),
            3 => assert!(!checkout_reserved(&state.agents, &main)),
            4 => assert!(checkout_reserved(&state.agents, &nested)),
            _ => panic!("unexpected root resolution"),
        }
        std::future::ready(root)
    });
    let move_task = async {
        root_read.await.unwrap();
        state.store.lock().unwrap().attach_worktree(&task.id, &nested, "next").unwrap();
        drop(pending);
    };
    let (prepared, ()) = tokio::join!(prepare, move_task);
    let (root, reservation) = prepared.unwrap();
    assert_eq!(resolutions, 4);
    assert_eq!(root, nested);
    assert!(!checkout_reserved(&state.agents, &main));
    assert!(checkout_reserved(&state.agents, &nested));
    drop(reservation);
    assert!(!checkout_reserved(&state.agents, &nested));
}

#[tokio::test]
async fn task_checks_release_every_reservation_when_the_task_keeps_moving() {
    let checkout = Checkout::new();
    let state = test_state();
    let mut resolutions = 0;
    let result = super::prepare_task_checkout_for_checks_with(&state, "checks", || {
        resolutions += 1;
        let root = if resolutions % 2 == 1 { &checkout.root } else { &checkout.nested };
        std::future::ready(Ok(root.clone()))
    }).await;
    assert!(matches!(result, Err(super::TaskChecksError::Prepare(reason)) if reason == "This task's checkout changed while preparing checks. Try again."));
    assert_eq!(resolutions, 8);
    assert!(!checkout_reserved(&state.agents, &checkout.root));
    assert!(!checkout_reserved(&state.agents, &checkout.nested));
}

fn vendored_repo_in_nested_worktree(checkout: &Checkout) -> PathBuf {
    let dep = checkout.nested.join("vendor/dep");
    std::fs::create_dir_all(dep.join(".git")).unwrap();
    std::fs::create_dir(dep.join("sub")).unwrap();
    dep
}

#[test]
fn vendored_repo_matches_its_nested_worktree_in_both_directions() {
    let checkout = Checkout::new();
    let dep = vendored_repo_in_nested_worktree(&checkout);
    let sub = dep.join("sub");
    let nested_pkg = checkout.nested.join("pkg-a");
    std::fs::create_dir(&nested_pkg).unwrap();

    for (outer, inner, same) in [
        (&checkout.root, &dep, false),
        (&checkout.pkg_a, &sub, false),
        (&checkout.nested, &dep, true),
        (&nested_pkg, &sub, true),
    ] {
        assert_eq!(any_same_checkout(outer, std::slice::from_ref(inner)), same);
        assert_eq!(any_same_checkout(inner, std::slice::from_ref(outer)), same);
    }
}

#[test]
fn submodule_matches_its_nested_worktree_in_both_directions() {
    let checkout = Checkout::new();
    let submod = checkout.nested.join("submod");
    let gitdir = checkout.root.join(".git/worktrees/x/modules/submod");
    std::fs::create_dir(&submod).unwrap();
    std::fs::create_dir_all(gitdir).unwrap();
    std::fs::write(
        submod.join(".git"),
        "gitdir: ../../../../.git/worktrees/x/modules/submod\n",
    )
    .unwrap();

    assert!(!any_same_checkout(&checkout.root, std::slice::from_ref(&submod)));
    assert!(!any_same_checkout(&submod, std::slice::from_ref(&checkout.root)));
    assert!(any_same_checkout(&checkout.nested, std::slice::from_ref(&submod)));
    assert!(any_same_checkout(&submod, std::slice::from_ref(&checkout.nested)));
}

#[tokio::test]
async fn main_checkout_checks_skip_an_exit_in_a_nested_worktrees_vendored_repo() {
    let checkout = Checkout::new();
    let dep = vendored_repo_in_nested_worktree(&checkout);
    let state = test_state();
    let session_id = format!("nested-vendored-exit-{}", uuid::Uuid::new_v4());
    let hold = providers::hold_exit_in_cwd_for_test(&session_id, dep);
    let prepared = tokio::time::timeout(
        Duration::from_secs(2),
        prepare_checkout_for_checks(&state, "checks", &checkout.root),
    )
    .await;
    let still_pending = providers::pending_exits().iter().any(|(id, _)| id == &session_id);
    drop(hold);
    providers::await_exit(&session_id).await.unwrap();

    let _reservation = prepared.expect("main checks must skip the nested exit").unwrap();
    assert!(still_pending);
}

#[cfg(unix)]
#[tokio::test]
async fn main_checkout_checks_preserve_a_spare_in_a_nested_worktrees_vendored_repo() {
    let _serial = providers::spare_pool_test_lock().lock().await;
    let checkout = Checkout::new();
    let dep = vendored_repo_in_nested_worktree(&checkout);
    let state = test_state();
    let session_id = format!("nested-vendored-spare-{}", uuid::Uuid::new_v4());
    providers::insert_spare_in_cwd_for_test(&session_id, dep, false);

    let prepared = prepare_checkout_for_checks(&state, "checks", &checkout.root).await;
    let still_pooled = providers::has_spare_for_test(&session_id);
    providers::quiesce(&session_id).await.unwrap();

    let _reservation = prepared.unwrap();
    assert!(still_pooled);
}

#[tokio::test]
async fn subfolder_checks_refuse_agents_at_the_git_root_and_sibling_project() {
    let checkout = Checkout::new();
    let state = test_state();
    for cwd in [&checkout.root, &checkout.pkg_b] {
        let session = {
            let store = state.store.lock().unwrap();
            let project = store.add_project(cwd).unwrap();
            store.create_session(&project.id, "claude", "default", "ask").unwrap()
        };
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        state.agents.lock().unwrap().insert(session.id.clone(), RunningAgent::new(tx, Arc::default()));
        assert!(active_agent_or_reserved_in_state(&state, &checkout.pkg_a).await.unwrap());
        assert_eq!(
            prepare_checkout_for_checks(&state, "checks", &checkout.pkg_a).await.err().as_deref(),
            Some("Wait for the agent to finish first."),
        );
        state.agents.lock().unwrap().remove(&session.id);
    }
}

#[tokio::test]
async fn subfolder_checks_refuse_a_sibling_reservation_before_waiting_for_exit() {
    let checkout = Checkout::new();
    let state = test_state();
    let reservation = reserve_idle_checkouts(&state, vec![checkout.pkg_b.clone()], "busy")
        .await
        .unwrap();
    let session_id = format!("reserved-checks-{}", uuid::Uuid::new_v4());
    let hold = providers::hold_exit_for_test(&session_id);
    let prepared = tokio::time::timeout(
        Duration::from_secs(2),
        prepare_checkout_for_checks(&state, &session_id, &checkout.pkg_a),
    )
    .await;
    drop(hold);
    providers::await_exit(&session_id).await.unwrap();

    assert_eq!(
        prepared.expect("reservation must be checked before waiting for exit").err().as_deref(),
        Some(OPERATION_RUNNING),
    );
    assert!(checkout_reserved(&state.agents, &checkout.pkg_b));
    drop(reservation);
}

#[tokio::test]
async fn sibling_subfolder_reservations_conflict_but_nested_worktrees_are_independent() {
    let checkout = Checkout::new();
    let state = test_state();
    let reserve =
        |path: &Path| reserve_idle_checkouts(&state, vec![path.to_path_buf()], "busy");
    let first = reserve(&checkout.pkg_a).await.unwrap();
    assert!(reserve(&checkout.pkg_b).await.is_err());
    assert!(reserve(&checkout.root).await.is_err());
    assert!(reserve(&checkout.nested).await.is_ok());
    drop(first);
    assert!(reserve(&checkout.pkg_b).await.is_ok());
}

#[tokio::test]
async fn checkout_checks_and_patient_wait_skip_a_nested_linked_worktree_exit() {
    let checkout = Checkout::new();
    let state = test_state();
    let session_id = format!("nested-exit-{}", uuid::Uuid::new_v4());
    let hold = providers::hold_exit_in_cwd_for_test(&session_id, checkout.nested.clone());
    let cap = Duration::from_secs(2);
    let waited = tokio::time::timeout(
        cap,
        providers::await_exits_in_checkout_patiently(&checkout.root),
    )
    .await;
    let prepared = tokio::time::timeout(
        cap,
        prepare_checkout_for_checks(&state, "checks", &checkout.root),
    )
    .await;
    let report = if let Ok(Ok(reservation)) = prepared {
        Some(
            tokio::time::timeout(
                cap,
                crate::checks::turn_report_after_exit_guarded(
                    "checks",
                    checkout.root.clone(),
                    reservation,
                ),
            )
            .await,
        )
    } else {
        None
    };
    drop(hold);
    providers::await_exit(&session_id).await.unwrap();

    waited
        .expect("patient checkout wait must skip the nested exit")
        .unwrap();
    let report = report
        .expect("prepare must skip the nested exit")
        .expect("guarded checks must skip the nested exit");
    assert!(report["reason"].as_str().unwrap().contains("no fast check"));
}

#[cfg(unix)]
#[tokio::test]
async fn subfolder_checks_keep_pooled_sibling_and_nested_worktree_spares() {
    let _serial = providers::spare_pool_test_lock().lock().await;
    let checkout = Checkout::new();
    let state = test_state();
    let sibling = format!("checkout-sibling-spare-{}", uuid::Uuid::new_v4());
    let nested = format!("checkout-nested-spare-{}", uuid::Uuid::new_v4());
    let pid = providers::insert_spare_in_cwd_for_test(&sibling, checkout.pkg_b.clone(), false);
    providers::insert_spare_in_cwd_for_test(&nested, checkout.nested.clone(), true);

    let reservation = prepare_checkout_for_checks(&state, "checks", &checkout.pkg_a).await;
    let sibling_pooled =
        providers::has_spare_for_test(&sibling) && !providers::process_gone_for_test(pid);
    let nested_pooled = providers::has_spare_for_test(&nested);
    // A starting spare in the checked checkout is not refused either.
    let spare_start_allowed = !any_operation_reserved(&checkout.pkg_b);
    providers::quiesce(&sibling).await.unwrap();
    providers::quiesce(&nested).await.unwrap();

    let _reservation = reservation.unwrap();
    assert!(sibling_pooled, "a Turn check leaves pooled spares alone");
    assert!(nested_pooled, "the nested worktree's spare belongs to another checkout");
    assert!(spare_start_allowed, "a Turn check never makes a spare start skip");
}

/// Regression: a Turn check's reservation once refused every launch in its checkout for up to
/// two minutes with "A worktree operation is in progress". Launches go ahead beside a check;
/// real worktree operations still refuse while it runs, and still refuse launches themselves.
#[tokio::test]
async fn a_turn_check_never_refuses_a_launch_but_still_excludes_worktree_operations() {
    let checkout = Checkout::new();
    let state = test_state();
    let task = {
        let store = state.store.lock().unwrap();
        let project = store.add_project(&checkout.pkg_a).unwrap();
        store.create_session(&project.id, "codex", "default", "ask").unwrap()
    };
    let launch = |state: &AppState| {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let prepared = crate::prepare_task_run(
            state,
            task.id.clone(),
            Some("Next message".into()),
            Vec::new(),
            tx,
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
        )
        .map(|_| ());
        // Admission reconciles the task once its run is gone, so the next launch is fresh.
        state.agents.lock().unwrap().remove(&task.id);
        prepared
    };

    let check = prepare_checkout_for_checks(&state, "checks", &checkout.pkg_a).await.unwrap();
    assert!(checkout_reserved(&state.agents, &checkout.pkg_b), "the check still holds its checkout");
    assert!(!operation_reserved(&state.agents, &checkout.pkg_a));
    assert!(!any_operation_reserved(&checkout.pkg_a));
    assert_eq!(launch(&state), Ok(()), "a send during a Turn check goes through");
    assert_eq!(
        reserve_idle_checkouts(&state, vec![checkout.pkg_b.clone()], "busy").await.err().as_deref(),
        Some(CHECKS_RUNNING),
        "a worktree operation still waits for the check, and says it is a check",
    );
    assert!(reserve_idle_subtrees(&state, vec![checkout.root.clone()], "busy").await.is_err());
    drop(check);

    let operation = reserve_idle_checkouts(&state, vec![checkout.pkg_b.clone()], "busy").await.unwrap();
    assert!(operation_reserved(&state.agents, &checkout.pkg_a));
    assert!(any_operation_reserved(&checkout.pkg_a));
    assert_eq!(
        launch(&state).err().as_deref(),
        Some(OPERATION_RUNNING),
    );
    drop(operation);
    assert_eq!(launch(&state), Ok(()));
}

#[test]
fn global_reservation_lookup_covers_every_owner_until_release() {
    let base = std::env::temp_dir().join(format!("pandacode-checkout-reservations-{}", uuid::Uuid::new_v4()));
    let checkout = base.join("checkout");
    let first = reserve_for_test(vec![checkout.clone()]);
    let second = reserve_for_test(vec![checkout.clone()]);
    assert!(any_checkout_reserved(&checkout));
    assert!(any_checkout_reserved(&checkout.join("src")));
    assert!(any_checkout_reserved(&base));
    assert!(!any_checkout_reserved(&base.join("sibling")));
    assert!(!checkout_reserved(&crate::Agents::default(), &checkout));
    drop(first);
    assert!(any_checkout_reserved(&checkout));
    drop(second);
    assert!(!any_checkout_reserved(&checkout));
}

#[test]
fn nested_linked_worktrees_are_their_own_checkouts() {
    let base = std::env::temp_dir().join(format!("pandacode-checkout-nested-{}", uuid::Uuid::new_v4().simple()));
    let main = base.join("main");
    let nested = main.join(".claude").join("worktrees").join("x");
    let admin = main.join(".git").join("worktrees").join("x");
    for dir in [admin.clone(), main.join("src"), nested.join("src")] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(admin.join("commondir"), "../..\n").unwrap();
    std::fs::write(nested.join(".git"), "gitdir: ../../../.git/worktrees/x\n").unwrap();
    assert!(any_same_checkout(&main, std::slice::from_ref(&main)));
    assert!(any_same_checkout(&main, &[main.join("src")]), "a plain subfolder is the same checkout");
    assert!(!any_same_checkout(&main, std::slice::from_ref(&nested)), "a nested worktree is another checkout");
    assert!(!any_same_checkout(&main, &[nested.join("src")]));
    assert!(any_same_checkout(&nested, &[nested.join("src")]), "the nested worktree still matches itself");
    assert!(!any_same_checkout(&nested, std::slice::from_ref(&main)));
    assert!(any_same_checkout(&base, std::slice::from_ref(&nested)), "a plain folder counts every repository inside it");
    let agents = crate::Agents::default();
    let other_agents = crate::Agents::default();
    let owner = ReservationOwner::Agents(std::sync::Arc::as_ptr(&agents) as usize);
    let reserve_scoped = |path, scope| reserve_entry(owner, vec![path], scope, ReservationKind::Operation, "busy")
        .map(|token| Reservation { token });
    let reserve = |path| reserve_scoped(path, ReservationScope::Checkout);
    let reservation = reserve(main.clone()).unwrap();
    for overlap in [main.clone(), main.join("src"), base.clone()] {
        assert!(checkout_reserved(&agents, &overlap));
        assert!(reserve(overlap).is_err());
    }
    assert!(!checkout_reserved(&other_agents, &main));
    assert!(!any_checkout_reserved(&nested));
    let sibling = base.join("sibling");
    for independent in [&nested, &sibling] {
        assert!(!checkout_reserved(&agents, independent));
        let _independent = reserve(independent.to_path_buf()).unwrap();
    }
    drop(reservation);
    assert!(!checkout_reserved(&agents, &main));
    let sub_reservation = reserve(main.join("src")).unwrap();
    assert!(checkout_reserved(&agents, &main));
    drop(sub_reservation);
    let nested_reservation = reserve(nested.clone()).unwrap();
    assert!(!checkout_reserved(&agents, &main));
    assert!(reserve_scoped(main.clone(), ReservationScope::Subtree).is_err());
    drop(nested_reservation);
    let subtree = reserve_scoped(main.clone(), ReservationScope::Subtree).unwrap();
    assert!(checkout_reserved(&agents, &nested));
    assert!(any_checkout_reserved(&nested));
    assert!(reserve(nested.clone()).is_err());
    assert!(ReservationScope::Subtree.any_busy_path(&main, std::slice::from_ref(&nested)));
    assert!(!ReservationScope::Subtree.any_busy_path(&main, std::slice::from_ref(&base)));
    drop(subtree);
    assert!(!any_checkout_reserved(&nested));
    // Without its `.git` (mid-recreation) the folder is just part of the main checkout again.
    std::fs::remove_file(nested.join(".git")).unwrap();
    assert!(any_same_checkout(&main, std::slice::from_ref(&nested)));
    std::fs::remove_dir_all(&nested).unwrap();
    assert_eq!(checkout_identity(&nested), resolve_path(&nested));
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn parent_segments_out_of_a_nested_worktree_keep_the_main_checkout_busy() {
    let base = std::env::temp_dir().join(format!("pandacode-checkout-dotdot-{}", uuid::Uuid::new_v4().simple()));
    let main = base.join("main");
    let nested = main.join(".claude").join("worktrees").join("x");
    let admin = main.join(".git").join("worktrees").join("x");
    for dir in [admin.clone(), nested.join("src")] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(admin.join("commondir"), "../..\n").unwrap();
    std::fs::write(nested.join(".git"), "gitdir: ../../../.git/worktrees/x\n").unwrap();
    assert!(!any_same_checkout(&main, std::slice::from_ref(&nested)), "the nested worktree itself is another checkout");
    // Each names a folder of the main checkout, though its spelling passes through `x`.
    for other in [nested.join(".."), nested.join("..").join(".."), nested.join("..").join("missing"), nested.join("src").join("..").join("..")] {
        assert!(any_same_checkout(&main, std::slice::from_ref(&other)), "{} is in the main checkout", other.display());
    }
    // A `..` that stays inside the nested worktree is still that worktree's.
    assert!(!any_same_checkout(&main, &[nested.join("src").join("..")]));
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn nested_submodules_and_vendored_repositories_keep_the_checkout_busy() {
    let base = std::env::temp_dir().join(format!("pandacode-checkout-submodule-{}", uuid::Uuid::new_v4().simple()));
    let main = base.join("main");
    let submodule = main.join("vendor").join("sub");
    let vendored = main.join("third_party").join("lib");
    for dir in [main.join(".git").join("modules").join("sub"), submodule.join("src"), vendored.join(".git"), vendored.join("src")] {
        std::fs::create_dir_all(dir).unwrap();
    }
    // A submodule's gitfile leads to `.git/modules/<name>`, which has no `commondir`.
    std::fs::write(submodule.join(".git"), "gitdir: ../../.git/modules/sub\n").unwrap();
    assert!(any_same_checkout(&main, std::slice::from_ref(&submodule)), "a submodule is part of the checkout");
    assert!(any_same_checkout(&main, &[submodule.join("src")]));
    assert!(any_same_checkout(&main, std::slice::from_ref(&vendored)), "a vendored `.git` folder is part of the checkout");
    assert!(any_same_checkout(&main, &[vendored.join("src")]));
    assert!(
        any_same_checkout(&submodule, std::slice::from_ref(&main)),
        "the superproject can write to the submodule"
    );
    assert!(any_same_checkout(&vendored, std::slice::from_ref(&main)));
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn same_checkout_matches_canonical_nested_and_deleted_roots_only() {
    let base = std::env::temp_dir().join(format!("pandacode-checkout-busy-{}", uuid::Uuid::new_v4().simple()));
    let root = base.join("repo");
    let nested = root.join("sub");
    let sibling = base.join("repo-worktrees").join("pandacode-x");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::create_dir_all(&sibling).unwrap();
    assert!(!any_same_checkout(&root, &[]));
    assert!(any_same_checkout(&root, std::slice::from_ref(&root)));
    assert!(any_same_checkout(&root, &[root.join(".")]));
    assert!(any_same_checkout(&root, std::slice::from_ref(&nested)), "a working folder inside the checkout");
    assert!(!any_same_checkout(&root, std::slice::from_ref(&sibling)), "a sibling worktree is another checkout");
    assert!(!any_same_checkout(&nested, std::slice::from_ref(&root)), "a parent folder is not inside the root");
    let canonical_root = root.canonicalize().unwrap();
    let canonical_nested: PathBuf = canonical_root.join("sub");
    std::fs::remove_dir_all(&root).unwrap();
    assert!(any_same_checkout(&root, std::slice::from_ref(&canonical_root)), "a deleted root still matches");
    assert!(any_same_checkout(&root, &[canonical_nested]));
    assert!(!any_same_checkout(&root, &[sibling]));
    let _ = std::fs::remove_dir_all(base);
}

#[tokio::test]
async fn busy_or_reserved_helpers_and_subtree_reserved_match_active_reservations() {
    let checkout = Checkout::new();
    let state = test_state();

    assert!(!subtree_reserved(&state.agents, &checkout.root));
    assert!(!any_checkout_busy_or_reserved_excluding(&state, std::slice::from_ref(&checkout.pkg_a), None).await.unwrap());
    assert!(!any_subtree_busy_or_reserved_excluding(&state, std::slice::from_ref(&checkout.root), None).await.unwrap());

    let main_res = reserve_idle_checkouts(&state, vec![checkout.pkg_a.clone()], "busy").await.unwrap();
    // `any_*_busy_excluding` stays blind to reservations so `ensure_*_idle` does not trip on its own reservation.
    assert!(!any_checkout_busy_excluding(&state, std::slice::from_ref(&checkout.pkg_b), None).await.unwrap());
    assert!(!any_subtree_busy_excluding(&state, std::slice::from_ref(&checkout.root), None).await.unwrap());
    assert!(any_checkout_busy_or_reserved_excluding(&state, std::slice::from_ref(&checkout.pkg_a), None).await.unwrap());
    assert!(any_checkout_busy_or_reserved_excluding(&state, std::slice::from_ref(&checkout.pkg_b), None).await.unwrap());
    assert!(any_checkout_busy_or_reserved_excluding(&state, std::slice::from_ref(&checkout.root), None).await.unwrap());
    assert!(!any_checkout_busy_or_reserved_excluding(&state, std::slice::from_ref(&checkout.nested), None).await.unwrap());
    assert!(subtree_reserved(&state.agents, &checkout.root));
    assert!(!subtree_reserved(&state.agents, &checkout.nested));
    assert!(any_subtree_busy_or_reserved_excluding(&state, std::slice::from_ref(&checkout.root), None).await.unwrap());
    assert!(!any_subtree_busy_or_reserved_excluding(&state, std::slice::from_ref(&checkout.nested), None).await.unwrap());
    drop(main_res);

    // A checkout reservation on a nested linked worktree does not conflict with main's checkout,
    // but DOES conflict with main's subtree.
    let nested_res = reserve_idle_checkouts(&state, vec![checkout.nested.clone()], "busy").await.unwrap();
    assert!(!checkout_reserved(&state.agents, &checkout.root));
    assert!(!any_checkout_busy_or_reserved_excluding(&state, std::slice::from_ref(&checkout.root), None).await.unwrap());
    assert!(subtree_reserved(&state.agents, &checkout.root));
    assert!(any_subtree_busy_or_reserved_excluding(&state, std::slice::from_ref(&checkout.root), None).await.unwrap());
    drop(nested_res);

    // A subtree reservation on main overlaps both main and its nested linked worktree.
    let subtree_res = reserve_idle_subtrees(&state, vec![checkout.root.clone()], "busy").await.unwrap();
    assert!(subtree_reserved(&state.agents, &checkout.nested));
    assert!(any_checkout_busy_or_reserved_excluding(&state, std::slice::from_ref(&checkout.nested), None).await.unwrap());
    assert!(any_subtree_busy_or_reserved_excluding(&state, std::slice::from_ref(&checkout.nested), None).await.unwrap());
    assert!(!any_subtree_busy_excluding(&state, std::slice::from_ref(&checkout.nested), None).await.unwrap());
    drop(subtree_res);

    assert!(!subtree_reserved(&state.agents, &checkout.root));
    assert!(!any_checkout_busy_or_reserved_excluding(&state, std::slice::from_ref(&checkout.pkg_a), None).await.unwrap());
    assert!(!any_subtree_busy_or_reserved_excluding(&state, std::slice::from_ref(&checkout.root), None).await.unwrap());
}

#[tokio::test]
async fn worktree_pre_quiesce_guards_refuse_active_reservations() {
    let checkout = Checkout::new();
    let state = test_state();
    let session = worktree_task(&state, &checkout);

    assert!(refuse_worktree_merge_busy(&state, &session.id).await.is_ok());
    assert!(refuse_worktree_remove_busy(&state, &session.id).await.is_ok());

    // Main-checkout reservation blocks merge (touches main + worktree), not worktree removal.
    let main_res = reserve_idle_checkouts(&state, vec![checkout.pkg_a.clone()], "busy").await.unwrap();
    assert!(refuse_worktree_merge_busy(&state, &session.id).await.is_err());
    assert!(refuse_worktree_remove_busy(&state, &session.id).await.is_ok());
    drop(main_res);

    // Worktree checkout reservation blocks both merge and removal.
    let wt_res = reserve_idle_checkouts(&state, vec![checkout.nested.clone()], "busy").await.unwrap();
    assert!(refuse_worktree_merge_busy(&state, &session.id).await.is_err());
    assert!(refuse_worktree_remove_busy(&state, &session.id).await.is_err());
    drop(wt_res);

    // A reservation inside the worktree folder blocks removal via subtree check.
    let inner = checkout.nested.join("inner");
    std::fs::create_dir(&inner).unwrap();
    let inner_res = reserve_idle_checkouts(&state, vec![inner], "busy").await.unwrap();
    assert!(refuse_worktree_remove_busy(&state, &session.id).await.is_err());
    drop(inner_res);

    // An enclosing subtree reservation blocks both merge and removal.
    let subtree_res = reserve_idle_subtrees(&state, vec![checkout.root.clone()], "busy").await.unwrap();
    assert!(refuse_worktree_merge_busy(&state, &session.id).await.is_err());
    assert!(refuse_worktree_remove_busy(&state, &session.id).await.is_err());
    drop(subtree_res);

    assert!(refuse_worktree_merge_busy(&state, &session.id).await.is_ok());
    assert!(refuse_worktree_remove_busy(&state, &session.id).await.is_ok());
}

/// R61: other sessions' pending exits (retiring runs, starting spares) are awaited, not refused.
#[tokio::test]
async fn worktree_merge_waits_patiently_for_other_sessions_exits() {
    let (checkout, state) = (Checkout::new(), test_state());
    let task = worktree_task(&state, &checkout);
    for cwd in [&checkout.pkg_a, &checkout.nested] {
        let hold = providers::hold_exit_in_cwd_for_test(&format!("merge-exit-{}", uuid::Uuid::new_v4()), cwd.clone());
        finish_exit_while_waiting(refuse_worktree_merge_busy(&state, &task.id), hold).await.unwrap();
    }
}

/// A sibling exit slower than `EXIT_HARD_CAP` refuses the merge with `RUN_SHUTTING_DOWN`, the
/// answer of every exit wait, within that one cap: not the merge's "wait for the agent", since
/// the agent has already finished. The clock pauses only once the merge is waiting on the exit
/// (`crate::blocking` runs on Tauri's runtime, which a paused clock does not wait for).
#[tokio::test]
async fn worktree_merge_names_a_slow_exit_run_shutting_down_within_one_cap() {
    let (checkout, state) = (Checkout::new(), test_state());
    let task = worktree_task(&state, &checkout);
    let id = format!("merge-timeout-{}", uuid::Uuid::new_v4());
    let hold = providers::hold_exit_in_cwd_for_test(&id, checkout.nested.clone());
    let started = tokio::time::Instant::now();
    let merge = refuse_worktree_merge_busy(&state, &task.id);
    tokio::pin!(merge);
    assert!(
        tokio::time::timeout(Duration::from_millis(100), &mut merge).await.is_err(),
        "the merge waits for the exit"
    );

    tokio::time::pause();
    let result = merge.await;
    let elapsed = started.elapsed();
    tokio::time::resume();
    assert_eq!(result.err().as_deref(), Some(RUN_SHUTTING_DOWN));
    assert!(
        (providers::EXIT_HARD_CAP..providers::EXIT_HARD_CAP * 3 / 2).contains(&elapsed),
        "one exit timeout, waited {elapsed:?}"
    );

    drop(hold);
    providers::await_exit_patiently(&id).await.unwrap();
    assert!(refuse_worktree_merge_busy(&state, &task.id).await.is_ok());
}

/// One exit-wait timer in `checkout_busy.rs` (`await_exits_until_deadline`, also wrapped by
/// `await_exits_within_budget`) bounds every exit wait a change makes and answers
/// `RUN_SHUTTING_DOWN`; no caller maps a timed-out exit to its own busy message.
#[test]
fn every_exit_wait_timeout_in_checkout_busy_is_run_shutting_down() {
    let source = [include_str!("checkout_busy.rs"), include_str!("checkout_busy/guards.rs")]
        .concat()
        .replace("\r\n", "\n");
    assert_eq!(
        source.matches("tokio::time::timeout").count(),
        1,
        "only await_exits_until_deadline invokes a Tokio timeout"
    );
    let helper = &source[source.find("async fn await_exits_until_deadline").unwrap()..];
    let helper = &helper[..helper.find("\n}\n").unwrap()];
    assert!(helper.contains("tokio::time::timeout_at(deadline, wait)"));
    assert!(helper.contains(".map_err(|_| RUN_SHUTTING_DOWN.to_owned())?"));
    let budget = &source[source.find("async fn await_exits_within_budget").unwrap()..];
    let budget = &budget[..budget.find("\n}\n").unwrap()];
    assert!(budget.contains("await_exits_until_deadline(deadline, wait).await"));
    assert!(!source.contains("map_err(|_| BUSY"), "a timed-out exit is never the caller's agent message");
}

/// The post-quiesce checks refuse a pending exit with `RUN_SHUTTING_DOWN` (the run is over, so
/// the caller's "wait for the agent" message would send the user looking for one), keep that
/// message for a live run, and never trip on the caller's own reservation.
#[tokio::test]
async fn idle_checks_name_a_pending_exit_run_shutting_down_and_a_live_run_with_the_callers_message() {
    const BUSY: &str = "Wait for the agent to finish before merging its worktree.";
    let checkout = Checkout::new();
    let state = test_state();
    let root = std::slice::from_ref(&checkout.root);

    let own = reserve_idle_checkouts(&state, vec![checkout.pkg_b.clone()], BUSY).await.unwrap();
    assert!(ensure_checkouts_idle(&state, std::slice::from_ref(&checkout.pkg_a), BUSY).await.is_ok());
    drop(own);
    let own_subtree = reserve_idle_subtrees(&state, vec![checkout.root.clone()], BUSY).await.unwrap();
    assert!(ensure_subtrees_idle(&state, root, BUSY).await.is_ok());
    drop(own_subtree);

    let id = format!("idle-exit-{}", uuid::Uuid::new_v4());
    let hold = providers::hold_exit_in_cwd_for_test(&id, checkout.nested.clone());
    assert_eq!(ensure_subtrees_idle(&state, root, BUSY).await.err().as_deref(), Some(RUN_SHUTTING_DOWN));
    assert!(
        ensure_checkouts_idle(&state, root, BUSY).await.is_ok(),
        "the nested linked worktree is another checkout"
    );
    assert_eq!(
        ensure_checkouts_idle(&state, std::slice::from_ref(&checkout.nested), BUSY).await.err().as_deref(),
        Some(RUN_SHUTTING_DOWN)
    );
    drop(hold);
    providers::await_exit(&id).await.unwrap();

    let task = worktree_task(&state, &checkout);
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    state.agents.lock().unwrap().insert(task.id.clone(), RunningAgent::new(tx, Arc::default()));
    assert_eq!(ensure_subtrees_idle(&state, root, BUSY).await.err().as_deref(), Some(BUSY), "a live run keeps the caller's message");
    assert_eq!(
        ensure_checkouts_idle(&state, std::slice::from_ref(&checkout.nested), BUSY).await.err().as_deref(),
        Some(BUSY)
    );
    state.agents.lock().unwrap().remove(&task.id);
    assert!(ensure_subtrees_idle(&state, root, BUSY).await.is_ok());
}

/// Review R59: two Turn checks in one checkout (a sibling's, or a previous check) once refused each
/// other as if an agent ran. They share the checkout; each releases only its own hold, and
/// operations still wait for every check, and checks for every operation.
#[tokio::test]
async fn turn_checks_share_a_checkout_and_still_exclude_operations_both_ways() {
    let checkout = Checkout::new();
    let state = test_state();
    let first = prepare_checkout_for_checks(&state, "checks-a", &checkout.pkg_a).await.unwrap();
    let second = prepare_checkout_for_checks(&state, "checks-b", &checkout.pkg_b).await.expect("a sibling check shares");
    let third = prepare_checkout_for_checks(&state, "checks-a", &checkout.pkg_a).await.expect("a repeat check shares");
    let operation = || reserve_idle_checkouts(&state, vec![checkout.root.clone()], "busy");
    assert_eq!(operation().await.err().as_deref(), Some(CHECKS_RUNNING));
    assert_eq!(reserve_idle_subtrees(&state, vec![checkout.root.clone()], "busy").await.err().as_deref(), Some(CHECKS_RUNNING));
    drop(first);
    drop(third);
    assert!(checkout_reserved(&state.agents, &checkout.root), "the remaining check still holds the checkout");
    assert_eq!(operation().await.err().as_deref(), Some(CHECKS_RUNNING));
    drop(second);
    assert!(!checkout_reserved(&state.agents, &checkout.root), "every check released its own hold");

    let held = operation().await.unwrap();
    assert_eq!(
        prepare_checkout_for_checks(&state, "checks-a", &checkout.pkg_a).await.err().as_deref(),
        Some(OPERATION_RUNNING),
        "an operation still refuses a check",
    );
    drop(held);
    drop(prepare_checkout_for_checks(&state, "checks-a", &checkout.pkg_a).await.unwrap());
}

#[tokio::test]
async fn turn_check_reservation_names_an_operation_acquired_during_preparation() {
    let checkout = Checkout::new();
    let state = test_state();
    let held = reserve_idle_checkouts(&state, vec![checkout.pkg_b.clone()], "busy").await.unwrap();
    let result = super::reserve_idle(
        &state,
        vec![checkout.pkg_a.clone()],
        ReservationScope::Checkout,
        ReservationKind::Check,
        "Wait for the agent to finish first.",
    )
    .await;
    assert_eq!(result.err().as_deref(), Some(OPERATION_RUNNING));
    drop(held);
}

#[tokio::test]
async fn turn_check_reservation_names_an_exit_registered_during_preparation() {
    let checkout = Checkout::new();
    let state = test_state();
    let id = format!("checks-exiting-{}", uuid::Uuid::new_v4());
    let hold = providers::hold_exit_in_cwd_for_test(&id, checkout.pkg_b.clone());
    let result = super::reserve_idle(
        &state,
        vec![checkout.pkg_a.clone()],
        ReservationScope::Checkout,
        ReservationKind::Check,
        "Wait for the agent to finish first.",
    )
    .await;
    drop(hold);
    assert_eq!(result.err().as_deref(), Some(RUN_SHUTTING_DOWN));
}

/// Refusals name Turn checks only when they alone hold the checkout: an agent working there keeps
/// the agent message, and a worktree operation names itself.
#[tokio::test]
async fn refusals_name_turn_checks_only_when_nothing_else_holds_the_checkout() {
    let checkout = Checkout::new();
    let state = test_state();
    let task = worktree_task(&state, &checkout);
    let sibling = {
        let store = state.store.lock().unwrap();
        let project = store.add_project(&checkout.pkg_b).unwrap();
        store.create_session(&project.id, "claude", "default", "ask").unwrap()
    };
    let roots = [checkout.pkg_a.clone()];
    assert_eq!(checkout_blocker_excluding(&state, &roots, None).await.unwrap(), None);

    let check = prepare_checkout_for_checks(&state, "checks", &checkout.nested).await.unwrap();
    assert_eq!(active_agent_or_reserved_blocker(&state, &checkout.nested).await.unwrap(), Some(Blocker::Checks));
    assert_eq!(refuse_worktree_merge_busy(&state, &task.id).await.err().as_deref(), Some(CHECKS_RUNNING));
    assert_eq!(refuse_worktree_remove_busy(&state, &task.id).await.err().as_deref(), Some(CHECKS_RUNNING));
    drop(check);

    let check = prepare_checkout_for_checks(&state, "checks", &checkout.pkg_a).await.unwrap();
    assert_eq!(checkout_blocker_excluding(&state, &roots, None).await.unwrap(), Some(Blocker::Checks));
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    state.agents.lock().unwrap().insert(sibling.id.clone(), RunningAgent::new(tx, Arc::default()));
    assert_eq!(checkout_blocker_excluding(&state, &roots, None).await.unwrap(), Some(Blocker::Agent));
    assert_eq!(
        refuse_worktree_merge_busy(&state, &task.id).await.err().as_deref(),
        Some("Wait for the agent to finish before merging its worktree."),
    );
    state.agents.lock().unwrap().remove(&sibling.id);
    drop(check);

    let operation = reserve_idle_checkouts(&state, roots.to_vec(), "busy").await.unwrap();
    assert_eq!(checkout_blocker_excluding(&state, &roots, None).await.unwrap(), Some(Blocker::Operation));
    assert_eq!(Blocker::Operation.refusal("agent"), OPERATION_RUNNING);
    assert_eq!(Blocker::Agent.refusal("agent"), "agent");
    assert_eq!(Blocker::Checks.refusal("agent"), CHECKS_RUNNING);
    drop(operation);
    assert_eq!(checkout_blocker_excluding(&state, &roots, None).await.unwrap(), None);
}

#[tokio::test]
async fn recreate_task_worktree_uses_blocker_specific_refusals() {
    const RECREATE_BUSY: &str = "Stop the agent before recreating its worktree.";
    let checkout = Checkout::new();
    let state = test_state();
    let task = worktree_task(&state, &checkout);
    let sibling = {
        let store = state.store.lock().unwrap();
        let project = store.add_project(&checkout.nested).unwrap();
        store.create_session(&project.id, "claude", "default", "ask").unwrap()
    };

    // Only Turn checks hold the worktree -> CHECKS_RUNNING.
    let check = prepare_checkout_for_checks(&state, "checks", &checkout.nested).await.unwrap();
    assert_eq!(
        crate::recreate_task_worktree(&state, task.id.clone()).await.err().as_deref(),
        Some(CHECKS_RUNNING),
    );

    // A live sibling agent in the worktree (even alongside Turn checks) keeps the agent wording.
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    state.agents.lock().unwrap().insert(sibling.id.clone(), RunningAgent::new(tx, Arc::default()));
    assert_eq!(
        crate::recreate_task_worktree(&state, task.id.clone()).await.err().as_deref(),
        Some(RECREATE_BUSY),
    );
    drop(check);
    assert_eq!(
        crate::recreate_task_worktree(&state, task.id.clone()).await.err().as_deref(),
        Some(RECREATE_BUSY),
    );
    state.agents.lock().unwrap().remove(&sibling.id);

    // Another session shutting down in the worktree -> RUN_SHUTTING_DOWN.
    let exiting_id = format!("recreate-exiting-{}", uuid::Uuid::new_v4());
    let hold = providers::hold_exit_in_cwd_for_test(&exiting_id, checkout.nested.clone());
    assert_eq!(
        crate::recreate_task_worktree(&state, task.id.clone()).await.err().as_deref(),
        Some(RUN_SHUTTING_DOWN),
    );
    drop(hold);
    providers::await_exit(&exiting_id).await.unwrap();

    // An active operation holding the worktree -> OPERATION_RUNNING.
    let operation = reserve_idle_checkouts(&state, vec![checkout.nested.clone()], "busy").await.unwrap();
    assert_eq!(
        crate::recreate_task_worktree(&state, task.id.clone()).await.err().as_deref(),
        Some(OPERATION_RUNNING),
    );
    drop(operation);

    // The task's own live agent -> RECREATE_BUSY.
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    state.agents.lock().unwrap().insert(task.id.clone(), RunningAgent::new(tx, Arc::default()));
    assert_eq!(
        crate::recreate_task_worktree(&state, task.id.clone()).await.err().as_deref(),
        Some(RECREATE_BUSY),
    );
    state.agents.lock().unwrap().remove(&task.id);
}

#[tokio::test]
async fn operation_reservation_names_operation_exiting_checks_and_agent() {
    const AGENT_BUSY: &str = "Wait for the agent first.";
    let checkout = Checkout::new();
    let state = test_state();
    let task = {
        let store = state.store.lock().unwrap();
        let project = store.add_project(&checkout.pkg_a).unwrap();
        store.create_session(&project.id, "claude", "default", "ask").unwrap()
    };

    // Overlapping Operation -> OPERATION_RUNNING.
    let op = reserve_idle_checkouts(&state, vec![checkout.pkg_b.clone()], "other").await.unwrap();
    assert_eq!(
        reserve_idle_checkouts(&state, vec![checkout.pkg_a.clone()], AGENT_BUSY).await.err().as_deref(),
        Some(OPERATION_RUNNING),
    );
    assert_eq!(
        reserve_idle_subtrees(&state, vec![checkout.root.clone()], AGENT_BUSY).await.err().as_deref(),
        Some(OPERATION_RUNNING),
    );
    drop(op);

    // Overlapping Check -> CHECKS_RUNNING.
    let check = prepare_checkout_for_checks(&state, "checks", &checkout.pkg_b).await.unwrap();
    assert_eq!(
        reserve_idle_checkouts(&state, vec![checkout.pkg_a.clone()], AGENT_BUSY).await.err().as_deref(),
        Some(CHECKS_RUNNING),
    );
    assert_eq!(
        reserve_idle_subtrees(&state, vec![checkout.root.clone()], AGENT_BUSY).await.err().as_deref(),
        Some(CHECKS_RUNNING),
    );
    drop(check);

    // Pending exit -> RUN_SHUTTING_DOWN.
    let exiting_id = format!("op-reserve-exit-{}", uuid::Uuid::new_v4());
    let hold = providers::hold_exit_in_cwd_for_test(&exiting_id, checkout.pkg_b.clone());
    assert_eq!(
        reserve_idle_checkouts(&state, vec![checkout.pkg_a.clone()], AGENT_BUSY).await.err().as_deref(),
        Some(RUN_SHUTTING_DOWN),
    );
    assert_eq!(
        reserve_idle_subtrees(&state, vec![checkout.root.clone()], AGENT_BUSY).await.err().as_deref(),
        Some(RUN_SHUTTING_DOWN),
    );
    drop(hold);
    providers::await_exit(&exiting_id).await.unwrap();

    // Live agent -> caller's agent busy_message.
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    state.agents.lock().unwrap().insert(task.id.clone(), RunningAgent::new(tx, Arc::default()));
    assert_eq!(
        reserve_idle_checkouts(&state, vec![checkout.pkg_b.clone()], AGENT_BUSY).await.err().as_deref(),
        Some(AGENT_BUSY),
    );
    assert_eq!(
        reserve_idle_subtrees(&state, vec![checkout.root.clone()], AGENT_BUSY).await.err().as_deref(),
        Some(AGENT_BUSY),
    );
    state.agents.lock().unwrap().remove(&task.id);
}

#[tokio::test]
async fn immediate_reserve_publishes_before_inspecting_exits_and_releases_on_late_exit() {
    let checkout = Checkout::new();
    let state = test_state();
    let exit_id = format!("dekker-order-{}", uuid::Uuid::new_v4());
    let exit_id_in_closure = exit_id.clone();
    let late_hold: Arc<Mutex<Option<Box<dyn std::any::Any + Send>>>> = Arc::new(Mutex::new(None));
    let slot = late_hold.clone();
    let root_a = checkout.pkg_a.clone();
    let root_b = checkout.pkg_b.clone();

    let result = reserve_idle_checkouts_after_publish_for_test(&state, vec![root_a.clone()], "busy", move || {
        assert!(any_checkout_reserved(&root_b), "reservation must be published before EXITING is inspected");
        assert!(any_operation_reserved(&root_b));
        *slot.lock().unwrap() = Some(providers::hold_exit_in_cwd_for_test(&exit_id_in_closure, root_b));
    })
    .await;

    assert_eq!(result.err().as_deref(), Some(RUN_SHUTTING_DOWN));
    assert!(!checkout_reserved(&state.agents, &checkout.root), "immediate caller drops the reservation on refusal");
    drop(late_hold.lock().unwrap().take());
    providers::await_exit(&exit_id).await.unwrap();
}

#[tokio::test]
async fn prepare_task_checkout_for_checks_bounds_revalidations_to_one_exit_cap() {
    let first_checkout = Checkout::new();
    let second_checkout = Checkout::new();
    let state = test_state();
    let exit_a = format!("checks-reval-a-{}", uuid::Uuid::new_v4());
    let exit_b = format!("checks-reval-b-{}", uuid::Uuid::new_v4());
    let hold_a = providers::hold_exit_in_cwd_for_test(&exit_a, first_checkout.pkg_a.clone());
    let hold_b = providers::hold_exit_in_cwd_for_test(&exit_b, second_checkout.pkg_a.clone());

    let reads = std::sync::atomic::AtomicUsize::new(0);
    let first_root = first_checkout.root.clone();
    let second_root = second_checkout.root.clone();
    let started = tokio::time::Instant::now();
    let prepare = prepare_task_checkout_for_checks_with(&state, "checks-reval", || {
        let step = reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let root = if step == 0 { first_root.clone() } else { second_root.clone() };
        std::future::ready(Ok(root))
    });
    tokio::pin!(prepare);

    assert!(tokio::time::timeout(Duration::from_millis(50), &mut prepare).await.is_err());
    tokio::time::pause();
    tokio::time::advance(providers::EXIT_HARD_CAP * 3 / 4).await;
    tokio::time::resume();
    drop(hold_a);

    assert!(tokio::time::timeout(Duration::from_millis(80), &mut prepare).await.is_err());
    assert!(reads.load(std::sync::atomic::Ordering::SeqCst) >= 3, "reached the second checkout attempt");
    tokio::time::pause();
    let result = prepare.await;
    let elapsed = started.elapsed();
    tokio::time::resume();

    let err = match result {
        Err(TaskChecksError::Prepare(reason)) => reason,
        Err(TaskChecksError::Resolve(reason)) => panic!("unexpected resolve error: {reason}"),
        Ok(_) => panic!("expected timeout Prepare error, got Ok"),
    };
    assert_eq!(err, RUN_SHUTTING_DOWN);
    assert!(
        (providers::EXIT_HARD_CAP..providers::EXIT_HARD_CAP * 5 / 4).contains(&elapsed),
        "revalidation attempts must share one EXIT_HARD_CAP, waited {elapsed:?}",
    );
    assert!(!checkout_reserved(&state.agents, &first_checkout.root));
    assert!(!checkout_reserved(&state.agents, &second_checkout.root));

    drop(hold_b);
    providers::await_exit_patiently(&exit_a).await.unwrap();
    providers::await_exit_patiently(&exit_b).await.unwrap();
}
