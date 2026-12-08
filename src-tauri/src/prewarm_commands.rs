//! Warm Claude agents from the composer: `prewarm_claude` / `cancel_prewarm` and the admission
//! checks they run before the warm pool (`providers::warm`) does any work.

use super::*;

/// While the user types in an idle Claude task, start its next turn's process now with exactly
/// the launch `send_message` will build, so Enter adopts it and skips the CLI's startup. At most
/// one waits, for 15 s. Return the spare's remaining milliseconds, zero if unavailable,
/// or null if Low Power Mode allowed only a touch and there is no matching spare.
#[tauri::command]
pub(crate) async fn prewarm_claude(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    session_id: String,
    seq: Option<u64>,
    reason: Option<String>,
) -> Result<Option<u64>> {
    if session_id.is_empty() || session_id.len() > 256 || state.shutdown.load(Ordering::SeqCst) != 0 {
        return Ok(Some(0));
    }
    // Decided before the ticket: a refused dwell supersedes nothing and costs one property read.
    let admission = power_admission(PrewarmReason::parse(reason.as_deref()), power::low_power_mode, || {
        providers::warm_spare_waiting(&session_id)
    });
    if admission == PowerAdmission::Refused {
        return Ok(None);
    }
    // Claim the ticket before inspecting task state or building the tool catalog. A newer request
    // or cancellation can invalidate it while those operations are in progress.
    let request = match seq {
        Some(seq) => {
            let Some(request) = state.claim_sequenced_prewarm(&session_id, seq) else { return Ok(Some(0)) };
            request
        }
        None => providers::warm_epoch(&session_id),
    };
    let request = if admission == PowerAdmission::TouchOnly { request.touch_only() } else { request };
    if !can_prewarm_task(&state, &session_id, terminal::harness_running)? {
        return Ok(Some(0));
    }
    let shaped = {
        let (app, sid) = (app.clone(), session_id.clone());
        blocking(move || {
            let state = app.state::<AppState>();
            let store = state.store.lock().map_err(|e| e.to_string())?;
            let Some(config) = prewarm_config(&store, &sid)? else { return Ok(None) };
            let design_tools = prewarm_design_tools(&store, &sid, &config.cwd);
            Ok(Some((config, design_tools)))
        })
        .await?
    };
    let Some((config, design_tools)) = shaped.filter(|(config, _)| providers::warms(config)) else {
        return Ok(Some(0));
    };
    // The catalog a run builds; the stop flag only guards the placeholder, rebound on adoption.
    let stopped = Arc::new(AtomicBool::new(false));
    let (base, _) = base_tool_host_with_design(&app, &session_id, &stopped, None, false, design_tools);
    let host = turn_tool_host(base, None, None, stopped);
    // A failure only means the turn starts cold; `prewarm` logs it.
    let remaining = providers::prewarm_agent(config, host.tools, host.approval_tools, request).await.unwrap_or(0);
    Ok((remaining > 0 || admission == PowerAdmission::Full).then_some(remaining))
}

/// Why the page asks for a spare (`src/prewarm-policy.ts`). Requests without one, or with one
/// this build does not know, are treated as before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PrewarmReason {
    /// The reader paused on a thread without typing.
    Dwell,
    Typing,
    StreamEnd,
    Intent,
}

impl PrewarmReason {
    pub(crate) fn parse(reason: Option<&str>) -> Option<Self> {
        match reason? {
            "dwell" => Some(Self::Dwell),
            "typing" => Some(Self::Typing),
            "stream-end" => Some(Self::StreamEnd),
            "intent" => Some(Self::Intent),
            _ => None,
        }
    }
}

/// What a prewarm request may do given the machine's power state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PowerAdmission {
    /// As before: touch a matching spare or spawn one.
    Full,
    /// Low Power Mode dwell with a spare waiting: extend it if it matches, never spawn.
    TouchOnly,
    /// Low Power Mode dwell with nothing to touch: refused before any work.
    Refused,
}

/// In Low Power Mode a dwell (a reader pausing on a thread, not typing) never starts a CLI
/// (≈1.4 s CPU plus its MCP servers); it may still keep a live spare alive. A stream-end is
/// treated the same way (touch-only). Typing and intent requests, and ones without a reason, are
/// unchanged. The probes run only for a dwell or stream-end.
pub(crate) fn power_admission(
    reason: Option<PrewarmReason>,
    low_power: impl FnOnce() -> bool,
    has_spare: impl FnOnce() -> bool,
) -> PowerAdmission {
    if !matches!(reason, Some(PrewarmReason::Dwell | PrewarmReason::StreamEnd)) || !low_power() {
        PowerAdmission::Full
    } else if has_spare() {
        PowerAdmission::TouchOnly
    } else {
        PowerAdmission::Refused
    }
}

