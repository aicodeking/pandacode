//! Desktop checkout reservations for moving a task into a worktree and switching branches,
//! moved out of `lib.rs` unchanged: each re-resolves the task's checkout after reserving it.
//! The Tauri commands that call these stay in `lib.rs`.
use crate::{blocking, checkout_busy, providers, skill_manager, workspace, AppState, Result};
use crate::storage::{Session, Store};
use std::path::PathBuf;

pub(crate) async fn attach_worktree_in_state(
    state: &AppState,
    session_id: &str,
    branch: String,
    base: Option<String>,
    existing: bool,
) -> Result<Session> {
    attach_worktree_in_state_with(
        state,
        session_id,
        branch,
        base,
        existing,
        workspace::create_worktree_with,
        Store::attach_worktree,
    )
    .await
}

fn attachable_checkout(store: &Store, session_id: &str) -> Result<PathBuf> {
    if !store.worktree_attachable(session_id)? {
        return Err("This conversation already started. Create a new task in a worktree instead.".into());
    }
    let task = store.session(session_id)?;
    store.workspace_root(&task.project_id, Some(session_id))
}

pub(crate) async fn attach_worktree_in_state_with(
    state: &AppState,
    session_id: &str,
    branch: String,
    base: Option<String>,
    existing: bool,
    create: impl FnOnce(&std::path::Path, &str, Option<&str>, bool) -> Result<workspace::Worktree> + Send + 'static,
    attach: impl FnOnce(&Store, &str, &std::path::Path, &str) -> Result<Session> + Send + 'static,
) -> Result<Session> {
    const CHANGED: &str = "This task's checkout changed while preparing the worktree. Try again.";
    let sid = session_id.to_owned();
    let (root, reservation) = reserve_current_desktop_checkout(
        state,
        move |store| attachable_checkout(store, &sid),
        "Wait for the agent to finish before moving this task into a worktree.",
        CHANGED,
    )
    .await?;
    let store = state.store.clone();
    let session_id = session_id.to_owned();
    blocking(move || {
        // The source must stay reserved until the task points to the new worktree.
        let _reservation = reservation;
        let worktree = create(&root, &branch, base.as_deref(), existing)?;
        let attached = (|| {
            let store = store.lock().map_err(|e| e.to_string())?;
            if attachable_checkout(&store, &session_id)? != root {
                return Err(CHANGED.into());
            }
            attach(&store, &session_id, &worktree.path, &worktree.branch)
        })()
        .map_err(|error| {
            format!("Worktree created at {}, but the task could not be updated: {error}", worktree.path.display())
        });
        skill_manager::projects_changed();
        attached
    })
    .await
}

/// Resolve again after reserving because a task may have moved since the first lookup.
async fn reserve_current_desktop_checkout(
    state: &AppState,
    resolve: impl Fn(&Store) -> Result<PathBuf> + Clone + Send + 'static,
    busy: &'static str,
    changed: &'static str,
) -> Result<(PathBuf, checkout_busy::Reservation)> {
    let read_root = || {
        let store = state.store.clone();
        let resolve = resolve.clone();
        blocking(move || {
            let store = store.lock().map_err(|e| e.to_string())?;
            resolve(&store)
        })
    };
    let deadline = checkout_busy::exit_deadline();
    for _ in 0..4 {
        let root = read_root().await?;
        let reservation =
            checkout_busy::reserve_checkouts_patiently_until(state, vec![root.clone()], busy, deadline).await?;
        if read_root().await? == root {
            return Ok((root, reservation));
        }
        drop(reservation);
    }
    Err(changed.into())
}

