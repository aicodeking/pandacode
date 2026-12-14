//! The global task-mode gate is never held across slow Design or Git work, task starts
//! never wait on it while holding `agents`, and the local-mount rule binds Design only.
use super::*;
use std::sync::{atomic::AtomicBool, mpsc};
use std::time::Duration;

const PATIENCE: Duration = Duration::from_secs(10);

/// A task in the shared test project (the system temp folder), ready to start.
fn startable_task() -> (Arc<crate::AppState>, String) {
    let (state, project_id) = crate::concurrent_task_tests::test_state();
    let task = state
        .store
        .lock()
        .unwrap()
        .create_session(&project_id, "codex", "default", "ask")
        .unwrap();
    (state, task.id)
}

fn start(state: &crate::AppState, session_id: &str) -> Result<()> {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    crate::prepare_task_run(
        state,
        session_id.to_owned(),
        Some("Start".into()),
        Vec::new(),
        tx,
        Arc::new(AtomicBool::new(false)),
    )
    .map(drop)
}

/// Starts `slow` on another thread, waits until it is inside its write, and returns the
/// sender that lets it finish.
fn hold_slow_write<'scope>(
    scope: &'scope std::thread::Scope<'scope, '_>,
    slow: impl FnOnce(&dyn Fn()) -> Result<()> + Send + 'scope,
) -> (
    mpsc::Sender<()>,
    std::thread::ScopedJoinHandle<'scope, Result<()>>,
) {
    let (entered, inside) = mpsc::channel();
    let (finish, release) = mpsc::channel::<()>();
    let writer = scope.spawn(move || {
        slow(&|| {
            entered.send(()).unwrap();
            release.recv_timeout(PATIENCE).unwrap();
        })
    });
    inside
        .recv_timeout(PATIENCE)
        .expect("the slow write started");
    (finish, writer)
}

#[test]
fn slow_design_writes_do_not_block_task_start_in_another_checkout() {
    let design = checkout();
    let store = Mutex::new(crate::storage::Store::open(Path::new(":memory:")).unwrap());
    let (project, session) = {
        let db = store.lock().unwrap();
        let project = db.add_project(&design.0).unwrap();
        let session = db
            .create_session(&project.id, "codex", "default", "ask")
            .unwrap();
        (project, session)
    };
    let token = checkout_token(&design.0).unwrap();
    for agent in [false, true] {
        let (state, task) = startable_task();
        std::thread::scope(|scope| {
            let (finish, writer) = hold_slow_write(scope, |slow_fsync| {
                if agent {
                    with_agent_write_checkout(
                        &store,
                        &session.id,
                        &project.id,
                        &design.0,
                        &token,
                        || {
                            slow_fsync();
                            Ok(())
                        },
                    )
                } else {
                    with_desktop_mutation_checkout(
                        &store,
                        &project.id,
                        Some(&session.id),
                        &design.0,
                        Some(&token),
                        |_| {
                            slow_fsync();
                            Ok(())
                        },
                    )
                }
            });
            // The write is still in its slow phase: the global gate must already be free.
            let (started, result) = mpsc::channel();
            let starter = {
                let (state, task) = (&state, &task);
                scope.spawn(move || started.send(start(state, task)).unwrap())
            };
            let outcome = result.recv_timeout(PATIENCE);
            finish.send(()).unwrap();
            writer.join().unwrap().unwrap();
            starter.join().unwrap();
            outcome
                .expect("task start waited for a Design write in another checkout")
                .unwrap();
        });
    }
}

