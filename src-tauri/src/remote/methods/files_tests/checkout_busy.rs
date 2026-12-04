//! `files.write` and the shared checkout matcher beside pending exits, agents and reservations.
use super::*;

fn test_state(store: crate::storage::Store) -> AppState {
    AppState {
        store: std::sync::Arc::new(std::sync::Mutex::new(store)),
        agents: std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
        terminals: std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
        shutdown: std::sync::atomic::AtomicU8::new(0),
    }
}

#[tokio::test]
async fn pending_exit_marks_shared_checkout_busy_for_sibling_session() {
    let dir = std::env::temp_dir().join(format!("pandacode-files-pending-{}", uuid::Uuid::new_v4().simple()));
    let root = dir.join("repo");
    let elsewhere = dir.join("other");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&root).unwrap();
    let first = store.create_session(&project.id, "claude", "default", "full").unwrap();
    let sibling = store.create_session(&project.id, "claude", "default", "full").unwrap();
    let state = test_state(store);
    let sibling_root = task_root(&state, &sibling.id).await.unwrap();

    assert!(!running_in_state(&state, &sibling_root).await.unwrap());
    let hold = crate::providers::hold_exit_for_test(&first.id);
    assert!(running_in_state(&state, &sibling_root).await.unwrap(), "sibling session checkout must report busy while an exit is pending");
    assert!(!running_in_state(&state, &elsewhere).await.unwrap(), "unrelated checkout must remain free");
    drop(hold);
    crate::providers::await_exit(&first.id).await.unwrap();
    assert!(!running_in_state(&state, &sibling_root).await.unwrap(), "checkout must be free once the pending exit finishes");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn pending_exit_with_cwd_marks_checkout_busy_without_persisted_task() {
    let dir = std::env::temp_dir().join(format!("pandacode-files-cwd-{}", uuid::Uuid::new_v4().simple()));
    let root = dir.join("repo");
    let elsewhere = dir.join("other");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let state = test_state(store);
    let ephemeral = format!("ephemeral-exit-{}", uuid::Uuid::new_v4().simple());

    assert!(!running_in_state(&state, &root).await.unwrap());
    let hold = crate::providers::hold_exit_in_cwd_for_test(&ephemeral, root.clone());
    assert!(running_in_state(&state, &root).await.unwrap(), "recorded cwd must mark checkout busy even without a persisted task");
    assert!(running_in_state(&state, &root.join(".")).await.unwrap(), "canonical path spelling must also match");
    assert!(!running_in_state(&state, &elsewhere).await.unwrap(), "unrelated checkout must stay free");
    drop(hold);
    crate::providers::await_exit(&ephemeral).await.unwrap();
    assert!(!running_in_state(&state, &root).await.unwrap(), "checkout must clear once the pending exit ends");
    let _ = std::fs::remove_dir_all(dir);
}