pub(crate) async fn switch_branch_with(
    state: &AppState,
    project_id: &str,
    session_id: Option<&str>,
    branch: String,
    trust: workspace::Trust,
    switch: impl FnOnce(&std::path::Path, &str, workspace::Trust) -> Result<workspace::BranchList> + Send + 'static,
) -> Result<workspace::BranchList> {
    const BUSY: &str = "Wait for the agent to finish before switching branches.";
    let project_id = project_id.to_owned();
    let session_id = session_id.map(str::to_owned);
    let (root, reservation) = reserve_current_desktop_checkout(
        state,
        move |store| {
            if let Some(id) = &session_id {
                let task = store.session(id)?;
                if task.worktree_path.is_some() {
                    return Err("This task works in its own worktree; its branch stays as it is.".into());
                }
            }
            store.workspace_root(&project_id, session_id.as_deref())
        },
        BUSY,
        "This task's checkout changed while preparing to switch branches. Try again.",
    )
    .await?;
    providers::end_lingering_in_checkout(&root).await;
    providers::quiesce_spares_in_checkout(&root).await?;
    checkout_busy::ensure_checkouts_idle(state, std::slice::from_ref(&root), BUSY).await?;
    blocking(move || {
        let _reservation = reservation;
        switch(&root, &branch, trust)
    })
    .await
}

#[cfg(all(test, unix))]
mod switch_branch_tests {
    use super::switch_branch_with;
    use crate::{checkout_busy, provider_settings, providers, storage::Store, workspace, AppState};
    use std::os::unix::fs::PermissionsExt;
    use std::sync::{Arc, Mutex};
    use tokio::sync::mpsc::unbounded_channel;

    const LINGERING_CHILD_ENV: &str = "PANDACODE_DESKTOP_SWITCH_LINGERING_CHILD";

    #[test]
    fn desktop_switch_branch_ends_lingering_agent_before_git_runs() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "lib_checkout::switch_branch_tests::desktop_switch_branch_ends_lingering_agent_before_git_runs_child",
                "--exact",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(LINGERING_CHILD_ENV, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "desktop switch lingering test failed:\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[tokio::test]
    #[ignore = "started by desktop_switch_branch_ends_lingering_agent_before_git_runs in its own process"]
    async fn desktop_switch_branch_ends_lingering_agent_before_git_runs_child() {
        if std::env::var_os(LINGERING_CHILD_ENV).is_none() {
            return;
        }
        let checkout = checkout_busy::test_support::Checkout::new();
        let settings_dir = std::env::temp_dir().join(format!(
            "pandacode-desktop-switch-linger-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&settings_dir).unwrap();
        let pid_file = settings_dir.join("agent.pid");
        let exe = settings_dir.join("fake-antigravity");
        const SCRIPT: &str = r#"#!/bin/sh
printf '%s\n' "$$" > '__PID_FILE__'
read -r a
printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"close":{}}}}}'
read -r a
printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s","configOptions":[{"id":"mode","category":"mode","type":"select","currentValue":"default","options":[{"value":"default"}]}]}}'
read -r a
printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}'
while read -r a; do case "$a" in *session/close*) break;; esac; done
printf '%s\n' '{"jsonrpc":"2.0","id":9,"result":{}}'
exit 0
"#;
        let script = SCRIPT.replace("__PID_FILE__", pid_file.to_str().unwrap());
        std::fs::write(&exe, script).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let settings = serde_json::json!({ "executablePaths": { "antigravity": exe } });
        std::fs::write(settings_dir.join("provider-settings.json"), settings.to_string()).unwrap();
        provider_settings::setup(&settings_dir).unwrap();

        let linger_id = format!("desktop-switch-linger-{}", uuid::Uuid::new_v4().simple());
        let mut cfg = providers::tests::config("antigravity");
        cfg.session_id = linger_id.clone();
        cfg.cwd = checkout.pkg_b.clone();
        let (input, receiver) = unbounded_channel();
        let sink: providers::Sink = Arc::new(move |_| {
            let _ = &input;
        });
        providers::run(cfg, sink, receiver).await.unwrap();

        let pid: u32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(
            !providers::process_gone_for_test(pid),
            "the lingering agent must still be running before switch"
        );

        let state = AppState {
            store: Arc::new(Mutex::new(Store::open(std::path::Path::new(":memory:")).unwrap())),
            agents: Default::default(),
            terminals: Default::default(),
            shutdown: Default::default(),
        };
        let project = state.store.lock().unwrap().add_project(&checkout.pkg_a).unwrap();
        let agents = state.agents.clone();
        let switched = switch_branch_with(
            &state,
            &project.id,
            None,
            "next".into(),
            workspace::Trust::Desktop,
            move |root, branch, _| {
                if !providers::process_gone_for_test(pid) {
                    return Err("The lingering agent must exit before switching branches.".into());
                }
                assert!(checkout_busy::checkout_reserved(&agents, root));
                Ok(workspace::BranchList {
                    current: branch.into(),
                    branches: vec![branch.into()],
                    default_branch: String::new(),
                })
            },
        )
        .await;
        providers::end_lingering(&linger_id).await;
        let _ = std::fs::remove_dir_all(&settings_dir);
        assert_eq!(switched.unwrap().current, "next");
    }
}