#[test]
fn task_start_never_waits_on_the_mode_gate_while_holding_agents() {
    let (state, task) = startable_task();
    std::thread::scope(|scope| {
        // A Design or Connect check holds the read side.
        let reader = crate::task_mode_gate::read();
        let (started, result) = mpsc::channel();
        let starter = {
            let (state, task) = (&state, &task);
            scope.spawn(move || started.send(start(state, task)).unwrap())
        };
        std::thread::sleep(Duration::from_millis(50));
        assert!(
            matches!(result.try_recv(), Err(mpsc::TryRecvError::Empty)),
            "the start must wait for the gate"
        );
        // While the start waits, the agents registry is free (a waiter that kept it would
        // deadlock against this thread, which holds the gate).
        let (locked, registry) = mpsc::channel();
        let agents = state.agents.clone();
        scope.spawn(move || {
            drop(agents.lock().unwrap());
            locked.send(()).unwrap();
        });
        let registry_free = registry.recv_timeout(PATIENCE);
        // Release the gate before asserting, so a failure cannot leave the scope hanging.
        drop(reader);
        registry_free.expect("task start held `agents` while waiting on the mode gate");
        result.recv_timeout(PATIENCE).unwrap().unwrap();
        starter.join().unwrap();
    });
    assert!(state.agents.lock().unwrap().contains_key(&task));
}

#[cfg(unix)]
fn git(root: &Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=PandaCode",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .current_dir(root)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

#[cfg(unix)]
#[test]
fn network_mounts_refuse_design_but_not_search_git_or_recovery_checks() {
    let t = checkout();
    git(&t.0, &["init", "-q", "-b", "main"]);
    fs::write(t.0.join("notes.txt"), "needle in a haystack\n").unwrap();
    git(&t.0, &["add", "notes.txt"]);
    git(&t.0, &["commit", "-q", "-m", "first"]);
    git(&t.0, &["branch", "other"]);

    crate::tool_images::with_simulated_remote_mounts(|| {
        // Design keeps the local-mount rule for writes and for its checkout opens.
        assert_eq!(
            open_checkout_dir(&t.0).err().as_deref(),
            Some("Checkout is unavailable.")
        );
        assert!(write(&t.0, "home", "<p>Remote</p>").is_err());
        assert!(!t.0.join(DIR).exists());

        // Search, Git and the recovery check confine the same way but accept the mount.
        let pinned = with_any_mount(|| open_checkout_dir(&t.0)).unwrap();
        assert_eq!(pinned.canonical_path(), t.0.as_path());
        let found = crate::workspace::search_text(&t.0, "needle", false, false, false).unwrap();
        assert_eq!(found.files.len(), 1);
        let switched =
            crate::workspace::git_switch(&t.0, "other", crate::workspace::Trust::Desktop).unwrap();
        assert_eq!(switched.current, "other");
        assert_eq!(
            with_any_mount(|| with_recovered_design(&t.0, || Ok("ran"))),
            Ok("ran")
        );
        // Outside the widened scope, recovery still refuses the remote checkout.
        assert!(with_recovered_design(&t.0, || Ok(())).is_err());
    });
    assert!(fs::read_to_string(t.0.join(".git/HEAD"))
        .unwrap()
        .contains("refs/heads/other"));
}

#[test]
fn git_actions_report_git_errors_for_a_folder_inside_a_repository() {
    let t = checkout();
    let nested = t.0.join("nested");
    fs::create_dir(&nested).unwrap();
    #[cfg(unix)]
    git(&t.0, &["init", "-q", "-b", "main"]);
    let error = crate::workspace::git_switch(&nested, "main", crate::workspace::Trust::Desktop)
        .unwrap_err();
    assert_eq!(
        error,
        "Open the Git repository's root folder to use Git actions"
    );
}

#[cfg(any(unix, windows))]
#[test]
fn git_pointers_stay_on_the_checkout_share_under_any_mount() {
    #[cfg(unix)]
    let (checkout, same, other, local) = (
        Path::new("/net/host/repo"),
        Path::new("/net/host/repo.git"),
        Path::new("/net/elsewhere/repo.git"),
        Path::new("/srv/repo.git"),
    );
    #[cfg(windows)]
    let (checkout, same, other, local) = (
        Path::new(r"\\server\share\repo"),
        Path::new(r"\\?\UNC\SERVER\share\repo.git"),
        Path::new(r"\\server\other\repo.git"),
        Path::new(r"C:\repo.git"),
    );
    assert!(!git_path_allowed(same, checkout));
    assert!(git_path_allowed(local, checkout));
    with_any_mount(|| {
        assert!(git_path_allowed(same, checkout));
        assert!(!git_path_allowed(other, checkout));
        assert!(git_path_allowed(local, checkout));
    });
}