/// The phone's refusal goes through the one shared matcher: a running agent in the checkout
/// (any spelling) counts unless excluded, and a nested worktree's exit holds only that worktree.
#[tokio::test]
async fn running_in_state_excluding_uses_the_shared_checkout_matcher() {
    let dir = std::env::temp_dir().join(format!("pandacode-files-shared-{}", uuid::Uuid::new_v4().simple()));
    let main = dir.join("main");
    let nested = main.join(".claude").join("worktrees").join("x");
    let admin = main.join(".git").join("worktrees").join("x");
    std::fs::create_dir_all(&admin).unwrap();
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(admin.join("commondir"), "../..\n").unwrap();
    std::fs::write(nested.join(".git"), "gitdir: ../../../.git/worktrees/x\n").unwrap();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&main).unwrap();
    let session = store.create_session(&project.id, "claude", "default", "full").unwrap();
    let state = test_state(store);

    let (input, _receiver) = tokio::sync::mpsc::unbounded_channel();
    let stopped = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    state.agents.lock().unwrap().insert(session.id.clone(), crate::RunningAgent::new(input, stopped));
    assert!(running_in_state_excluding(&state, &main, None).await.unwrap(), "an agent running in the checkout");
    assert!(running_in_state_excluding(&state, &main.join("."), None).await.unwrap(), "the same checkout, spelled differently");
    assert!(!running_in_state_excluding(&state, &main, Some(&session.id)).await.unwrap(), "the excluded session's own run");
    assert!(!running_in_state_excluding(&state, &nested, None).await.unwrap(), "the main checkout is not inside its nested worktree");
    state.agents.lock().unwrap().remove(&session.id);

    let ephemeral = format!("ephemeral-nested-{}", uuid::Uuid::new_v4().simple());
    let hold = crate::providers::hold_exit_in_cwd_for_test(&ephemeral, nested.join("src"));
    assert!(running_in_state_excluding(&state, &nested, None).await.unwrap(), "an exit inside the nested worktree holds it");
    assert!(!running_in_state_excluding(&state, &main, None).await.unwrap(), "but not the main checkout around it");
    assert!(!running_in_state_excluding(&state, &nested, Some(&ephemeral)).await.unwrap());
    drop(hold);
    crate::providers::await_exit(&ephemeral).await.unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn running_in_state_excluding_skips_excluded_session_but_catches_others() {
    let dir = std::env::temp_dir().join(format!("pandacode-files-excl-{}", uuid::Uuid::new_v4().simple()));
    let root = dir.join("repo");
    std::fs::create_dir_all(&root).unwrap();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&root).unwrap();
    let first = store.create_session(&project.id, "claude", "default", "full").unwrap();
    let sibling = store.create_session(&project.id, "claude", "default", "full").unwrap();
    let state = test_state(store);

    let hold_first = crate::providers::hold_exit_for_test(&first.id);
    assert!(running_in_state(&state, &root).await.unwrap());
    assert!(!running_in_state_excluding(&state, &root, Some(&first.id)).await.unwrap(), "excluded session's own pending exit is ignored");
    assert!(running_in_state_excluding(&state, &root, Some(&sibling.id)).await.unwrap(), "other session's pending exit still marks busy");

    let hold_sibling = crate::providers::hold_exit_for_test(&sibling.id);
    assert!(running_in_state_excluding(&state, &root, Some(&first.id)).await.unwrap(), "sibling pending exit still marks busy when first is excluded");
    drop(hold_sibling);
    crate::providers::await_exit(&sibling.id).await.unwrap();
    drop(hold_first);
    crate::providers::await_exit(&first.id).await.unwrap();
    assert!(!running_in_state_excluding(&state, &root, Some(&first.id)).await.unwrap());
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn write_nested_checkout_refuses_its_agent_or_reservation_and_saves_when_idle() {
    use crate::checkout_busy::checkout_reserved;

    let checkout = crate::checkout_busy::test_support::Checkout::new();
    let path = ".claude/worktrees/x/notes.txt";
    let file = checkout.root.join(path);
    std::fs::write(&file, "before").unwrap();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&checkout.root).unwrap();
    let task = store.create_session(&project.id, "claude", "default", "full").unwrap();
    let nested_task = store.create_worktree_session_on(&task, &checkout.nested, Some("next")).unwrap();
    let state = test_state(store);
    let save = || Write {
        target: Target::Task(task.id.clone()),
        path: path.into(),
        text: "after".into(),
        base_hash: content_hash("before"),
    }.save(&state, true);

    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    state.agents.lock().unwrap().insert(nested_task.id.clone(), crate::RunningAgent::new(tx, Default::default()));
    assert!(!running_in_state(&state, &checkout.root).await.unwrap());
    assert_eq!(save().await.unwrap_err(), WRITE_RUNNING);
    state.agents.lock().unwrap().remove(&nested_task.id);

    let occupied = reserve_idle_checkouts(&state, vec![checkout.nested.clone()], "busy").await.unwrap();
    assert_eq!(save().await.unwrap_err(), crate::checkout_busy::OPERATION_RUNNING);
    assert!(!checkout_reserved(&state.agents, &checkout.root), "no partial reservation");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "before");
    drop(occupied);

    assert_eq!(save().await.unwrap()["hash"], content_hash("after"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "after");
    assert!(!checkout_reserved(&state.agents, &checkout.root));
    assert!(!checkout_reserved(&state.agents, &checkout.nested));
}

