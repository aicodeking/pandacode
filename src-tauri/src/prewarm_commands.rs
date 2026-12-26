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
            // The switch is read before the store lock (never the settings lock inside it).
            let computer_on = computer::switches().enabled;
            let Some((config, design_bot_mode, cloud, roots_block)) = ({
                let store = state.store.lock().map_err(|e| e.to_string())?;
                // Read with the held store (`transport::is_cloud` would lock it again), and only
                // with computer use on. Off or unreadable counts as cloud: no computer tools.
                let cloud = !computer_on || cloud_agents::load(&store, &sid).map_or(true, |cloud| cloud.is_some());
                prewarm_launch_inputs(&store, &sid)?.map(|(config, mode)| {
                    let block = store
                        .session(&sid)
                        .ok()
                        .and_then(|s| store.resolved_workspace_roots(&s.project_id, Some(&sid)).ok())
                        .map(|roots| crate::workspace_folders::format_workspace_roots_block(&roots))
                        .unwrap_or_default();
                    (config, mode, cloud, block)
                })
            }) else {
                return Ok(None);
            };
            let (mut config, design_tools) = finalize_prewarm_launch(config, &design_bot_mode);
            if !roots_block.is_empty() {
                if !config.instructions.is_empty() {
                    config.instructions.push_str("\n\n");
                }
                config.instructions.push_str(&roots_block);
            }
            Ok(Some((config, design_tools, cloud)))
        })
        .await?
    };
    let Some((config, design_tools, cloud)) = shaped.filter(|(config, _, _)| providers::warms(config)) else {
        return Ok(Some(0));
    };
    // The catalog a run builds; the stop flag only guards the placeholder, rebound on adoption.
    let stopped = Arc::new(AtomicBool::new(false));
    let (base, _) = base_tool_host_with_design(&app, &session_id, &stopped, None, false, design_tools);
    // An attended turn adds computer tools (`attach_run`); the spare's key must list them too.
    let base = computer::tools::prewarm_catalog(base, &app, &session_id, cloud);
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
/// (a full CLI and MCP server startup); it may still keep a live spare alive. A stream-end is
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
    let roots = store
        .resolved_workspace_roots(&session.project_id, Some(session_id))
        .unwrap_or_default();
    let mut config = task_run_config(session, cwd, false);
    config.additional_dirs = roots
        .iter()
        .filter(|r| !r.is_primary)
        .map(|r| r.path.clone())
        .collect();
    config.mode = effective_prewarm_mode(store, session_id, false, config.mode);
    Ok(Some(config))
}

/// Reads the store-backed launch inputs for `prewarm_claude` under the store lock (this still
/// resolves the workspace root and checks for a chat folder) so the `.pandacode/design` folder
/// probe and instruction assembly can run after the store mutex is dropped.
pub(crate) fn prewarm_launch_inputs(
    store: &Store,
    session_id: &str,
) -> Result<Option<(RunConfig, Result<Option<String>>)>> {
    let Some(config) = prewarm_config(store, session_id)? else {
        return Ok(None);
    };
    let design_bot_mode = design_bot_mode_in(store, session_id);
    Ok(Some((config, design_bot_mode)))
}

/// Resolves Design tools and finalizes `config.instructions` off the store lock through the
/// exact same helpers (`resolve_design_tools` + `apply_run_instructions_with_design`) that
/// `start_prepared_run` uses, keeping warm keys identical across tasks, chats, and bots.
pub(crate) fn finalize_prewarm_launch(
    mut config: RunConfig,
    design_bot_mode: &Result<Option<String>>,
) -> (RunConfig, design::DesignTools) {
    let design_tools = resolve_design_tools(&config.cwd, design_bot_mode, false, false);
    apply_run_instructions_with_design(
        &mut config,
        false,
        false,
        None,
        None,
        None,
        1,
        design_tools,
    );
    (config, design_tools)
}

