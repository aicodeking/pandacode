//! Unit tests of `exit.rs`: the background-reap marker, pending exits, hurry and checkout
//! waits, and (on Windows) a clean run reaped in the background.
use super::*;
use super::super::{read_stderr, StderrReader};
use std::process::Stdio;
use tokio::process::Command;

/// A fresh folder under the temp dir, removed on drop (after the test's processes are gone).
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("pandacode-exit-x-{name}-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn unique(name: &str) -> String {
    format!("exit-x-{name}-{}", uuid::Uuid::new_v4().simple())
}

#[tokio::test]
async fn the_background_reap_marker_defaults_on_and_fails_closed() {
    let dir = Scratch::new("reap-marker");
    let background_reap_enabled_in = |dir: Result<PathBuf, String>| crate::app_marker::default_on_in(dir, BACKGROUND_REAP_OFF_FILE);
    assert!(background_reap_enabled_in(Ok(dir.0.clone())), "absent: on");
    std::fs::write(dir.0.join(BACKGROUND_REAP_OFF_FILE), b"").unwrap();
    assert!(!background_reap_enabled_in(Ok(dir.0.clone())), "present: off");
    let file = dir.0.join("not-a-folder");
    std::fs::write(&file, b"").unwrap();
    assert!(!background_reap_enabled_in(Ok(file)), "an unreadable settings folder fails closed");
    assert!(!background_reap_enabled_in(Err("no app data".into())), "an unknown one too");
    assert!(background_reap_enabled_off_runtime().await, "tests without an app handle default on");
    for enabled in [false, true] {
        BACKGROUND_REAP_OVERRIDE.with(|value| value.set(Some(enabled)));
        assert_eq!(background_reap_enabled_off_runtime().await, enabled);
    }
    BACKGROUND_REAP_OVERRIDE.with(|value| value.set(None));
}

/// A child that idles for 30 s, ignores stdin closing and dies only when stopped.
fn idle_cmd(cwd: &Path) -> Command {
    #[cfg(unix)]
    let mut command = {
        let mut command = Command::new("sleep");
        command.arg("30");
        // Its own group, as a launch's CLI has: the reap signals the group.
        command.process_group(0);
        command
    };
    #[cfg(windows)]
    let mut command = {
        let mut command = Command::new("ping");
        command.args(["-n", "30", "127.0.0.1"]);
        command
    };
    command
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    command
}

/// Spawns `idle_cmd()` in `cwd` and hands it to `reap` under `session_id`, as a clean run does.
fn spawn_reaped(session_id: &str, cwd: &Path) {
    let mut child = idle_cmd(cwd).spawn().expect("the idle child starts");
    let group = ProcessGroup::register(child.id());
    let (stdin, stdout, stderr) = (child.stdin.take().unwrap(), child.stdout.take().unwrap(), child.stderr.take().unwrap());
    reap(Reaped {
        session_id: session_id.to_owned(),
        cwd: Some(cwd.to_path_buf()),
        child,
        stdin,
        stdout,
        group,
        stderr: StderrReader(tokio::spawn(read_stderr(stderr))),
    });
}

/// The recorded folders of `session_id`'s pending exits, from one `pending_exits()` snapshot.
fn pending_for(session_id: &str) -> Vec<Option<PathBuf>> {
    pending_exits().into_iter().filter(|(id, _)| id == session_id).map(|(_, cwd)| cwd).collect()
}