#[cfg(unix)]
#[tokio::test]
async fn write_revalidates_a_file_link_moved_to_another_checkout() {
    use crate::checkout_busy::checkout_reserved;
    use std::os::unix::fs::symlink;

    let checkout = crate::checkout_busy::test_support::Checkout::new();
    let main_file = checkout.root.join("main.txt");
    let nested_file = checkout.nested.join("nested.txt");
    let link = checkout.root.join("note.txt");
    for file in [&main_file, &nested_file] {
        std::fs::write(file, "before").unwrap();
    }
    symlink(&main_file, &link).unwrap();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&checkout.root).unwrap();
    let state = test_state(store);
    let target = Target::Project(project.id);
    let mut attempts = 0;
    let (root, file_checkout, reservation) = reserve_current_target_checkout(&state, &target, "note.txt", |checkouts| {
        attempts += 1;
        if attempts == 1 {
            assert_eq!(checkouts.len(), 1);
            std::fs::remove_file(&link).unwrap();
            symlink(&nested_file, &link).unwrap();
        } else {
            assert_eq!(checkouts.len(), 2);
            assert!(!checkout_reserved(&state.agents, &checkout.root));
        }
        reserve_idle_checkouts(&state, checkouts, WRITE_RUNNING)
    }).await.unwrap();

    assert_eq!(attempts, 2);
    assert!(checkout_reserved(&state.agents, &checkout.root));
    assert!(checkout_reserved(&state.agents, &checkout.nested));
    std::fs::remove_file(&link).unwrap();
    symlink(&main_file, &link).unwrap();
    let refused = write_text(&root, "note.txt", "after", &content_hash("before"), true, &file_checkout).unwrap_err();
    assert_eq!(refused, "This file's checkout changed while saving. Try again.");
    assert_eq!(std::fs::read_to_string(&main_file).unwrap(), "before");
    assert_eq!(std::fs::read_to_string(&nested_file).unwrap(), "before");
    drop(reservation);
}

#[tokio::test]
async fn write_reservation_follows_a_task_moved_to_a_worktree() {
    let checkout = crate::checkout_busy::test_support::Checkout::new();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&checkout.root).unwrap();
    let task = store.create_session(&project.id, "claude", "default", "full").unwrap();
    let state = test_state(store);
    // The spelling the write guard reserves (no `\\?\` prefix on Windows).
    let main = crate::checkout_busy::checkout_identity(&checkout.root);
    let worktree = crate::checkout_busy::checkout_identity(&checkout.nested);
    for root in [&main, &worktree] {
        std::fs::write(root.join("notes.txt"), "before").unwrap();
    }
    let mut attempts = 0;

    let (root, file_checkout, reservation) = reserve_current_target_checkout(&state, &Target::Task(task.id.clone()), "notes.txt", |roots| {
        attempts += 1;
        if attempts == 1 {
            assert_eq!(roots.as_slice(), std::slice::from_ref(&main));
            state.store.lock().unwrap().attach_worktree(&task.id, &worktree, "pandacode/x").unwrap();
        } else {
            assert_eq!(roots.as_slice(), std::slice::from_ref(&worktree));
            assert!(!crate::checkout_busy::checkout_reserved(&state.agents, &main));
        }
        reserve_idle_checkouts(&state, roots, WRITE_RUNNING)
    })
    .await
    .unwrap();

    assert_eq!(attempts, 2);
    assert_eq!(crate::checkout_busy::checkout_identity(&root), worktree);
    assert_eq!(file_checkout, worktree);
    assert!(crate::checkout_busy::checkout_reserved(&state.agents, &worktree));
    drop(reservation);
    assert!(!crate::checkout_busy::checkout_reserved(&state.agents, &worktree));
}