#[cfg(test)]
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
        let chat_root = root.0.join("chats");
        std::fs::create_dir_all(&chat_root).unwrap();
        chats::TEST_ROOT.with(|cell| *cell.borrow_mut() = Some(chat_root.clone()));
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

    #[test]
    fn prewarm_and_start_prepared_run_match_warm_keys_across_tasks_chats_and_bots() {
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
            "pandacode-prewarm-parity-{}-{nanos}",
            std::process::id()
        )));
        let regular_dir = root.0.join("regular");
        let bot_plain_dir = root.0.join("bot-plain");
        let bot_design_dir = root.0.join("bot-design");
        for dir in [&regular_dir, &bot_plain_dir, &bot_design_dir] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::create_dir_all(bot_design_dir.join(".pandacode").join("design")).unwrap();

        let chat_root = root.0.join("chats");
        std::fs::create_dir_all(&chat_root).unwrap();
        chats::TEST_ROOT.with(|cell| *cell.borrow_mut() = Some(chat_root.clone()));
        let chat_dir = TempDir(
            chat_root
                .canonicalize()
                .unwrap_or(chat_root)
                .join(format!("prewarm-parity-chat-{}-{nanos}", std::process::id())),
        );
        std::fs::create_dir_all(&chat_dir.0).unwrap();
        assert!(chats::is_chat_folder(&chat_dir.0));

        let host_for = |design_tools: design::DesignTools,
                        title_run: Option<&session_titles::TitleRun>,
                        stopped: Arc<AtomicBool>| {
            let tools = crate::base_tool_catalog_with_design(design_tools);
            let base = providers::ToolHost {
                tools,
                approval_tools: Default::default(),
                handler: Arc::new(|_, _| Box::pin(async { unreachable!("catalog-only fixture") })),
            };
            turn_tool_host(Some(base), None, title_run, stopped)
        };

        let assert_parity = |label: &str,
                             state: &AppState,
                             session_id: &str,
                             prompt: &str,
                             turns: i64,
                             expected_design: design::DesignTools,
                             expect_title_run: bool| {
            // 1. Prewarm path: read inputs under store lock, drop lock, then finalize.
            let (warm_inputs, design_bot_mode) = {
                let store = state.store.lock().unwrap();
                prewarm_launch_inputs(&store, session_id)
                    .unwrap()
                    .unwrap_or_else(|| panic!("{label}: expected prewarm config"))
            };
            let (warm_config, warm_design) = finalize_prewarm_launch(warm_inputs, &design_bot_mode);
            assert_eq!(warm_design, expected_design, "{label}: prewarm design_tools");

            // 2. Live send path (`prepare_send_in` + `start_prepared_run`'s design & instruction steps).
            let (tx, _rx) = unbounded_channel();
            let stopped = Arc::new(AtomicBool::new(false));
            let PreparedSend::Local(mut prepared) = prepare_send_in(
                state,
                session_id,
                prompt,
                false,
                tx,
                stopped.clone(),
            )
            .unwrap() else {
                panic!("{label}: expected local prepared send");
            };
            let live_design = resolve_design_tools(
                &prepared.config.cwd,
                &prepared.design_bot_mode,
                prepared.cloud,
                false,
            );
            assert_eq!(live_design, expected_design, "{label}: live design_tools");
            let title_run = {
                let store = state.store.lock().unwrap();
                session_titles::TitleRun::prepare(&store, session_id, prepared.turn_message_id)
                    .unwrap()
            };
            assert_eq!(title_run.is_some(), expect_title_run, "{label}: title_run presence");
            let _metadata = apply_run_instructions_with_design(
                &mut prepared.config,
                prepared.cloud,
                prepared.team_worker,
                prepared.restore_stage.as_deref(),
                title_run.as_ref(),
                prepared.previous_auto_title.as_deref(),
                turns,
                live_design,
            );

            assert_eq!(
                warm_config.instructions, prepared.config.instructions,
                "{label}: instructions must match byte-for-byte"
            );
            let warm_host = host_for(warm_design, None, stopped.clone());
            let live_host = host_for(live_design, title_run.as_ref(), stopped);
            assert_eq!(warm_host.tools, live_host.tools, "{label}: tool catalogs must match");
            assert_eq!(
                warm_config.test_warm_key_with_tools(&warm_host.tools),
                prepared.config.test_warm_key_with_tools(&live_host.tools),
                "{label}: warm keys must match byte-for-byte"
            );
            state.agents.lock().unwrap().remove(session_id);
        };

        let (state, _) = crate::concurrent_task_tests::test_state();

        // 1. Regular project task (`DesignTools::Full`)
        let regular_task = {
            let store = state.store.lock().unwrap();
            let project = store.add_project(&regular_dir).unwrap();
            store.create_session(&project.id, "claude", "sonnet", "auto").unwrap()
        };
        assert_parity(
            "regular project task",
            &state,
            &regular_task.id,
            "hello project",
            1,
            design::DesignTools::Full,
            true,
        );

        // 2a. Local chat thread — first turn (needs title, `DesignTools::None`)
        let chat_task = {
            let store = state.store.lock().unwrap();
            let project = store.add_project(&chat_dir.0).unwrap();
            store.create_session(&project.id, "claude", "sonnet", "auto").unwrap()
        };
        assert_parity(
            "local chat first turn",
            &state,
            &chat_task.id,
            "hello chat",
            1,
            design::DesignTools::None,
            true,
        );

        // 2b. Local chat thread — subsequent resumed turn (`DesignTools::None`)
        {
            let store = state.store.lock().unwrap();
            store.message(&chat_task.id, "assistant", "Hi there!").unwrap();
            store.resume(&chat_task.id, "chat-resume-1").unwrap();
            store.finish_task_turn(&chat_task.id, true, false).unwrap();
        }
        assert_parity(
            "local chat follow-up turn",
            &state,
            &chat_task.id,
            "follow up",
            2,
            design::DesignTools::None,
            true,
        );

        // 3. Bot thread without `.pandacode/design` (`DesignTools::None`)
        let plain_bot_task = {
            let store = state.store.lock().unwrap();
            let bot = bots::create(
                &store,
                &bots::BotInput {
                    name: "Plain".into(),
                    role: "Helper".into(),
                    instructions: "Be brief.".into(),
                    provider: "claude".into(),
                    model: "sonnet".into(),
                    mode: "full".into(),
                    ..Default::default()
                },
                &bot_plain_dir,
            )
            .unwrap();
            bots::thread_session(&store, &bot, "web", "t-plain", "Plain").unwrap().0
        };
        assert_parity(
            "bot without design folder",
            &state,
            &plain_bot_task,
            "hello plain bot",
            1,
            design::DesignTools::None,
            false,
        );

        // 4. Bot thread with `.pandacode/design` in Plan mode (`DesignTools::ReadOnlyWithoutScreenshots`)
        let plan_bot_task = {
            let store = state.store.lock().unwrap();
            let bot = bots::create(
                &store,
                &bots::BotInput {
                    name: "Planner".into(),
                    role: "Designer".into(),
                    instructions: "Be brief.".into(),
                    provider: "claude".into(),
                    model: "sonnet".into(),
                    mode: "plan".into(),
                    ..Default::default()
                },
                &bot_design_dir,
            )
            .unwrap();
            let bot_cwd = store.workspace_root(&bot.project_id, None).unwrap();
            std::fs::create_dir_all(bot_cwd.join(".pandacode").join("design")).unwrap();
            bots::thread_session(&store, &bot, "web", "t-plan", "Plan").unwrap().0
        };
        assert_parity(
            "bot with design folder in plan mode",
            &state,
            &plan_bot_task,
            "hello plan bot",
            1,
            design::DesignTools::ReadOnlyWithoutScreenshots,
            false,
        );

        // 5. Bot thread with `.pandacode/design` in Full mode (`DesignTools::Full`)
        let full_bot_task = {
            let store = state.store.lock().unwrap();
            let bot = bots::create(
                &store,
                &bots::BotInput {
                    name: "Builder".into(),
                    role: "Designer".into(),
                    instructions: "Be brief.".into(),
                    provider: "claude".into(),
                    model: "sonnet".into(),
                    mode: "full".into(),
                    ..Default::default()
                },
                &bot_design_dir,
            )
            .unwrap();
            let bot_cwd = store.workspace_root(&bot.project_id, None).unwrap();
            std::fs::create_dir_all(bot_cwd.join(".pandacode").join("design")).unwrap();
            bots::thread_session(&store, &bot, "web", "t-full", "Full").unwrap().0
        };
        assert_parity(
            "bot with design folder in full mode",
            &state,
            &full_bot_task,
            "hello full bot",
            1,
            design::DesignTools::Full,
            false,
        );
    }
}
