//! An unused spare retired in the background (`exit::retire_gracefully_in_cwd`): its stdin closes
//! so it can exit on its own, and it is killed once a launch hurries it or the wait runs out.
use super::super::exit::{pending_exits, retire_gracefully_in_cwd, SPARE_RETIRE_WAIT};
use super::test_support::TempDir;
use super::*;
use std::time::Instant;

fn scratch(name: &str) -> (TempDir, String) {
    let id = format!("warm-retire-{name}-{}", uuid::Uuid::new_v4().simple());
    let dir = std::env::temp_dir().join(format!("pandacode-{id}"));
    std::fs::create_dir_all(&dir).unwrap();
    (TempDir(dir), id)
}

/// A stand-in spare that idles about 30 s and ignores stdin closing, with stdin and stdout piped
/// like a real spare's (so it takes the graceful path).
fn stubborn(cwd: &Path) -> Command {
    let mut command = test_support::idle_sleep_command();
    command.current_dir(cwd).stdin(Stdio::piped()).stdout(Stdio::piped());
    #[cfg(unix)]
    command.process_group(0);
    command
}

fn retire_spawned(session_id: &str, cwd: &Path, mut command: Command) {
    let child = command.spawn().expect("the child starts");
    let group = ProcessGroup::register(child.id());
    retire_gracefully_in_cwd(session_id, child, group, None, Some(cwd.to_path_buf()));
}

/// An ordinary spare around `child`, idling in `cwd`, as `register` pools it.
fn test_spare(child: Child, cwd: &Path) -> Spare {
    let group = ProcessGroup::register(child.id());
    Spare {
        key: "test-spare".into(),
        child,
        group,
        server: None,
        launch: 0,
        born: Instant::now(),
        born_wall: std::time::SystemTime::now(),
        idle: IDLE,
        lead: false,
        renewal_due: false,
        cwd: Some(cwd.to_path_buf()),
    }
}

fn pending_for(session_id: &str) -> Vec<Option<PathBuf>> {
    pending_exits().into_iter().filter(|(id, _)| id == session_id).map(|(_, cwd)| cwd).collect()
}

#[tokio::test]
async fn a_stubborn_spare_ignoring_stdin_eof_is_killed_at_once_when_a_launch_hurries_it() {
    let (dir, session) = scratch("hurry");
    retire_spawned(&session, &dir.0, stubborn(&dir.0));
    assert_eq!(pending_for(&session), vec![Some(dir.0.clone())], "registered at once, with its folder");
    let began = Instant::now();
    tokio::time::timeout(Duration::from_secs(10), await_exit(&session)).await.expect("await_exit never finished").expect("await_exit failed");
    assert!(began.elapsed() < SPARE_RETIRE_WAIT, "hurried, not left to the graceful wait: {:?}", began.elapsed());
    assert!(pending_for(&session).is_empty());
}

#[tokio::test]
async fn a_stubborn_spare_left_unhurried_is_killed_once_the_graceful_wait_runs_out() {
    let (dir, session) = scratch("patient");
    retire_spawned(&session, &dir.0, stubborn(&dir.0));
    let began = Instant::now();
    tokio::time::timeout(Duration::from_secs(15), await_exit_patiently(&session)).await.expect("await_exit never finished").expect("await_exit failed");
    // The child would idle 30 s: it was stopped when the graceful wait ran out.
    let waited = began.elapsed();
    assert!(waited >= SPARE_RETIRE_WAIT - Duration::from_millis(200) && waited < Duration::from_secs(15), "{waited:?}");
    assert!(pending_for(&session).is_empty());
}

#[tokio::test]
async fn a_spare_without_piped_stdin_is_killed_at_once() {
    let (dir, session) = scratch("null");
    let mut command = test_support::idle_sleep_command();
    command.current_dir(&dir.0);
    retire_spawned(&session, &dir.0, command);
    let began = Instant::now();
    tokio::time::timeout(Duration::from_secs(10), await_exit_patiently(&session)).await.expect("await_exit never finished").expect("await_exit failed");
    assert!(began.elapsed() < SPARE_RETIRE_WAIT, "nothing to close, so no graceful wait: {:?}", began.elapsed());
}