#[tokio::test]
async fn write_reservation_releases_every_checkout_when_the_task_keeps_moving() {
    let checkout = crate::checkout_busy::test_support::Checkout::new();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&checkout.root).unwrap();
    let task = store.create_session(&project.id, "claude", "default", "full").unwrap();
    let state = test_state(store);
    // The spelling the write guard reserves (no `\\?\` prefix on Windows).
    let main = crate::checkout_busy::checkout_identity(&checkout.root);
    let worktree = crate::checkout_busy::checkout_identity(&checkout.nested);
    for root in [&main, &worktree] {
        std::fs::write(root.join("notes.txt"), "before").unwrap();
    }
    let worktree_path = worktree.to_string_lossy();
    let mut attempts = 0;

    let result = reserve_current_target_checkout(&state, &Target::Task(task.id.clone()), "notes.txt", |roots| {
        attempts += 1;
        let next = if roots[0] == main { Some(worktree_path.as_ref()) } else { None };
        state.store.lock().unwrap().db.execute(
            "UPDATE sessions SET worktree_path=?2 WHERE id=?1",
            rusqlite::params![task.id, next],
        ).unwrap();
        reserve_idle_checkouts(&state, roots, WRITE_RUNNING)
    })
    .await;

    assert_eq!(attempts, 4);
    assert_eq!(result.err().as_deref(), Some("This task's checkout changed while saving. Try again."));
    assert!(!crate::checkout_busy::checkout_reserved(&state.agents, &main));
    assert!(!crate::checkout_busy::checkout_reserved(&state.agents, &worktree));
}

#[tokio::test]
async fn write_waits_for_both_retirements_within_one_exit_timeout() {
    use crate::checkout_busy::{checkout_reserved, test_support::Checkout};
    use crate::providers::{await_exit_patiently, hold_exit_in_cwd_for_test, EXIT_HARD_CAP};
    use tokio::time::{sleep, Instant};

    let checkout = Checkout::new();
    let file = checkout.nested.join("notes.txt");
    let path = ".claude/worktrees/x/notes.txt";
    std::fs::write(&file, "before").unwrap();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&checkout.root).unwrap();
    let state = test_state(store);
    let target = Target::Project(project.id);
    let root_exit = format!("warm-retirement-root-{}", uuid::Uuid::new_v4());
    let file_exit = format!("warm-retirement-file-{}", uuid::Uuid::new_v4());
    let (handoff, retirement) = tokio::sync::oneshot::channel();
    let started = Instant::now();

    let reserve = async {
        let mut handoff = Some(handoff);
        reserve_current_target_checkout(&state, &target, path, |roots| {
            let handoff = handoff.take().expect("only one reservation attempt");
            let state = &state;
            let root = checkout.root.clone();
            let file_checkout = checkout.nested.clone();
            let root_exit = &root_exit;
            let file_exit = &file_exit;
            async move {
                let reservation = reserve_idle_checkouts(state, roots, WRITE_RUNNING).await?;
                let root_hold = hold_exit_in_cwd_for_test(root_exit, root);
                let file_hold = hold_exit_in_cwd_for_test(file_exit, file_checkout);
                tokio::time::pause();
                assert!(handoff.send((root_hold, file_hold)).is_ok());
                Ok(reservation)
            }
        })
        .await
    };
    let (result, file_hold) = tokio::join!(reserve, async {
        let (root_hold, file_hold) = retirement.await.expect("the write acquired its reservation");
        // Give the root most of the budget before it exits, and keep the file's exit pending.
        sleep(EXIT_HARD_CAP * 3 / 4).await;
        drop(root_hold);
        file_hold
    });

    assert_eq!(result.err().as_deref(), Some("A previous run in this folder is still shutting down. Try again."));
    let elapsed = started.elapsed();
    assert!((EXIT_HARD_CAP..EXIT_HARD_CAP * 3 / 2).contains(&elapsed), "expected one exit timeout, waited {elapsed:?}");
    tokio::time::resume();
    assert!(!checkout_reserved(&state.agents, &checkout.root));
    assert!(!checkout_reserved(&state.agents, &checkout.nested));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "before");

    drop(file_hold);
    await_exit_patiently(&root_exit).await.unwrap();
    await_exit_patiently(&file_exit).await.unwrap();
    let save = Write { target, path: path.into(), text: "after".into(), base_hash: content_hash("before") };
    assert_eq!(save.save(&state, true).await.unwrap()["hash"], content_hash("after"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "after");
}