#[tokio::test]
async fn reap_registers_cwd_and_await_exit_hurries_and_clears() {
    let scratch = Scratch::new("reap");
    let session = unique("reap");
    spawn_reaped(&session, &scratch.0);
    assert_eq!(pending_for(&session), vec![Some(scratch.0.clone())], "registered at once, with its folder");
    assert!(pending_exits().contains(&(session.clone(), Some(scratch.0.clone()))));
    let began = Instant::now();
    tokio::time::timeout(Duration::from_secs(10), await_exit(&session))
        .await
        .expect("await_exit never finished")
        .expect("await_exit failed");
    // Hurried: stopped from `EXIT_WAIT` after the reap, not left to `BACKGROUND_EXIT_WAIT`.
    assert!(began.elapsed() < BACKGROUND_EXIT_WAIT, "not hurried: {:?}", began.elapsed());
    assert!(pending_for(&session).is_empty(), "the exit is cleared once awaited");
    assert!(!exit_registry().lock().unwrap_or_else(|p| p.into_inner()).contains_key(&session));
    assert!(!hurries().lock().unwrap_or_else(|p| p.into_inner()).contains_key(&session), "its hurry signal is dropped too");
}

#[tokio::test]
async fn reap_chains_behind_an_earlier_pending_exit_and_waits_for_both() {
    let scratch = Scratch::new("chain");
    let session = unique("chain");
    let earlier = pending_in_cwd(&session, Some(scratch.0.clone()));
    spawn_reaped(&session, &scratch.0);
    assert_eq!(pending_for(&session).len(), 2, "both exits are registered, oldest first");
    let waiter = tokio::spawn({
        let session = session.clone();
        async move { await_exit(&session).await }
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!waiter.is_finished(), "await_exit returned while the earlier exit was pending");
    assert_eq!(pending_for(&session).len(), 2, "the reap waits behind the earlier exit");
    drop(earlier);
    tokio::time::timeout(Duration::from_secs(10), waiter)
        .await
        .expect("await_exit never finished")
        .expect("the waiter panicked")
        .expect("await_exit failed");
    assert!(pending_for(&session).is_empty(), "both exits are cleared");
    assert!(!exit_registry().lock().unwrap_or_else(|p| p.into_inner()).contains_key(&session));
}

#[tokio::test]
async fn await_exits_in_waits_for_reaped_child_in_nested_folder_without_blocking_other_folder() {
    let scratch = Scratch::new("nested");
    let root = scratch.0.join("root");
    let sub = root.join("sub");
    let other = scratch.0.join("other");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let session = unique("nested");
    spawn_reaped(&session, &sub);
    let began = Instant::now();
    tokio::time::timeout(Duration::from_secs(1), await_exits_in(&other))
        .await
        .expect("another folder's wait was blocked")
        .expect("await_exits_in failed for another folder");
    assert!(began.elapsed() < Duration::from_secs(1));
    tokio::time::timeout(Duration::from_secs(10), await_exits_in(&root))
        .await
        .expect("await_exits_in never finished")
        .expect("await_exits_in failed");
    assert!(pending_for(&session).is_empty(), "the nested exit is waited for and cleared");
}

#[tokio::test]
async fn await_all_exits_waits_for_multiple_reaped_sessions() {
    let scratch = Scratch::new("all");
    let first = unique("all-first");
    let second = unique("all-second");
    spawn_reaped(&first, &scratch.0);
    spawn_reaped(&second, &scratch.0);
    assert_eq!(pending_for(&first).len(), 1);
    assert_eq!(pending_for(&second).len(), 1);
    // Never fails or hangs: bounded by the cap even if another test holds an exit meanwhile.
    await_all_exits(EXIT_HARD_CAP).await;
    let registry = exit_registry().lock().unwrap_or_else(|p| p.into_inner());
    assert!(!registry.contains_key(&first) && !registry.contains_key(&second), "both reaped sessions are gone");
}

#[tokio::test]
async fn a_panicking_exit_task_still_clears_its_registration() {
    let scratch = Scratch::new("panic");
    let session = unique("panic");
    let (release, released) = tokio::sync::oneshot::channel::<()>();
    spawn_exit_in_cwd(&session, Some(scratch.0.clone()), async move {
        let _ = released.await;
        panic!("the exit task panics");
    });
    assert_eq!(pending_for(&session), vec![Some(scratch.0.clone())], "registered while it runs");
    release.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), await_exit(&session))
        .await
        .expect("a panicked exit left its waiters hanging")
        .expect("await_exit failed");
    assert!(pending_for(&session).is_empty(), "the panicked exit no longer keeps the checkout busy");
    assert!(!exit_registry().lock().unwrap_or_else(|p| p.into_inner()).contains_key(&session));
    assert!(!hurries().lock().unwrap_or_else(|p| p.into_inner()).contains_key(&session), "its hurry signal is dropped too");
}