#[cfg(test)]
mod desktop_checkout_tests {
    use crate::checkout_busy::{
        checkout_reserved, prepare_checkout_for_checks, reserve_idle_checkouts,
        test_support::Checkout, CHECKS_RUNNING, OPERATION_RUNNING, RUN_SHUTTING_DOWN,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    fn test_state() -> crate::AppState {
        crate::AppState {
            store: Arc::new(Mutex::new(crate::storage::Store::open(std::path::Path::new(":memory:")).unwrap())),
            agents: Default::default(),
            terminals: Default::default(),
            shutdown: Default::default(),
        }
    }

    /// A checkout held only by Turn checks names them; a running agent keeps the desktop agent
    /// wording and an active operation uses `OPERATION_RUNNING`.
    #[tokio::test]
    async fn desktop_branch_switch_uses_blocker_specific_refusals() {
        let checkout = Checkout::new();
        let state = test_state();
        let (project, task) = {
            let store = state.store.lock().unwrap();
            let project = store.add_project(&checkout.root).unwrap();
            let task = store.create_session(&project.id, "claude", "default", "ask").unwrap();
            (project, task)
        };
        let attempt = || {
            crate::switch_branch_with(
                &state,
                &project.id,
                None,
                "next".into(),
                crate::workspace::Trust::Desktop,
                |_, _, _| panic!("a busy checkout must refuse the switch before git runs"),
            )
        };

        let check = prepare_checkout_for_checks(&state, "checks", &checkout.root).await.unwrap();
        assert_eq!(attempt().await.unwrap_err(), CHECKS_RUNNING);

        // With a live agent running beside Turn checks, the agent wording wins.
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        state.agents.lock().unwrap().insert(task.id.clone(), crate::RunningAgent::new(tx, Arc::default()));
        assert_eq!(
            attempt().await.unwrap_err(),
            "Wait for the agent to finish before switching branches.",
        );
        drop(check);
        assert_eq!(
            attempt().await.unwrap_err(),
            "Wait for the agent to finish before switching branches.",
        );
        state.agents.lock().unwrap().remove(&task.id);

        let operation = reserve_idle_checkouts(&state, vec![checkout.pkg_b.clone()], "busy").await.unwrap();
        assert_eq!(attempt().await.unwrap_err(), OPERATION_RUNNING);
        drop(operation);
    }

    #[tokio::test]
    async fn desktop_attach_worktree_uses_blocker_specific_refusals() {
        let checkout = Checkout::new();
        let state = test_state();
        let (task, sibling) = {
            let store = state.store.lock().unwrap();
            let project = store.add_project(&checkout.root).unwrap();
            let task = store.create_session(&project.id, "claude", "default", "ask").unwrap();
            let sibling = store.create_session(&project.id, "claude", "default", "ask").unwrap();
            (task, sibling)
        };
        let attempt = || {
            crate::attach_worktree_in_state(&state, &task.id, "next".into(), None, false)
        };

        let check = prepare_checkout_for_checks(&state, "checks", &checkout.root).await.unwrap();
        assert_eq!(attempt().await.unwrap_err(), CHECKS_RUNNING);
        drop(check);

        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        state.agents.lock().unwrap().insert(sibling.id.clone(), crate::RunningAgent::new(tx, Arc::default()));
        assert_eq!(
            attempt().await.unwrap_err(),
            "Wait for the agent to finish before moving this task into a worktree.",
        );
        state.agents.lock().unwrap().remove(&sibling.id);

        let operation = reserve_idle_checkouts(&state, vec![checkout.pkg_b.clone()], "busy").await.unwrap();
        assert_eq!(attempt().await.unwrap_err(), OPERATION_RUNNING);
        drop(operation);
    }

    #[tokio::test]
    async fn desktop_checkout_waits_for_exit_instead_of_refusing_at_zero_ms() {
        let checkout = Checkout::new();
        let state = test_state();
        let project = state.store.lock().unwrap().add_project(&checkout.pkg_a).unwrap();
        let exit_id = format!("desktop-patient-{}", uuid::Uuid::new_v4());
        let hold = crate::providers::hold_exit_in_cwd_for_test(&exit_id, checkout.pkg_b.clone());

        let switching = crate::switch_branch_with(
            &state,
            &project.id,
            None,
            "next".into(),
            crate::workspace::Trust::Desktop,
            |_, branch, _| {
                Ok(crate::workspace::BranchList {
                    current: branch.into(),
                    branches: vec![branch.into()],
                    default_branch: String::new(),
                })
            },
        );
        tokio::pin!(switching);
        assert!(
            tokio::time::timeout(Duration::from_millis(80), &mut switching).await.is_err(),
            "desktop branch switch must wait for an overlapping exit instead of refusing at 0 ms",
        );
        assert!(
            checkout_reserved(&state.agents, &checkout.root),
            "reservation is published while waiting so retiring spares skip SessionEnd",
        );
        drop(hold);
        let list = tokio::time::timeout(Duration::from_secs(5), switching)
            .await
            .expect("switch finishes once the exit clears")
            .unwrap();
        assert_eq!(list.current, "next");
        assert!(!checkout_reserved(&state.agents, &checkout.root));
    }

    #[tokio::test]
    async fn desktop_checkout_revalidation_shares_one_exit_hard_cap() {
        let first_checkout = Checkout::new();
        let second_checkout = Checkout::new();
        let state = test_state();
        let exit_a = format!("desktop-reval-a-{}", uuid::Uuid::new_v4());
        let exit_b = format!("desktop-reval-b-{}", uuid::Uuid::new_v4());
        let hold_a = crate::providers::hold_exit_in_cwd_for_test(&exit_a, first_checkout.pkg_a.clone());
        let hold_b = crate::providers::hold_exit_in_cwd_for_test(&exit_b, second_checkout.pkg_a.clone());

        let reads = Arc::new(AtomicUsize::new(0));
        let first_root = first_checkout.root.clone();
        let second_root = second_checkout.root.clone();
        let started = tokio::time::Instant::now();
        let reserve = super::reserve_current_desktop_checkout(
            &state,
            {
                let reads = reads.clone();
                move |_| {
                    let step = reads.fetch_add(1, Ordering::SeqCst);
                    Ok(if step == 0 { first_root.clone() } else { second_root.clone() })
                }
            },
            "busy",
            "changed",
        );
        tokio::pin!(reserve);

        assert!(tokio::time::timeout(Duration::from_millis(50), &mut reserve).await.is_err());
        tokio::time::pause();
        tokio::time::advance(crate::providers::EXIT_HARD_CAP * 3 / 4).await;
        tokio::time::resume();
        drop(hold_a);

        assert!(tokio::time::timeout(Duration::from_millis(80), &mut reserve).await.is_err());
        assert!(reads.load(Ordering::SeqCst) >= 3, "reached the second checkout attempt");
        tokio::time::pause();
        let result = reserve.await;
        let elapsed = started.elapsed();
        tokio::time::resume();

        assert_eq!(result.err().as_deref(), Some(RUN_SHUTTING_DOWN));
        assert!(
            (crate::providers::EXIT_HARD_CAP..crate::providers::EXIT_HARD_CAP * 5 / 4).contains(&elapsed),
            "revalidation loop must share one EXIT_HARD_CAP, waited {elapsed:?}",
        );
        assert!(!checkout_reserved(&state.agents, &first_checkout.root));
        assert!(!checkout_reserved(&state.agents, &second_checkout.root));

        drop(hold_b);
        crate::providers::await_exit_patiently(&exit_a).await.unwrap();
        crate::providers::await_exit_patiently(&exit_b).await.unwrap();
    }
}