#[tokio::test]
async fn checkout_reservation_blocks_files_write_and_write_reservation_blocks_checkout_reserved() {
    let checkout = crate::checkout_busy::test_support::Checkout::new();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let state = test_state(store);

    let desktop_res = crate::checkout_busy::reserve_idle_checkouts(
        &state,
        vec![checkout.pkg_a.clone()],
        "busy",
    )
    .await
    .unwrap();
    assert!(running_in_state(&state, &checkout.pkg_a).await.unwrap());
    assert!(running_in_state(&state, &checkout.pkg_b).await.unwrap(), "sibling subfolder shares the Git checkout");
    assert!(running_in_state(&state, &checkout.root).await.unwrap());
    assert!(!running_in_state(&state, &checkout.nested).await.unwrap(), "nested linked worktree is independent");
    assert_eq!(
        crate::checkout_busy::reserve_idle_checkouts(&state, vec![checkout.pkg_b.clone()], WRITE_RUNNING)
            .await
            .err()
            .as_deref(),
        Some(crate::checkout_busy::OPERATION_RUNNING),
    );
    drop(desktop_res);

    assert!(!running_in_state(&state, &checkout.pkg_a).await.unwrap());
    let write_res = crate::checkout_busy::reserve_idle_checkouts(
        &state,
        vec![checkout.pkg_a.clone()],
        WRITE_RUNNING,
    )
    .await
    .unwrap();
    assert!(crate::checkout_busy::checkout_reserved(&state.agents, &checkout.pkg_a));
    assert!(crate::checkout_busy::checkout_reserved(&state.agents, &checkout.pkg_b));
    assert!(crate::checkout_busy::checkout_reserved(&state.agents, &checkout.root));
    assert!(!crate::checkout_busy::checkout_reserved(&state.agents, &checkout.nested));
    drop(write_res);
    assert!(!crate::checkout_busy::checkout_reserved(&state.agents, &checkout.pkg_a));

    // Write::save revalidates the checkout and moves the reservation into `blocking`.
    let source = include_str!("../files.rs").replace("\r\n", "\n");
    let body = &source[source.find("impl Write {").unwrap()..];
    let body = &body[..body.find("\n}\n").unwrap()];
    let revalidate = body.find("reserve_current_target_checkout(").unwrap();
    let reserve = body.find("reserve_idle_checkouts(").unwrap();
    let blocking = body.find("crate::blocking(move ||").unwrap();
    let hold = body[blocking..].find("let _reservation = reservation;").unwrap();
    let write = body[blocking..].find("write_text(").unwrap();
    assert!(revalidate < reserve && reserve < blocking && hold < write);
}