#[tokio::test]
async fn expiry_during_a_checkout_write_skips_graceful_retirement() {
    let checkout = crate::checkout_busy::test_support::Checkout::new();
    let session = format!("warm-retire-write-{}", uuid::Uuid::new_v4());
    let pool = test_support::own_pool();
    let child = stubborn(&checkout.pkg_a).spawn().unwrap();
    let spare = test_spare(child, &checkout.pkg_a);
    let born = spare.born;
    let pid = spare.child.id().unwrap();
    launched(&session);
    assert!(super::spawn::register(pool, &session, epoch(&session), spare));

    // Reserve the checkout by its sibling path, as a save does when the spare is still pooled.
    let write = crate::checkout_busy::reserve_for_test(vec![checkout.pkg_b.clone()]);
    let (expired, pending) = test_support::take_expired(pool, &session, born).unwrap();
    retire(&session, expired, pending);

    // This spare ignores EOF. With a patient waiter, taking the graceful path would run the
    // full grace period. Keep the reservation held until the process is reaped.
    tokio::time::timeout(SPARE_RETIRE_WAIT * 3 / 4, await_exit_patiently(&session))
        .await
        .expect("an expired spare was allowed to start graceful retirement during the write")
        .unwrap();
    test_support::assert_process_gone(pid);
    drop(write);
}

#[tokio::test]
async fn expiry_during_a_turn_check_skips_graceful_retirement() {
    let checkout = crate::checkout_busy::test_support::Checkout::new();
    let session = format!("warm-retire-check-{}", uuid::Uuid::new_v4());
    let pool = test_support::own_pool();
    let child = stubborn(&checkout.pkg_a).spawn().unwrap();
    let spare = test_spare(child, &checkout.pkg_a);
    let born = spare.born;
    let pid = spare.child.id().unwrap();
    launched(&session);
    assert!(super::spawn::register(pool, &session, epoch(&session), spare));

    // Reserve with ReservationKind::Check: spawning stays unblocked (`any_operation_reserved` is
    // false), while retiring spares kill immediately without running `SessionEnd` hooks.
    let check = crate::checkout_busy::reserve_check_for_test(vec![checkout.pkg_b.clone()]);
    assert!(!crate::checkout_busy::any_operation_reserved(&checkout.pkg_a));
    assert!(crate::checkout_busy::any_checkout_reserved(&checkout.pkg_a));
    let (expired, pending) = test_support::take_expired(pool, &session, born).unwrap();
    retire(&session, expired, pending);

    tokio::time::timeout(SPARE_RETIRE_WAIT * 3 / 4, await_exit_patiently(&session))
        .await
        .expect("a spare retiring during a Turn check must not run the graceful wait")
        .unwrap();
    test_support::assert_process_gone(pid);
    drop(check);
}