#[test]
fn exit_note_reports_only_session_and_status_cross_platform() {
    #[cfg(unix)]
    let (failed, clean) = {
        use std::os::unix::process::ExitStatusExt;
        (std::process::ExitStatus::from_raw(1 << 8), std::process::ExitStatus::from_raw(0))
    };
    #[cfg(windows)]
    let (failed, clean) = {
        use std::os::windows::process::ExitStatusExt;
        (std::process::ExitStatus::from_raw(1), std::process::ExitStatus::from_raw(0))
    };
    assert!(!failed.success() && clean.success());
    assert!(exit_note("s1", clean).is_none(), "a clean exit logs nothing");
    let note = exit_note("s1", failed).unwrap();
    assert_eq!(note, format!("The CLI of session s1 exited with {failed} after finishing its turn"));
}

/// End to end on Windows: a clean Claude-family run returns at its `result` frame and its CLI
/// is reaped in the background, as on Unix (`exit_tests.rs`, which is Unix-only).
#[cfg(windows)]
mod windows_run {
    use super::super::super::{external_path, test_launch::run_process_with_tools, tests::config, AgentEvent, Sink};
    use super::*;
    use tokio::sync::mpsc::unbounded_channel;

    /// Answers the init request and the prompt, then idles for 30 s with stdin closed.
    const SCRIPT: &str = r#"
$null = [Console]::In.ReadLine()
[Console]::Out.WriteLine('{"type":"control_response","response":{"request_id":"pandacode-init","subtype":"success","response":{}}}')
[Console]::Out.Flush()
$null = [Console]::In.ReadLine()
[Console]::Out.WriteLine('{"type":"system","subtype":"init","session_id":"win-reap"}')
[Console]::Out.WriteLine('{"type":"result","subtype":"success","result":"done"}')
[Console]::Out.Flush()
Start-Sleep -Seconds 30
"#;

    #[tokio::test]
    async fn clean_claude_run_returns_before_exit_and_reaps_in_background_on_windows() {
        let scratch = Scratch::new("win-run");
        let script = scratch.0.join("cli.ps1");
        std::fs::write(&script, SCRIPT).unwrap();
        let session = unique("win-run");
        let mut config = config("claude");
        config.session_id = session.clone();
        config.cwd = scratch.0.clone();
        let expected_cwd = external_path(&config.cwd);
        // `-File`: any flags the launch appends (such as `--mcp-config`) become ignored script arguments.
        let mut command = Command::new("powershell");
        command.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"]).arg(script);
        // Kept open: a closed input after the spawn would end the run as a stop, which is never reaped.
        let (_input, receiver) = unbounded_channel();
        let sink: Sink = Arc::new(|_: AgentEvent| {});
        let began = Instant::now();
        tokio::time::timeout(Duration::from_secs(25), run_process_with_tools(config, sink, receiver, command, Vec::new(), None))
            .await
            .expect("the run waited for the CLI to exit")
            .expect("the clean run failed");
        assert!(began.elapsed() < Duration::from_secs(25), "returned at `result`, not after the 30 s idle");
        assert!(
            pending_exits().contains(&(session.clone(), Some(expected_cwd))),
            "the CLI is still exiting in the background, under its folder: {:?}",
            pending_exits()
        );
        tokio::time::timeout(Duration::from_secs(10), await_exit(&session))
            .await
            .expect("await_exit never finished")
            .expect("await_exit failed");
        assert!(pending_for(&session).is_empty(), "the reaped CLI is stopped and cleared");
    }
}