#[tokio::test]
async fn write_waits_for_preexisting_pending_exit_then_saves() {
    use crate::checkout_busy::{checkout_reserved, test_support::Checkout};
    use crate::providers::{hold_exit_for_test, hold_exit_in_cwd_for_test};
    use std::time::Duration;

    let checkout = Checkout::new();
    let main_file = checkout.root.join("notes.txt");
    let nested_path = ".claude/worktrees/x/notes.txt";
    let nested_file = checkout.root.join(nested_path);
    std::fs::write(&main_file, "v0").unwrap();
    std::fs::write(&nested_file, "n0").unwrap();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&checkout.root).unwrap();
    let task = store.create_session(&project.id, "claude", "default", "full").unwrap();
    let sibling = store.create_session(&project.id, "claude", "default", "full").unwrap();
    let state = test_state(store);

    // 1. Pre-existing persisted sibling exit (no recorded cwd) is awaited, then save succeeds.
    let hold = hold_exit_for_test(&sibling.id);
    let save = Write {
        target: Target::Task(task.id.clone()),
        path: "notes.txt".into(),
        text: "v1".into(),
        base_hash: content_hash("v0"),
    }
    .save(&state, true);
    tokio::pin!(save);
    assert!(
        tokio::time::timeout(Duration::from_millis(120), &mut save).await.is_err(),
        "files.write must wait for a pre-existing pending exit instead of refusing immediately",
    );
    drop(hold);
    let reply = tokio::time::timeout(Duration::from_secs(5), save)
        .await
        .expect("files.write must finish once the pending exit ends")
        .unwrap();
    assert_eq!(reply["hash"], content_hash("v1"));
    assert_eq!(std::fs::read_to_string(&main_file).unwrap(), "v1");
    assert!(!checkout_reserved(&state.agents, &checkout.root));

    // 2. Pre-existing cwd exits in both task root and nested file checkout are awaited, then save succeeds.
    let root_exit = format!("write-pre-root-{}", uuid::Uuid::new_v4());
    let file_exit = format!("write-pre-file-{}", uuid::Uuid::new_v4());
    let root_hold = hold_exit_in_cwd_for_test(&root_exit, checkout.pkg_a.clone());
    let file_hold = hold_exit_in_cwd_for_test(&file_exit, checkout.nested.clone());
    let save = Write {
        target: Target::Task(task.id.clone()),
        path: nested_path.into(),
        text: "n1".into(),
        base_hash: content_hash("n0"),
    }
    .save(&state, true);
    tokio::pin!(save);
    assert!(
        tokio::time::timeout(Duration::from_millis(120), &mut save).await.is_err(),
        "files.write must wait for pre-existing exits in both checkouts",
    );
    drop(root_hold);
    assert!(
        tokio::time::timeout(Duration::from_millis(80), &mut save).await.is_err(),
        "files.write must still wait for the nested file checkout's exit",
    );
    drop(file_hold);
    let reply = tokio::time::timeout(Duration::from_secs(5), save)
        .await
        .expect("files.write must finish once both exits end")
        .unwrap();
    assert_eq!(reply["hash"], content_hash("n1"));
    assert_eq!(std::fs::read_to_string(&nested_file).unwrap(), "n1");
    assert!(!checkout_reserved(&state.agents, &checkout.root));
    assert!(!checkout_reserved(&state.agents, &checkout.nested));
}

#[tokio::test(start_paused = true)]
async fn write_preexisting_exit_timeout_refuses_with_run_shutting_down_within_one_cap() {
    use crate::checkout_busy::{checkout_reserved, test_support::Checkout, RUN_SHUTTING_DOWN};
    use crate::providers::{await_exit_patiently, hold_exit_in_cwd_for_test, EXIT_HARD_CAP};
    use tokio::time::{sleep, Instant};

    let checkout = Checkout::new();
    let nested_path = ".claude/worktrees/x/notes.txt";
    let nested_file = checkout.root.join(nested_path);
    std::fs::write(&nested_file, "before").unwrap();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&checkout.root).unwrap();
    let state = test_state(store);

    let root_exit = format!("write-timeout-root-{}", uuid::Uuid::new_v4());
    let file_exit = format!("write-timeout-file-{}", uuid::Uuid::new_v4());
    let root_hold = hold_exit_in_cwd_for_test(&root_exit, checkout.root.clone());
    let file_hold = hold_exit_in_cwd_for_test(&file_exit, checkout.nested.clone());
    let started = Instant::now();
    let save = Write {
        target: Target::Project(project.id),
        path: nested_path.into(),
        text: "after".into(),
        base_hash: content_hash("before"),
    }
    .save(&state, true);
    let (result, ()) = tokio::join!(save, async {
        sleep(EXIT_HARD_CAP * 3 / 4).await;
        drop(root_hold);
    });
    let elapsed = started.elapsed();
    assert_eq!(result.err().as_deref(), Some(RUN_SHUTTING_DOWN));
    assert!(
        (EXIT_HARD_CAP..EXIT_HARD_CAP * 3 / 2).contains(&elapsed),
        "expected one exit timeout, waited {elapsed:?}",
    );
    assert!(!checkout_reserved(&state.agents, &checkout.root));
    assert!(!checkout_reserved(&state.agents, &checkout.nested));
    assert_eq!(std::fs::read_to_string(&nested_file).unwrap(), "before");

    drop(file_hold);
    await_exit_patiently(&root_exit).await.unwrap();
    await_exit_patiently(&file_exit).await.unwrap();
}