#[cfg(unix)]
#[tokio::test]
async fn retire_concurrent_with_reserve_never_runs_session_end_while_reserved() {
    use crate::checkout_busy::{
        exit_deadline, prepare_checkout_for_checks, reserve_checkouts_patiently_after_publish_for_test,
        reserve_checkouts_patiently_until, reserve_idle_checkouts,
        reserve_idle_checkouts_after_publish_for_test, test_support::Checkout, RUN_SHUTTING_DOWN,
    };

    let state = || crate::AppState {
        store: Arc::new(std::sync::Mutex::new(crate::storage::Store::open(Path::new(":memory:")).unwrap())),
        agents: Default::default(),
        terminals: Default::default(),
        shutdown: Default::default(),
    };

    // 1a. Check reservation held when `retire_gracefully_in_cwd` starts: spare kills without SessionEnd.
    let checkout = Checkout::new();
    let app = state();
    let hook_a = checkout.root.join("hook-during-check");
    let mut cmd = Command::new("sh");
    cmd.args(["-c", &format!("echo ready > '{}'; cat >/dev/null; echo ran > '{}'", checkout.root.join("ready-a").display(), hook_a.display())])
        .current_dir(&checkout.pkg_a)
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let child = cmd.spawn().unwrap();
    let pid = child.id().unwrap();
    let group = ProcessGroup::register(child.id());
    assert!(test_support::eventually(|| checkout.root.join("ready-a").exists()).await);
    let session_a = format!("dekker-check-{}", uuid::Uuid::new_v4());
    let cwd_a = checkout.pkg_a.clone();
    let check_res = prepare_checkout_for_checks(&app, "checks", &checkout.pkg_b).await.unwrap();
    retire_gracefully_in_cwd(&session_a, child, group, None, Some(cwd_a));
    await_exit_patiently(&session_a).await.unwrap();
    test_support::assert_process_gone(pid);
    assert!(!hook_a.exists(), "spare retiring during a Check reservation must never run SessionEnd");
    drop(check_res);

    // 1b. Exact Dekker interleaving on patient `reserve_checkouts_patiently`: reservation publishes
    //     into RESERVATIONS, then `retire_gracefully_in_cwd` publishes into EXITING before `reserve`
    //     inspects EXITING. Patient reserve waits (no 0 ms refusal) AND spare never runs SessionEnd.
    let hook_p = checkout.root.join("hook-after-publish");
    let mut cmd_p = Command::new("sh");
    cmd_p
        .args(["-c", &format!("echo ready > '{}'; cat >/dev/null; echo ran > '{}'", checkout.root.join("ready-p").display(), hook_p.display())])
        .current_dir(&checkout.pkg_a)
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let child_p = cmd_p.spawn().unwrap();
    let pid_p = child_p.id().unwrap();
    let group_p = ProcessGroup::register(child_p.id());
    assert!(test_support::eventually(|| checkout.root.join("ready-p").exists()).await);
    let session_p = format!("dekker-patient-interleave-{}", uuid::Uuid::new_v4());
    let session_p_check = session_p.clone();
    let cwd_p = checkout.pkg_a.clone();
    let held_p = reserve_checkouts_patiently_after_publish_for_test(
        &app,
        vec![checkout.pkg_b.clone()],
        "busy",
        exit_deadline(),
        move || retire_gracefully_in_cwd(&session_p, child_p, group_p, None, Some(cwd_p)),
    )
    .await
    .expect("patient reserve must await the concurrently retiring spare instead of refusing at 0 ms");
    assert!(pending_for(&session_p_check).is_empty(), "patient reserve waited until the spare finished reaping");
    test_support::assert_process_gone(pid_p);
    assert!(!hook_p.exists(), "spare retiring after publish must never run SessionEnd while reserved");
    drop(held_p);

    // 1c. Immediate `reserve_idle` with injected `retire_gracefully_in_cwd` between publish and EXITING read:
    let hook_b = checkout.root.join("hook-immediate");
    let mut cmd_b = Command::new("sh");
    cmd_b
        .args(["-c", &format!("echo ready > '{}'; cat >/dev/null; sleep 0.25; echo ran > '{}'", checkout.root.join("ready-b").display(), hook_b.display())])
        .current_dir(&checkout.pkg_a)
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let child_b = cmd_b.spawn().unwrap();
    let group_b = ProcessGroup::register(child_b.id());
    assert!(test_support::eventually(|| checkout.root.join("ready-b").exists()).await);
    let session_b = format!("dekker-immediate-{}", uuid::Uuid::new_v4());
    let session_b_wait = session_b.clone();
    let cwd_b = checkout.pkg_a.clone();
    let refused = reserve_idle_checkouts_after_publish_for_test(&app, vec![checkout.pkg_b.clone()], "busy", move || {
        retire_gracefully_in_cwd(&session_b, child_b, group_b, None, Some(cwd_b));
    })
    .await;
    assert_eq!(refused.err().as_deref(), Some(RUN_SHUTTING_DOWN), "immediate reserve refuses instead of overlapping the retiring process");
    await_exit_patiently(&session_b_wait).await.unwrap();

    // 2. Reverse interleaving: spare starts `SessionEnd` BEFORE `reserve` publishes.
    //    Immediate caller refuses RUN_SHUTTING_DOWN; patient caller waits until `SessionEnd` has
    //    completely finished before returning its reservation.
    let hook_started = checkout.root.join("hook-started");
    let hook_finished = checkout.root.join("hook-finished");
    let mut cmd_c = Command::new("sh");
    cmd_c
        .args([
            "-c",
            &format!(
                "cat >/dev/null; echo started > '{}'; sleep 0.25; echo done > '{}'",
                hook_started.display(),
                hook_finished.display()
            ),
        ])
        .current_dir(&checkout.pkg_a)
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let session_c = format!("dekker-in-flight-{}", uuid::Uuid::new_v4());
    retire_spawned(&session_c, &checkout.pkg_a, cmd_c);
    assert!(test_support::eventually(|| hook_started.exists()).await, "spare entered SessionEnd");
    assert!(!hook_finished.exists());

    assert_eq!(
        reserve_idle_checkouts(&app, vec![checkout.pkg_b.clone()], "busy").await.err().as_deref(),
        Some(RUN_SHUTTING_DOWN),
        "immediate caller refuses while SessionEnd is running",
    );
    let patient = reserve_checkouts_patiently_until(&app, vec![checkout.pkg_b.clone()], "busy", exit_deadline())
        .await
        .expect("patient caller waits for in-flight SessionEnd instead of refusing at 0 ms");
    assert!(hook_finished.exists(), "patient reservation returns only after in-flight SessionEnd finished");
    drop(patient);
}