pub(crate) fn can_prewarm_task(
    state: &AppState,
    session_id: &str,
    console_running: impl FnOnce(&terminal::Terminals, &str) -> Result<bool>,
) -> Result<bool> {
    // Keep the agent lock while checking the terminal registry, as console ownership hands off.
    let agents = lock_agents(&state.agents).map_err(|e| e.to_string())?;
    Ok(!agents.contains_key(session_id) && !console_running(&state.terminals, session_id)?)
}

pub(crate) fn prewarm_config(store: &Store, session_id: &str) -> Result<Option<RunConfig>> {
    let session = store.session(session_id)?;
    if session.archived {
        return Ok(None);
    }
    if send_target(store, session_id)? != SendTarget::Local
        || worker_launch(store, None, session_id)?
        || cloud_agents::load(store, session_id)?.is_some()
    {
        return Ok(None);
    }
    let cwd = store.workspace_root(&session.project_id, Some(session_id))?;
    let mut config = task_run_config(session, cwd, false);
    config.mode = effective_prewarm_mode(store, session_id, false, config.mode);
    Ok(Some(config))
}

pub(crate) fn prewarm_design_tools(
    store: &Store,
    session_id: &str,
    cwd: &std::path::Path,
) -> design::DesignTools {
    let design_bot_mode = design_bot_mode_in(store, session_id);
    resolve_design_tools(cwd, &design_bot_mode, false, false)
}