#[tokio::test]
async fn write_uses_blocker_specific_refusals() {
    use crate::checkout_busy::{
        prepare_checkout_for_checks, test_support::Checkout, CHECKS_RUNNING, OPERATION_RUNNING,
    };
    use std::time::Duration;

    let checkout = Checkout::new();
    let nested_path = ".claude/worktrees/x/notes.txt";
    let nested_file = checkout.root.join(nested_path);
    std::fs::write(&nested_file, "before").unwrap();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&checkout.root).unwrap();
    let task = store.create_session(&project.id, "claude", "default", "full").unwrap();
    let nested_task = store.create_worktree_session_on(&task, &checkout.nested, Some("next")).unwrap();
    let state = test_state(store);
    let save = || {
        Write {
            target: Target::Task(task.id.clone()),
            path: nested_path.into(),
            text: "after".into(),
            base_hash: content_hash("before"),
        }
        .save(&state, true)
    };

    // Pending exit does not delay a Check or Operation refusal (checked before waiting).
    let exit_id = format!("write-blocker-exit-{}", uuid::Uuid::new_v4());
    let pending = crate::providers::hold_exit_in_cwd_for_test(&exit_id, checkout.root.clone());

    let check = prepare_checkout_for_checks(&state, "checks", &checkout.nested).await.unwrap();
    let refused = tokio::time::timeout(Duration::from_secs(2), save())
        .await
        .expect("Turn checks must refuse before waiting for exits")
        .unwrap_err();
    assert_eq!(refused, CHECKS_RUNNING);

    // Live agent beside Turn checks keeps the agent wording (WRITE_RUNNING).
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    state
        .agents
        .lock()
        .unwrap()
        .insert(nested_task.id.clone(), crate::RunningAgent::new(tx, Default::default()));
    let refused = tokio::time::timeout(Duration::from_secs(2), save())
        .await
        .expect("a live agent must refuse before waiting for exits")
        .unwrap_err();
    assert_eq!(refused, WRITE_RUNNING);
    state.agents.lock().unwrap().remove(&nested_task.id);
    drop(check);

    // Active operation refuses at once with OPERATION_RUNNING.
    let operation = reserve_idle_checkouts(&state, vec![checkout.nested.clone()], "busy").await.unwrap();
    let refused = tokio::time::timeout(Duration::from_secs(2), save())
        .await
        .expect("an active operation must refuse before waiting for exits")
        .unwrap_err();
    assert_eq!(refused, OPERATION_RUNNING);
    drop(operation);

    drop(pending);
    crate::providers::await_exit(&exit_id).await.unwrap();
    assert_eq!(std::fs::read_to_string(&nested_file).unwrap(), "before");
}

#[tokio::test]
async fn write_waits_for_exit_registered_right_after_pre_wait_instead_of_refusing_at_zero_ms() {
    use crate::checkout_busy::{checkout_reserved, reserve_idle_checkouts, test_support::Checkout};
    use crate::providers::hold_exit_in_cwd_for_test;
    use std::time::Duration;

    let checkout = Checkout::new();
    let file = checkout.root.join("notes.txt");
    std::fs::write(&file, "before").unwrap();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&checkout.root).unwrap();
    let state = test_state(store);
    let target = Target::Project(project.id);
    let late_id = format!("write-after-wait-{}", uuid::Uuid::new_v4());
    let (injected_tx, injected_rx) = tokio::sync::oneshot::channel();
    let mut injected_tx = Some(injected_tx);

    let reserve = reserve_current_target_checkout(&state, &target, "notes.txt", |roots| {
        let state = &state;
        let late_id = &late_id;
        let cwd = checkout.pkg_b.clone();
        let handoff = injected_tx.take();
        async move {
            if let Some(tx) = handoff {
                // Registered right after `await_checkouts_exits`, before `reserve_idle_checkouts`.
                let hold = hold_exit_in_cwd_for_test(late_id, cwd);
                assert!(tx.send(hold).is_ok());
            }
            reserve_idle_checkouts(state, roots, WRITE_RUNNING).await
        }
    });

    let (result, ()) = tokio::join!(reserve, async {
        let hold = injected_rx.await.expect("first reserve attempt reached");
        tokio::time::sleep(Duration::from_millis(80)).await;
        drop(hold);
    });
    let (_, _, reservation) = result.expect("files.write must await the late exit instead of refusing at 0 ms");
    drop(reservation);
    assert!(!checkout_reserved(&state.agents, &checkout.root));
}