/// Unix only: `sh` gives a child that really exits on stdin EOF; its marker file is written only
/// if it finished on its own, never if it was killed.
#[cfg(unix)]
#[tokio::test]
async fn a_spare_exiting_on_stdin_eof_exits_naturally_without_being_killed() {
    let (dir, session) = scratch("clean");
    // Reads stdin to EOF, then takes a moment (as `SessionEnd` hooks do) and records it finished.
    let mut command = Command::new("sh");
    command
        .args(["-c", "cat >/dev/null; sleep 0.3; echo done > exited"])
        .current_dir(&dir.0)
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    retire_spawned(&session, &dir.0, command);
    let began = Instant::now();
    tokio::time::timeout(Duration::from_secs(10), await_exit_patiently(&session)).await.expect("await_exit never finished").expect("await_exit failed");
    assert!(began.elapsed() < SPARE_RETIRE_WAIT, "it exited on its own, before the kill: {:?}", began.elapsed());
    assert_eq!(std::fs::read_to_string(dir.0.join("exited")).ok().as_deref(), Some("done\n"), "it finished, not killed");
}

#[cfg(unix)]
#[tokio::test]
async fn a_spare_can_finish_its_eof_hook_after_filling_stderr() {
    let (dir, session) = scratch("stderr");
    let mut command = Command::new("sh");
    command
        .args(["-c", "cat >/dev/null && dd if=/dev/zero bs=4096 count=64 >&2 && echo done > exited"])
        .current_dir(&dir.0)
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    retire_spawned(&session, &dir.0, command);
    tokio::time::timeout(SPARE_RETIRE_WAIT * 3 / 4, await_exit_patiently(&session))
        .await
        .expect("stderr blocked the spare's graceful exit")
        .unwrap();
    assert_eq!(std::fs::read_to_string(dir.0.join("exited")).unwrap(), "done\n");
}

