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
        "Wait for the active operation in this folder to finish before moving this task into a worktree.",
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
    for _ in 0..4 {
        let root = read_root().await?;
        if let Some(blocker) = checkout_busy::active_agent_or_reserved_blocker(state, &root).await? {
            return Err(blocker.refusal(busy).into());
        }
        let wait = async {
            providers::await_exits_in_checkout_patiently(&root).await?;
            loop {
                let sibling_ids = checkout_busy::pending_exit_sessions_in_state(state, &root).await?;
                if sibling_ids.is_empty() {
                    return Ok::<(), String>(());
                }
                for id in sibling_ids {
                    providers::await_exit_patiently(&id).await?;
                }
            }
        };
        tokio::time::timeout(providers::EXIT_HARD_CAP, wait)
            .await
            .map_err(|_| "The previous run of this conversation is still shutting down. Try again.".to_string())??;
        let reservation = checkout_busy::reserve_idle_checkouts(state, vec![root.clone()], busy).await?;
        if read_root().await? == root {
            return Ok((root, reservation));
        }
        drop(reservation);
    }
    Err(changed.into())
}

#[cfg(test)]
mod desktop_checkout_tests {
    use crate::checkout_busy::{prepare_checkout_for_checks, test_support::Checkout, CHECKS_RUNNING};
    use std::sync::{Arc, Mutex};

    /// A checkout held only by Turn checks names them instead of asking to wait for an agent.
    #[tokio::test]
    async fn desktop_branch_switch_names_turn_checks_when_only_they_hold_the_checkout() {
        let checkout = Checkout::new();
        let state = crate::AppState {
            store: Arc::new(Mutex::new(crate::storage::Store::open(std::path::Path::new(":memory:")).unwrap())),
            agents: Default::default(),
            terminals: Default::default(),
            shutdown: Default::default(),
        };
        let project = state.store.lock().unwrap().add_project(&checkout.root).unwrap();
        let check = prepare_checkout_for_checks(&state, "checks", &checkout.root).await.unwrap();
        let refused = crate::switch_branch_with(
            &state, &project.id, None, "next".into(), crate::workspace::Trust::Desktop,
            |_, _, _| panic!("Turn checks must refuse the switch before git runs"),
        )
        .await
        .unwrap_err();
        assert_eq!(refused, CHECKS_RUNNING);
        drop(check);
    }
}

pub(crate) async fn switch_branch_with(
    state: &AppState,
    project_id: &str,
    session_id: Option<&str>,
    branch: String,
    trust: workspace::Trust,
    switch: impl FnOnce(&std::path::Path, &str, workspace::Trust) -> Result<workspace::BranchList> + Send + 'static,
) -> Result<workspace::BranchList> {
    const BUSY: &str = "Wait for the active operation in this folder to finish before switching branches.";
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