#[tokio::test]
async fn await_exits_in_waits_for_canonical_and_nested_cwds_only() {
    let base = std::env::temp_dir().join(format!("pandacode-exit-in-{}", uuid::Uuid::new_v4().simple()));
    let folder = base.join("chat");
    let nested = folder.join("sub");
    let elsewhere = base.join("other");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();

    let other_id = format!("exit-in-other-{}", uuid::Uuid::new_v4().simple());
    let same_id = format!("exit-in-same-{}", uuid::Uuid::new_v4().simple());
    let nested_id = format!("exit-in-nested-{}", uuid::Uuid::new_v4().simple());

    // An unrelated folder's pending exit does not block awaiting `folder`.
    let hold_other = hold_in_cwd_for_test(&other_id, elsewhere.clone());
    tokio::time::timeout(Duration::from_secs(2), await_exits_in(&folder))
        .await
        .expect("unrelated exit must not block")
        .unwrap();

    // A pending exit matching `folder` via canonical spelling (`.`) or a nested cwd blocks until released.
    let hold_same = hold_in_cwd_for_test(&same_id, folder.join("."));
    let hold_nested = hold_in_cwd_for_test(&nested_id, nested.clone());
    let waiter = tokio::spawn({
        let folder = folder.clone();
        async move { await_exits_in(&folder).await }
    });
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert!(!waiter.is_finished(), "must wait while matching exits are pending");

    drop(hold_same);
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert!(!waiter.is_finished(), "must still wait for nested exit in the same folder");

    drop(hold_nested);
    tokio::time::timeout(Duration::from_secs(2), waiter)
        .await
        .expect("waiter should complete once matching exits end")
        .unwrap()
        .unwrap();

    // Timeout bounds a stuck exit.
    let stuck_id = format!("exit-in-stuck-{}", uuid::Uuid::new_v4().simple());
    let hold_stuck = hold_in_cwd_for_test(&stuck_id, folder.clone());
    assert!(wait_in(exit_registry(), &folder, Duration::from_millis(60), false, WaitScope::Folder).await.is_err());
    drop(hold_stuck);
    await_exit(&stuck_id).await.unwrap();

    drop(hold_other);
    await_exit(&other_id).await.unwrap();
    let _ = std::fs::remove_dir_all(base);
}