#[cfg(unix)]
#[tokio::test]
async fn session_quiescence_kills_a_pooled_spare_before_its_eof_hook_can_run() {
    let (dir, session) = scratch("quiesce");
    let pool = Pool::default();
    let child = Command::new("sh")
        .args(["-c", "echo ready > ready; cat >/dev/null; sleep 0.3; echo done > exited"])
        .current_dir(&dir.0)
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let pid = child.id().unwrap();
    let spare = test_spare(child, &dir.0);
    launched(&session);
    assert!(super::spawn::register(&pool, &session, epoch(&session), spare));
    assert!(test_support::eventually(|| dir.0.join("ready").exists()).await);

    // Until the earlier exit clears, the reaper cannot hurry a graceful retirement.
    // Closing stdin before killing the spare would give its hook time to finish.
    let previous = pending_in_cwd(&session, None);
    tokio::time::timeout(SPARE_RETIRE_WAIT * 3 / 4, async {
        let (result, ()) = tokio::join!(quiesce_in(&pool, &session), async {
            tokio::time::sleep(Duration::from_millis(600)).await;
            drop(previous);
        });
        result.unwrap();
    })
    .await
    .expect("quiescence waited for a graceful retirement");
    test_support::assert_process_gone(pid);
    assert!(!dir.0.join("exited").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn same_task_replacement_kills_the_old_spare_before_its_eof_hook_can_run() {
    let (dir, session) = scratch("replace");
    let pool = Pool::default();
    let old_child = Command::new("sh")
        .args(["-c", "echo ready > ready; cat >/dev/null; sleep 0.3; echo done > exited"])
        .current_dir(&dir.0)
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let old_pid = old_child.id().unwrap();
    launched(&session);
    assert!(super::spawn::register(&pool, &session, epoch(&session), test_spare(old_child, &dir.0)));
    assert!(test_support::eventually(|| dir.0.join("ready").exists()).await);

    // Until the earlier exit clears, the reaper cannot hurry a graceful retirement, and the
    // old spare's hook (about 0.3 s after stdin closes) would finish well inside 600 ms.
    let previous = pending_in_cwd(&session, None);
    let new_child = stubborn(&dir.0).stderr(Stdio::piped()).kill_on_drop(true).spawn().unwrap();
    let new_pid = new_child.id().unwrap();
    assert!(super::spawn::register(&pool, &session, epoch(&session), test_spare(new_child, &dir.0)));
    tokio::time::timeout(SPARE_RETIRE_WAIT * 3 / 4, async {
        let (result, ()) = tokio::join!(await_exit_patiently(&session), async {
            tokio::time::sleep(Duration::from_millis(600)).await;
            drop(previous);
        });
        result.unwrap();
    })
    .await
    .expect("the replaced spare was left to a graceful retirement");
    test_support::assert_process_gone(old_pid);
    assert!(!dir.0.join("exited").exists(), "the replaced spare was killed, not left to finish its hook");

    quiesce_in(&pool, &session).await.unwrap();
    test_support::assert_process_gone(new_pid);
}

/// Every platform: a spare replaced for the same task is killed by `retire_now`. Nothing hurries
/// a graceful retirement here (`await_exit_patiently`), so the stubborn old spare ignoring stdin
/// EOF would run out `SPARE_RETIRE_WAIT` (2 s) past this 1.5 s timeout; only a kill finishes inside.
#[tokio::test]
async fn same_task_replacement_kills_the_old_spare_at_once() {
    let (dir, session) = scratch("replace-any");
    let pool = Pool::default();
    let old_child = stubborn(&dir.0).kill_on_drop(true).spawn().unwrap();
    let old_pid = old_child.id().unwrap();
    launched(&session);
    assert!(super::spawn::register(&pool, &session, epoch(&session), test_spare(old_child, &dir.0)));

    let new_child = stubborn(&dir.0).kill_on_drop(true).spawn().unwrap();
    let new_pid = new_child.id().unwrap();
    assert!(super::spawn::register(&pool, &session, epoch(&session), test_spare(new_child, &dir.0)));
    tokio::time::timeout(SPARE_RETIRE_WAIT * 3 / 4, await_exit_patiently(&session))
        .await
        .expect("the replaced spare was left to a graceful retirement")
        .unwrap();
    test_support::assert_process_gone(old_pid);

    quiesce_in(&pool, &session).await.unwrap();
    test_support::assert_process_gone(new_pid);
}

/// Every platform: a duplicate start for the same launch (one task, one kind) while its alive,
/// unexpired spare is pooled is skipped before anything spawns, so the spare is never replaced.
#[tokio::test]
async fn a_second_start_for_the_same_launch_is_skipped_while_an_alive_spare_is_pooled() {
    for renew in [None, test_support::lead(Arc::new(|| true))] {
        let session = format!("warm-duplicate-start-{}", uuid::Uuid::new_v4());
        let config = RunConfig { session_id: session.clone(), ..crate::providers::tests::config("claude") };
        let life = Lifecycle { idle: Duration::from_secs(3600), ..test_support::stub() };
        launched(&session);
        let launch = epoch(&session);
        let first = super::spawn::start(life, config.clone(), Vec::new(), HashSet::new(), launch, renew.clone(), 0).await;
        assert_eq!(first, Ok(true), "the first start pools a spare");
        let pid = test_support::pid_of(&spares(life.pool).spares[&session]);
        let second = super::spawn::start(life, config.clone(), Vec::new(), HashSet::new(), launch, renew.clone(), 0).await;
        assert_eq!(second, Ok(false), "the duplicate start is skipped");
        assert_eq!(test_support::stub_starts(&session), 1, "the duplicate never spawned a process");
        assert_eq!(test_support::pid_of(&spares(life.pool).spares[&session]), pid, "the pooled spare was kept");
        // A newer launch is not a duplicate: it replaces the old-launch spare cleanly.
        launched(&session);
        let next_launch = epoch(&session);
        let replaced = super::spawn::start(life, config, Vec::new(), HashSet::new(), next_launch, renew, 0).await;
        assert_eq!(replaced, Ok(true), "a newer launch still prepares a fresh spare");
        assert_eq!(test_support::stub_starts(&session), 2);
        let next_pid = test_support::pid_of(&spares(life.pool).spares[&session]);
        assert_ne!(next_pid, pid);
        await_exit_patiently(&session).await.unwrap();
        test_support::assert_process_gone(pid);
        quiesce_in(life.pool, &session).await.unwrap();
        test_support::assert_process_gone(next_pid);
    }
}