/// The composer was cleared: discard the spare for its task, or all spares if no task is given.
#[tauri::command]
pub(crate) async fn cancel_prewarm(state: State<'_, AppState>, session_id: Option<String>, seq: Option<u64>) -> Result<()> {
    match (session_id.as_deref(), seq) {
        (session_id, Some(seq)) => state.cancel_sequenced_prewarm(session_id, seq),
        (Some(session_id), None) => providers::discard_warm_agent(session_id),
        (None, None) => providers::discard_warm_agents(),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn low_power_mode_refuses_dwell_spawns_but_keeps_live_spares() {
        use PowerAdmission::*;
        let dwell = PrewarmReason::parse(Some("dwell"));
        assert_eq!(dwell, Some(PrewarmReason::Dwell));
        assert_eq!(power_admission(dwell, || true, || false), Refused);
        assert_eq!(power_admission(dwell, || true, || true), TouchOnly);
        assert_eq!(power_admission(dwell, || false, || false), Full);
        let stream_end = PrewarmReason::parse(Some("stream-end"));
        assert_eq!(power_admission(stream_end, || true, || false), Refused);
        assert_eq!(power_admission(stream_end, || true, || true), TouchOnly);
        assert_eq!(power_admission(stream_end, || false, || false), Full);
        for other in ["typing", "intent"] {
            let reason = PrewarmReason::parse(Some(other));
            assert!(reason.is_some(), "{other}");
            assert_eq!(power_admission(reason, || true, || false), Full, "{other}");
        }
        assert_eq!(power_admission(None, || true, || false), Full, "no reason: as before");
        assert_eq!(PrewarmReason::parse(Some("later")), None, "an unknown reason is treated as none");
        // Only a dwell pays for the probes.
        assert_eq!(power_admission(PrewarmReason::parse(Some("typing")), || panic!("probed"), || panic!("probed")), Full);
        assert_eq!(power_admission(dwell, || false, || panic!("probed")), Full);
    }

    #[test]
    fn prewarm_admission_rejects_archived_tasks() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let project = store.add_project(&std::env::temp_dir()).unwrap();
        let task = store.create_session(&project.id, "claude", "default", "ask").unwrap();
        assert!(prewarm_config(&store, &task.id).unwrap().is_some());
        store.update(&task.id, None, Some(true), None, None).unwrap();
        assert!(prewarm_config(&store, &task.id).unwrap().is_none());
    }

    #[test]
    fn prewarm_admission_rejects_a_task_owned_by_a_live_console() {
        let (state, _) = crate::concurrent_task_tests::test_state();
        assert!(can_prewarm_task(&state, "task", terminal::harness_running).unwrap());
        let allowed = can_prewarm_task(&state, "task", |terminals, session_id| {
            assert!(Arc::ptr_eq(terminals, &state.terminals));
            assert_eq!(session_id, "task");
            Ok(true)
        }).unwrap();
        assert!(!allowed);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn desktop_archive_discards_the_warm_spare() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let project = store.add_project(&std::env::temp_dir()).unwrap();
        let task = store.create_session(&project.id, "claude", "default", "ask").unwrap();
        let state = AppState {
            store: Arc::new(Mutex::new(store)),
            agents: Default::default(),
            terminals: Default::default(),
            shutdown: Default::default(),
        };
        providers::test_archive_discards_warm_spare(&task.id, || {
            update_session_in(&state.store, &state.agents, &task.id, None, Some(true), None, None).unwrap();
            assert!(state.store.lock().unwrap().session(&task.id).unwrap().archived);
        }).await;
    }

    #[test]
    fn prewarm_design_tools_matches_send_message_policy() {
        struct TempDir(std::path::PathBuf);
        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = TempDir(std::env::temp_dir().join(format!(
            "pandacode-prewarm-design-{}-{nanos}",
            std::process::id()
        )));
        let regular_dir = root.0.join("regular");
        let bot_plain_dir = root.0.join("bot-plain");
        let bot_design_dir = root.0.join("bot-design");
        for dir in [&regular_dir, &bot_plain_dir, &bot_design_dir] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::create_dir_all(bot_design_dir.join(".pandacode").join("design")).unwrap();

        let store = Store::open(Path::new(":memory:")).unwrap();
        let regular_project = store.add_project(&regular_dir).unwrap();
        let regular_task = store.create_session(&regular_project.id, "claude", "default", "ask").unwrap();
        assert_eq!(
            prewarm_design_tools(&store, &regular_task.id, &regular_dir),
            design::DesignTools::Full
        );

        // Chat threads (identified by `chats::is_chat_folder`) get no design tools.
        let chat_root = chats::root();
        let chat_cwd = chat_root
            .canonicalize()
            .unwrap_or(chat_root)
            .join(format!("prewarm-test-chat-{nanos}"));
        assert!(chats::is_chat_folder(&chat_cwd));
        assert_eq!(
            prewarm_design_tools(&store, &regular_task.id, &chat_cwd),
            design::DesignTools::None
        );

        // Bot threads without `.pandacode/design/` get no design tools.
        let plain_bot = bots::create(
            &store,
            &bots::BotInput {
                name: "Plain".into(),
                role: "Helper".into(),
                instructions: "Be brief.".into(),
                provider: "claude".into(),
                model: "default".into(),
                mode: "full".into(),
                ..Default::default()
            },
            &bot_plain_dir,
        )
        .unwrap();
        let (plain_bot_task, _) = bots::thread_session(&store, &plain_bot, "web", "t-plain", "Plain").unwrap();
        assert_eq!(
            prewarm_design_tools(&store, &plain_bot_task, &bot_plain_dir),
            design::DesignTools::None
        );

        // Bot threads with `.pandacode/design/` get ReadOnlyWithoutScreenshots in plan mode
        // and Full in full mode, matching `send_message`.
        let plan_bot = bots::create(
            &store,
            &bots::BotInput {
                name: "Planner".into(),
                role: "Designer".into(),
                instructions: "Be brief.".into(),
                provider: "claude".into(),
                model: "default".into(),
                mode: "plan".into(),
                ..Default::default()
            },
            &bot_design_dir,
        )
        .unwrap();
        let (plan_bot_task, _) = bots::thread_session(&store, &plan_bot, "web", "t-plan", "Plan").unwrap();
        assert_eq!(
            prewarm_design_tools(&store, &plan_bot_task, &bot_design_dir),
            design::DesignTools::ReadOnlyWithoutScreenshots
        );

        let full_bot = bots::create(
            &store,
            &bots::BotInput {
                name: "Builder".into(),
                role: "Designer".into(),
                instructions: "Be brief.".into(),
                provider: "claude".into(),
                model: "default".into(),
                mode: "full".into(),
                ..Default::default()
            },
            &bot_design_dir,
        )
        .unwrap();
        let (full_bot_task, _) = bots::thread_session(&store, &full_bot, "web", "t-full", "Full").unwrap();
        assert_eq!(
            prewarm_design_tools(&store, &full_bot_task, &bot_design_dir),
            design::DesignTools::Full
        );
    }
}