#[tokio::test]
async fn before_tool_waits_only_for_canceled_tool_calls_never_for_unrelated_reaps() {
    let scratch = Scratch::new("before-tool-hurry");
    let clean_id = unique("clean-reap");
    let canceled_id = unique("canceled-tool");
    let active_id = unique("active-tool");

    let (clean_done, clean_exiting) = tokio::sync::watch::channel(());
    let (canceled_done, canceled_exiting) = tokio::sync::watch::channel(());
    let (_active_done, active_exiting) = tokio::sync::watch::channel(());

    let (clean_hurry_tx, clean_hurry_rx) = tokio::sync::watch::channel(false);
    let (canceled_hurry_tx, mut canceled_hurry_rx) = tokio::sync::watch::channel(false);
    let (active_hurry_tx, active_hurry_rx) = tokio::sync::watch::channel(false);
    {
        let mut all = hurries().lock().unwrap_or_else(|p| p.into_inner());
        all.insert(clean_id.clone(), vec![Arc::new(clean_hurry_tx)]);
        all.insert(canceled_id.clone(), vec![Arc::new(canceled_hurry_tx)]);
        all.insert(active_id.clone(), vec![Arc::new(active_hurry_tx)]);
    }

    let registry = Arc::new(Registry::default());
    {
        let mut entries = registry.lock().unwrap_or_else(|p| p.into_inner());
        entries.insert(
            clean_id.clone(),
            vec![ExitEntry {
                exiting: clean_exiting,
                cwd: Some(scratch.0.clone()),
                call_stopped: None,
            }],
        );
        entries.insert(
            canceled_id.clone(),
            vec![ExitEntry {
                exiting: canceled_exiting,
                cwd: Some(scratch.0.clone()),
                call_stopped: Some(Arc::new(AtomicBool::new(true))),
            }],
        );
        entries.insert(
            active_id.clone(),
            vec![ExitEntry {
                exiting: active_exiting,
                cwd: Some(scratch.0.clone()),
                call_stopped: Some(Arc::new(AtomicBool::new(false))),
            }],
        );
    }

    let waiter = tokio::spawn({
        let registry = registry.clone();
        let folder = scratch.0.clone();
        async move {
            wait_in(&registry, &folder, Duration::from_secs(5), true, WaitScope::BeforeTool).await
        }
    });

    tokio::time::timeout(Duration::from_secs(2), canceled_hurry_rx.wait_for(|&hurried| hurried))
        .await
        .expect("BeforeTool must hurry a canceled saved tool")
        .unwrap();
    assert!(!*clean_hurry_rx.borrow(), "BeforeTool must not hurry an unrelated turn-end reap");
    assert!(!*active_hurry_rx.borrow(), "BeforeTool must skip and not hurry an active saved tool");
    assert!(!waiter.is_finished(), "BeforeTool must wait for the canceled tool");

    // The canceled tool is gone: the turn-end reap and the active tool still pending in the same
    // checkout must not delay the tool.
    drop(canceled_done);
    tokio::time::timeout(Duration::from_secs(2), waiter)
        .await
        .expect("BeforeTool must not wait for an unrelated turn-end reap or an active tool")
        .unwrap()
        .unwrap();
    assert!(!*clean_hurry_rx.borrow(), "unrelated turn-end reap was never hurried");
    assert!(!*active_hurry_rx.borrow(), "active tool was never hurried");

    // With only the unrelated reap pending, BeforeTool returns at once.
    let reap_only = Registry::default();
    reap_only.lock().unwrap_or_else(|p| p.into_inner()).insert(
        clean_id.clone(),
        vec![ExitEntry { exiting: clean_done.subscribe(), cwd: Some(scratch.0.clone()), call_stopped: None }],
    );
    tokio::time::timeout(
        Duration::from_secs(2),
        wait_in(&reap_only, &scratch.0, Duration::from_secs(5), true, WaitScope::BeforeTool),
    )
    .await
    .expect("a pending turn-end reap alone must not delay BeforeTool")
    .unwrap();
    assert!(!*clean_hurry_rx.borrow(), "unrelated turn-end reap stays unhurried");
    drop(clean_done);

    // WaitScope::Checkout with hurry=true must still hurry clean background reaps.
    let (checkout_clean_done, checkout_clean_exiting) = tokio::sync::watch::channel(());
    let checkout_clean_id = unique("checkout-clean-reap");
    let (checkout_hurry_tx, mut checkout_hurry_rx) = tokio::sync::watch::channel(false);
    hurries()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(checkout_clean_id.clone(), vec![Arc::new(checkout_hurry_tx)]);
    let checkout_registry = Arc::new(Registry::default());
    checkout_registry
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(
            checkout_clean_id.clone(),
            vec![ExitEntry {
                exiting: checkout_clean_exiting,
                cwd: Some(scratch.0.clone()),
                call_stopped: None,
            }],
        );
    let checkout_waiter = tokio::spawn({
        let registry = checkout_registry.clone();
        let folder = scratch.0.clone();
        async move {
            wait_in(&registry, &folder, Duration::from_secs(5), true, WaitScope::Checkout).await
        }
    });
    tokio::time::timeout(Duration::from_secs(2), checkout_hurry_rx.wait_for(|&hurried| hurried))
        .await
        .expect("Checkout wait with hurry=true must still hurry a clean background reap")
        .unwrap();
    drop(checkout_clean_done);
    tokio::time::timeout(Duration::from_secs(2), checkout_waiter)
        .await
        .expect("Checkout wait should finish once the clean reap exits")
        .unwrap()
        .unwrap();

    let mut all = hurries().lock().unwrap_or_else(|p| p.into_inner());
    all.remove(&clean_id);
    all.remove(&canceled_id);
    all.remove(&active_id);
    all.remove(&checkout_clean_id);
}
