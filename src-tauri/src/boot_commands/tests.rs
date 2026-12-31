use super::*;
use crate::prewarm_commands::prewarm_config;
use crate::concurrent_task_tests::test_state;

#[test]
fn routed_send_publishes_and_claims_a_fresh_claude_draft() {
    let (state, project) = test_state();
    let task = {
        let store = state.store.lock().unwrap();
        let task = store.create_session(&project, "claude", "sonnet", "auto").unwrap();
        store.mark_draft(&task.id).unwrap()
    };
    let (tx, _rx) = unbounded_channel();
    let stopped = Arc::new(AtomicBool::new(false));
    assert!(matches!(
        prepare_send_in(&state, &task.id, "/compact", false, tx.clone(), stopped.clone()).unwrap(),
        PreparedSend::Discover(ref id) if id == &project
    ));
    assert!(state.store.lock().unwrap().session(&task.id).unwrap().draft);
    let PreparedSend::Local(prepared) =
        prepare_send_in(&state, &task.id, "  hello  ", false, tx.clone(), stopped.clone()).unwrap()
    else {
        panic!("a plain draft send should prepare the run immediately");
    };
    assert_eq!(prepared.config.prompt, "hello");
    assert!(prepared.turn_message_id > 0);
    assert!(prepare_send_in(&state, &task.id, "again", false, tx, stopped).is_err());
    let store = state.store.lock().unwrap();
    let task = store.session(&task.id).unwrap();
    assert_eq!(task.status, "running");
    assert!(!task.draft);
    let page = store.message_page(&task.id, None).unwrap();
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.messages[0].id, prepared.turn_message_id);
    assert_eq!(page.messages[0].content, "hello");
}

#[tokio::test]
async fn a_manual_sidebar_title_is_private_and_preserves_the_claude_warm_key() {
    let (state, _) = test_state();
    let title = "Internal project name only";
    let (task, warm) = {
        let store = state.store.lock().unwrap();
        let project = store.add_project(&std::env::temp_dir()).unwrap();
        let task = store.create_session(&project.id, "claude", "sonnet", "auto").unwrap();
        let warm = prewarm_config(&store, &task.id).unwrap().unwrap();
        store.update(&task.id, Some(title.into()), None, None, None).unwrap();
        (task, warm)
    };
    let (tx, _rx) = unbounded_channel();
    let PreparedSend::Local(mut prepared) = prepare_send_in(
        &state, &task.id, "hi", false, tx, Arc::new(AtomicBool::new(false)),
    ).unwrap() else {
        panic!("the local task should launch");
    };
    let (title_run, renamed_spare) = {
        let store = state.store.lock().unwrap();
        assert_eq!(store.session(&task.id).unwrap().title, title);
        let title_run = session_titles::TitleRun::prepare(&store, &task.id, prepared.turn_message_id).unwrap();
        assert!(title_run.is_none());
        assert!(apply_run_instructions(
            &mut prepared.config, false, false, None, title_run.as_ref(),
            prepared.previous_auto_title.as_deref(), 1,
        ).is_none());
        assert_eq!(prepared.config.prompt, "hi");
        let renamed_spare = prewarm_config(&store, &task.id).unwrap().unwrap();
        (title_run, renamed_spare)
    };
    for config in [&prepared.config, &renamed_spare] {
        assert_eq!(config.instructions.as_bytes(), warm.instructions.as_bytes());
        let mut command = tokio::process::Command::new("claude");
        providers::configure_command(&mut command, config);
        for arg in command.as_std().get_args().map(|arg| arg.to_string_lossy()) {
            assert!(!arg.contains(title), "manual title in Claude CLI args");
        }
    }
    let host = turn_tool_host(None, None, title_run.as_ref(), Arc::new(AtomicBool::new(false)));
    let warm_key = warm.test_warm_key_with_tools(&host.tools);
    assert_eq!(warm_key, prepared.config.test_warm_key_with_tools(&host.tools));
    assert_eq!(warm_key, renamed_spare.test_warm_key_with_tools(&host.tools));
    let response = (host.handler)(session_titles::TOOL.into(), serde_json::json!({"title": "Replace manual title"}))
        .await.unwrap();
    assert_eq!(response, serde_json::json!({"staged": false}));
    assert_eq!(state.store.lock().unwrap().session(&task.id).unwrap().title, title);
}

#[test]
fn fresh_claude_title_keeps_literal_prompt_and_full_warm_tool_catalog() {
    let (state, _) = test_state();
    let root = std::env::temp_dir().join(format!("pandacode-empty-project-{}", storage::id()));
    std::fs::create_dir(&root).unwrap();
    let (task, warm) = {
        let store = state.store.lock().unwrap();
        let project = store.add_project(&root).unwrap();
        assert!(schedules::settings(&store).unwrap().agents_may_schedule);
        assert!(design::list(&root).unwrap().is_empty());
        let task = store.create_session(&project.id, "claude", "sonnet", "full").unwrap();
        let task = store.mark_draft(&task.id).unwrap();
        let task = store.set_reasoning_effort(&task.id, Some("high")).unwrap();
        let config = prewarm_config(&store, &task.id).unwrap().unwrap();
        (task, config)
    };
    let (tx, _rx) = unbounded_channel();
    let stopped = Arc::new(AtomicBool::new(false));
    let prompt = "hi";
    let PreparedSend::Local(mut prepared) = prepare_send_in(
        &state, &task.id, prompt, false, tx, stopped.clone(),
    ).unwrap() else {
        panic!("the local draft should launch");
    };
    let store = state.store.lock().unwrap();
    assert!(task.resume_id.is_none());
    assert_eq!(task.title, "New conversation");
    assert_ne!(store.session(&task.id).unwrap().title, task.title);
    assert!(warm.instructions.starts_with(session_titles::GUIDANCE));
    let title = session_titles::TitleRun::prepare(&store, &task.id, prepared.turn_message_id)
        .unwrap().expect("a new thread can be titled");
    let metadata = apply_run_instructions(
        &mut prepared.config, false, false, None, Some(&title),
        prepared.previous_auto_title.as_deref(), 1,
    );
    let first_line = store.session(&task.id).unwrap().title;
    assert_eq!(
        metadata.as_deref(),
        Some(format!("<PandaCode task metadata>\nCurrent sidebar title: \"{first_line}\".\n</PandaCode task metadata>").as_str()),
        "turn one carries the provisional title in the user message"
    );
    assert_eq!(prepared.config.prompt, prompt);
    assert!(!prepared.config.prompt.contains("<PandaCode task metadata>"));
    let mut command = tokio::process::Command::new("claude");
    providers::configure_command(&mut command, &prepared.config);
    let args: Vec<_> = command.as_std().get_args().map(|arg| arg.to_string_lossy()).collect();
    assert!(args.windows(2).any(|args| args[0] == "--append-system-prompt"
        && args[1] == providers::claude_system_prompt(&warm.instructions).as_str()));

    // Supply app-bound tools without a desktop runtime. Both launch paths add their
    // real change tracking and title tools to this base catalog.
    let mut tools = agent_tools::catalog();
    tools.extend(schedules::tools::catalog());
    tools.extend(design::listed(design::catalog()));
    tools.extend(progress::catalog());
    let preview = ["pandacode_run_project", "pandacode_preview_file"];
    tools.extend(preview.map(|name| serde_json::json!({"name": name})));
    let base = providers::ToolHost {
        tools,
        approval_tools: preview.map(str::to_owned).into(),
        handler: Arc::new(|_, _| Box::pin(async { unreachable!("only the catalog is used") })),
    };
    let warm_host = turn_tool_host(Some(base.clone()), None, None, stopped.clone());
    let tracker = turn_changes::Tracker::start(root.clone(), root.join("captures"));
    let live_host = turn_tool_host(Some(base), Some(Arc::new(Mutex::new(tracker))), Some(&title), stopped);
    let names: HashSet<_> = live_host.tools.iter().filter_map(|tool| tool["name"].as_str()).collect();
    for name in [
        "pandacode_schedule_wakeup", "pandacode_schedule_message", "pandacode_design_list",
        "pandacode_design_write", "pandacode_design_comments", "pandacode_design_resolve",
        "pandacode_run_project", "pandacode_preview_file", "pandacode_progress_snapshot",
        "pandacode_track_files", "pandacode_title",
    ] {
        assert!(names.contains(name), "{name} must be available in the first turn");
    }
    assert_eq!(warm_host.approval_tools, live_host.approval_tools);
    assert_eq!(warm_host.tools, live_host.tools);
    let warm_key = warm.test_warm_key_with_tools(&warm_host.tools);
    assert_eq!(warm_key, prepared.config.test_warm_key_with_tools(&live_host.tools));
    assert_ne!(warm_key, providers::test_warm_key(&prepared.config));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn run_leftovers_clears_turn_metadata_on_drop_and_settle() {
    let drop_session = format!("leftovers-drop-{}", storage::id());
    providers::set_turn_metadata(&drop_session, Some("title metadata".into()));
    assert!(providers::has_turn_metadata(&drop_session));
    {
        let _leftovers = RunLeftovers {
            run_id: format!("run-{}", storage::id()),
            session_id: drop_session.clone(),
            settled: false,
        };
    }
    assert!(
        !providers::has_turn_metadata(&drop_session),
        "dropping RunLeftovers on early abort clears TURN_METADATA"
    );

    let settle_session = format!("leftovers-settle-{}", storage::id());
    providers::set_turn_metadata(&settle_session, Some("title metadata".into()));
    assert!(providers::has_turn_metadata(&settle_session));
    let mut leftovers = RunLeftovers {
        run_id: format!("run-{}", storage::id()),
        session_id: settle_session.clone(),
        settled: false,
    };
    let _ = leftovers.settle(true);
    assert!(
        !providers::has_turn_metadata(&settle_session),
        "settling RunLeftovers on early stop/error clears TURN_METADATA"
    );
}

#[test]
fn local_claude_maintenance_slash_turn_preserves_the_title_guidance_and_warm_key() {
    let (state, project_id) = test_state();
    let (task, warm) = {
        let store = state.store.lock().unwrap();
        let task = store.create_session(&project_id, "claude", "sonnet", "auto").unwrap();
        store.resume(&task.id, "saved-claude-conversation").unwrap();
        let warm = prewarm_config(&store, &task.id).unwrap().unwrap();
        (task, warm)
    };
    let command = PreparedCommand {
        provider: "claude".into(),
        cwd: warm.cwd.clone(),
        original: "/compact".into(),
        resolution: slash_commands::Resolution {
            action: None,
            arguments: String::new(),
            accepts_attachments: false,
            maintenance: true,
            prompt: "/compact".into(),
            skill: None,
        },
    };
    assert!(command.runs_bare_on_team());
    let (tx, _rx) = unbounded_channel();
    let stopped = Arc::new(AtomicBool::new(false));
    let mut prepared = prepare_task_run_in_project(
        &state,
        task.id.clone(),
        Some("/compact".into()),
        Vec::new(),
        tx,
        stopped,
        RunAdmission {
            command: Some(command),
            ..RunAdmission::default()
        },
    )
    .unwrap();
    assert!(prepared.restore_stage.is_some());
    assert!(prepared.previous_auto_title.is_none());
    let metadata = apply_run_instructions(
        &mut prepared.config,
        false,
        false,
        prepared.restore_stage.as_deref(),
        None,
        None,
        1,
    );
    assert!(metadata.is_none());
    assert_eq!(prepared.config.prompt, "/compact");
    assert_eq!(prepared.config.instructions.as_bytes(), warm.instructions.as_bytes());
    let host = turn_tool_host(None, None, None, Arc::new(AtomicBool::new(false)));
    assert_eq!(prepared.config.test_warm_key_with_tools(&host.tools), warm.test_warm_key_with_tools(&host.tools));
}

#[tokio::test]
async fn a_claude_auto_title_rename_preserves_instructions_and_resumed_warm_spare_key() {
    let (state, project) = test_state();
    let task = {
        let store = state.store.lock().unwrap();
        store.create_session(&project, "claude", "sonnet", "auto").unwrap()
    };
    let (tx, _rx) = unbounded_channel();
    let stopped = Arc::new(AtomicBool::new(false));
    let PreparedSend::Local(mut first) = prepare_send_in(
        &state, &task.id, "hi", false, tx.clone(), stopped.clone(),
    ).unwrap() else {
        panic!("the first Claude turn should launch");
    };
    let (title, before_rename) = {
        let store = state.store.lock().unwrap();
        let title = session_titles::TitleRun::prepare(&store, &task.id, first.turn_message_id)
            .unwrap().unwrap();
        let note = apply_run_instructions(
            &mut first.config, false, false, None, Some(&title),
            first.previous_auto_title.as_deref(), 1,
        ).expect("turn one carries the sidebar title in the user message");
        assert!(note.contains("Current sidebar title: \"hi\"."), "{note}");
        store.resume(&task.id, "saved-claude-conversation").unwrap();
        let spare = prewarm_config(&store, &task.id).unwrap().unwrap();
        (title, spare)
    };
    let first_host = turn_tool_host(None, None, Some(&title), stopped.clone());
    (first_host.handler)(session_titles::TOOL.into(), serde_json::json!({"title": "Fix login"}))
        .await.unwrap();
    let after_rename = {
        let store = state.store.lock().unwrap();
        store.message(&task.id, "assistant", "How can I help?").unwrap();
        assert!(title.finish(&store, true).unwrap());
        store.finish_task_turn(&task.id, true, false).unwrap();
        assert_eq!(store.session(&task.id).unwrap().title, "Fix login");
        prewarm_config(&store, &task.id).unwrap().unwrap()
    };
    state.agents.lock().unwrap().remove(&task.id);
    let PreparedSend::Local(mut resumed) = prepare_send_in(
        &state, &task.id, "continue", false, tx, stopped.clone(),
    ).unwrap() else {
        panic!("the resumed Claude turn should launch");
    };
    let store = state.store.lock().unwrap();
    let title = session_titles::TitleRun::prepare(&store, &task.id, resumed.turn_message_id)
        .unwrap().unwrap();
    let metadata = apply_run_instructions(
        &mut resumed.config, false, false, None, Some(&title),
        resumed.previous_auto_title.as_deref(), 2,
    );
    assert_eq!(
        metadata.as_deref(),
        Some("<PandaCode task metadata>\nCurrent sidebar title: \"Fix login\".\n</PandaCode task metadata>")
    );
    assert_eq!(resumed.config.prompt, "continue");
    assert_eq!(resumed.config.instructions.as_bytes(), first.config.instructions.as_bytes());
    assert_eq!(resumed.config.resume_id.as_deref(), Some("saved-claude-conversation"));
    let resumed_host = turn_tool_host(None, None, Some(&title), stopped.clone());
    let warm_host = turn_tool_host(None, None, None, stopped);
    assert_eq!(resumed_host.tools, first_host.tools);
    let resumed_key = resumed.config.test_warm_key_with_tools(&resumed_host.tools);
    assert_eq!(resumed_key, before_rename.test_warm_key_with_tools(&warm_host.tools));
    assert_eq!(resumed_key, after_rename.test_warm_key_with_tools(&warm_host.tools));
}

fn task_with(state: &AppState, project_id: &str, messages: usize) -> Session {
    let store = state.store.lock().unwrap();
    let task = store.create_session(project_id, "claude", "sonnet", "auto").unwrap();
    for n in 0..messages {
        store.message(&task.id, if n % 2 == 0 { "user" } else { "assistant" }, &format!("message {n}")).unwrap();
    }
    task
}

#[test]
fn page_bounds_default_to_the_open_tail_and_stay_within_get_messages() {
    assert_eq!(open_page_bounds(None, None), (storage::OPEN_PAGE_LIMIT, storage::OPEN_PAGE_MAX_BYTES));
    assert_eq!(open_page_bounds(Some(0), Some(0)), (1, storage::MIN_PAGE_BYTES));
    assert_eq!(open_page_bounds(Some(10_000), Some(usize::MAX)), (storage::PAGE_LIMIT, storage::PAGE_MAX_BYTES));
    assert_eq!(open_page_bounds(Some(30), Some(256 * 1024)), (30, 256 * 1024));
}

#[test]
fn open_thread_matches_the_three_calls_it_replaces() {
    let (state, project_id) = test_state();
    let task = task_with(&state, &project_id, 120);
    let opened = open_thread_in(&state, &task.id, open_page_bounds(None, None)).unwrap();
    let store = state.store.lock().unwrap();
    let full = store.message_page(&task.id, None).unwrap();
    assert_eq!(opened.page.messages.len(), storage::OPEN_PAGE_LIMIT);
    assert!(opened.page.has_older);
    let tail: Vec<i64> = full.messages[full.messages.len() - storage::OPEN_PAGE_LIMIT..].iter().map(|m| m.id).collect();
    assert_eq!(opened.page.messages.iter().map(|m| m.id).collect::<Vec<_>>(), tail, "get_messages' newest rows");
    assert_eq!(opened.task.id, task.id);
    assert_eq!(opened.task.status, store.session(&task.id).unwrap().status);
    assert!(opened.architect.is_none(), "architect_get answers None without a team");
    let json = serde_json::to_value(&opened).unwrap();
    assert!(json["page"]["hasOlder"].as_bool().unwrap() && json["task"]["id"] == task.id.as_str() && json["architect"].is_null());
    drop(store);
    assert!(open_thread_in(&state, "missing", open_page_bounds(None, None)).is_err());
}

#[test]
fn open_thread_and_bootstrap_bound_task_description_to_a_unicode_preview() {
    let (state, project_id) = test_state();
    let task = task_with(&state, &project_id, 1);
    let description = "é🧪".repeat(2048);
    let preview = "é🧪".repeat(256);
    state.store.lock().unwrap()
        .update_task_details(&task.id, "Task with a long description", &description).unwrap();

    let bounds = open_page_bounds(None, None);
    let opened = open_thread_in(&state, &task.id, bounds).unwrap();
    let boot = bootstrap_in(&state, Some(&task.id), bounds).unwrap();
    assert_eq!(opened.task.task_description, preview);
    assert_eq!(boot.active_thread.unwrap().task.task_description, preview);
    assert_eq!(state.store.lock().unwrap().session(&task.id).unwrap().task_description, description);
}

#[test]
fn open_thread_and_bootstrap_return_the_lean_team_snapshot() {
    let (state, project_id) = test_state();
    let task = task_with(&state, &project_id, 1);
    let large = "x".repeat(2 * 1024 * 1024);
    let long_summary = "界".repeat(16 * 1024);
    let config = architect::TeamConfig {
        auto: true,
        roster_only: false,
        name: None,
        workers: vec![],
        catalog: vec![architect::WorkerProfile {
            id: "model".into(),
            name: large.clone(),
            provider: "claude".into(),
            model: "default".into(),
            reasoning_effort: None,
        }],
        max_parallel: 2,
        max_rounds: 2,
        max_assignments: 2,
        workspace: "shared".into(),
        summary_limit: 200,
        lead_guidance: None,
        environment: Default::default(),
        use_global_environment: true,
        council: Some(Default::default()),
        design_mode: None,
    };
    let mut team = architect::new_team(task.id.clone(), config);
    team.status = "waiting".into();
    team.objective = large.clone();
    team.pending_turn = Some(serde_json::from_value(serde_json::json!({
        "prompt": large, "reserved": false,
    })).unwrap());
    team.workers.push(serde_json::from_value(serde_json::json!({
        "id": "reviewer", "sessionId": "reviewer-session", "name": "Reviewer", "profileId": "model",
        "provider": "claude", "model": "default", "status": "completed", "assignment": "Review the work",
        "summary": long_summary, "resumePrompt": large,
        "dependsOn": [], "files": [], "attempt": 1, "createdAt": 1, "updatedAt": 2,
        "council": {"round": 1, "lens": "Correctness", "score": 8.0, "startedAt": 1},
    })).unwrap());
    let expected = {
        let store = state.store.lock().unwrap();
        store.save_team(&task.id, &serde_json::to_string(&team).unwrap(), &team.status).unwrap();
        architect::snapshot(&store, &task.id).unwrap().unwrap()
    };
    assert_eq!(expected.council_status.as_ref().unwrap().lowest, Some(8.0));
    assert!(expected.workers[0].resume_prompt.as_deref() == Some(large.as_str()));
    assert!(expected.workers[0].summary == long_summary);
    let mut expected_workers = expected.workers;
    expected_workers[0].resume_prompt = None;
    let bounds = open_page_bounds(None, None);
    let opened = open_thread_in(&state, &task.id, bounds).unwrap();
    let boot = bootstrap_in(&state, Some(&task.id), bounds).unwrap();
    for thread in [opened, boot.active_thread.unwrap()] {
        let lean = thread.architect.unwrap();
        assert!(lean.config.catalog.is_empty());
        assert!(lean.objective.is_empty());
        assert!(lean.pending_turn.is_none());
        assert_eq!(lean.status, expected.status);
        let worker = &lean.workers[0];
        assert!(worker.resume_prompt.is_none());
        assert!(worker.summary.len() < 6_100);
        assert!(worker.summary.starts_with(&long_summary[..6_000]));
        expected_workers[0].summary.clone_from(&worker.summary);
        assert_eq!(serde_json::to_value(&lean.workers).unwrap(), serde_json::to_value(&expected_workers).unwrap());
        assert_eq!(lean.config.council, expected.config.council);
        assert_eq!(lean.council_status, expected.council_status);
    }
}

#[test]
fn open_thread_and_bootstrap_bound_oversized_worker_assignments_and_checkpoints() {
    let (state, project_id) = test_state();
    let task = task_with(&state, &project_id, 1);
    let huge_prompt = "P".repeat(1_500_000);
    let huge_summary = "S".repeat(1_500_000);
    let huge_cp_summary = "C".repeat(1_500_000);
    let huge_cp_next = "N".repeat(1_500_000);
    let huge_cp_blocker = "B".repeat(1_500_000);
    let huge_team_summary = "T".repeat(1_500_000);
    let huge_guidance = "G".repeat(1_500_000);

    let config = architect::TeamConfig {
        auto: true,
        roster_only: false,
        name: None,
        workers: vec![],
        catalog: vec![],
        max_parallel: 2,
        max_rounds: 2,
        max_assignments: 2,
        workspace: "shared".into(),
        summary_limit: 200,
        lead_guidance: Some(huge_guidance.clone()),
        environment: Default::default(),
        use_global_environment: true,
        council: None,
        design_mode: None,
    };
    let mut team = architect::new_team(task.id.clone(), config);
    team.status = "waiting".into();
    team.summary = Some(huge_team_summary.clone());
    team.workers.push(serde_json::from_value(serde_json::json!({
        "id": "w1",
        "sessionId": "w1-session",
        "name": "Heavy Worker",
        "profileId": "model",
        "provider": "claude",
        "model": "sonnet",
        "status": "running",
        "assignment": huge_prompt,
        "summary": huge_summary,
        "dependsOn": [],
        "files": ["src/lib.rs"],
        "attempt": 1,
        "createdAt": 1,
        "updatedAt": 2,
        "checkpoint": {
            "summary": huge_cp_summary,
            "nextSteps": huge_cp_next,
            "blocker": huge_cp_blocker,
            "updatedAt": 3
        }
    })).unwrap());
    {
        let store = state.store.lock().unwrap();
        store.save_team(&task.id, &serde_json::to_string(&team).unwrap(), &team.status).unwrap();
    }

    let bounds = open_page_bounds(None, None);
    let opened = open_thread_in(&state, &task.id, bounds).unwrap();
    let boot = bootstrap_in(&state, Some(&task.id), bounds).unwrap();
    for thread in [opened, boot.active_thread.unwrap()] {
        let lean = thread.architect.unwrap();
        let wire_bytes = serde_json::to_vec(&lean).unwrap().len();
        assert!(wire_bytes < 32 * 1024, "lean team snapshot must stay strictly bounded, got {wire_bytes} bytes");
        assert!(lean.summary.as_deref().unwrap().ends_with("\n[Truncated]"));
        assert!(lean.config.lead_guidance.as_deref().unwrap().ends_with("\n[Truncated]"));
        assert!(lean.briefings.is_empty());
        let worker = &lean.workers[0];
        assert_eq!((worker.id.as_str(), worker.name.as_str(), worker.status.as_str()), ("w1", "Heavy Worker", "running"));
        assert_eq!(worker.files, ["src/lib.rs"]);
        assert!(worker.assignment.len() <= 2_100 && worker.assignment.ends_with("\n[Truncated]"));
        assert!(worker.summary.len() <= 6_100 && worker.summary.ends_with("\n[Truncated]"));
        let cp = worker.checkpoint.as_ref().unwrap();
        assert!(cp.summary.len() <= 800 && cp.summary.ends_with("\n[Truncated]"));
        assert!(cp.next_steps.len() <= 800 && cp.next_steps.ends_with("\n[Truncated]"));
        assert!(cp.blocker.as_deref().unwrap().len() <= 800 && cp.blocker.as_deref().unwrap().ends_with("\n[Truncated]"));
        assert_eq!(cp.updated_at, 3);
    }

    // Full read (`architect::snapshot`, backing `architect_get`) still returns complete data.
    let store = state.store.lock().unwrap();
    let full = architect::snapshot(&store, &task.id).unwrap().unwrap();
    assert_eq!(full.summary.as_deref(), Some(huge_team_summary.as_str()));
    assert_eq!(full.config.lead_guidance.as_deref(), Some(huge_guidance.as_str()));
    assert_eq!(full.workers[0].assignment.len(), 1_500_000);
    assert_eq!(full.workers[0].summary.len(), 1_500_000);
    let full_cp = full.workers[0].checkpoint.as_ref().unwrap();
    assert_eq!(full_cp.summary.len(), 1_500_000);
    assert_eq!(full_cp.next_steps.len(), 1_500_000);
    assert_eq!(full_cp.blocker.as_deref().unwrap().len(), 1_500_000);
}

#[test]
fn open_thread_and_bootstrap_keep_the_bounded_page_when_team_json_is_corrupt() {
    let (state, project_id) = test_state();
    let task = task_with(&state, &project_id, 10);
    {
        let store = state.store.lock().unwrap();
        store.db.execute(
            "INSERT INTO architect_teams (session_id, content) VALUES (?1, ?2)",
            rusqlite::params![task.id, "{"],
        ).unwrap();
        assert!(architect::snapshot(&store, &task.id).is_err());
    }
    let bounds = open_page_bounds(Some(3), None);
    let opened = open_thread_in(&state, &task.id, bounds).unwrap();
    let boot = bootstrap_in(&state, Some(&task.id), bounds).unwrap();
    assert_eq!(boot.active_session_id.as_deref(), Some(task.id.as_str()));
    let boot_thread = boot.active_thread.unwrap();
    for thread in [opened, boot_thread] {
        assert_eq!(thread.task.id, task.id);
        assert!(thread.architect.is_none());
        assert!(thread.page.has_older);
        let contents: Vec<_> = thread.page.messages.iter().map(|msg| msg.content.as_str()).collect();
        assert_eq!(contents, ["message 7", "message 8", "message 9"]);
    }
}

#[test]
fn bootstrap_restores_the_interactive_page_size_for_bot_threads() {
    let (state, project_id) = test_state();
    let task = task_with(&state, &project_id, 120);
    state.store.lock().unwrap().db.execute(
        "INSERT INTO bots(id,name,project_id,provider,model,mode,created_at,updated_at)
         VALUES('bot','Scout',?1,'claude','sonnet','auto',0,0)",
        [&project_id],
    ).unwrap();
    let interactive = open_thread_in(&state, &task.id, open_page_bounds(Some(storage::PAGE_LIMIT), None)).unwrap();
    assert_eq!(interactive.page.messages.len(), storage::PAGE_LIMIT);

    for (limit, expected) in [(None, storage::PAGE_LIMIT), (Some(storage::OPEN_PAGE_LIMIT), storage::PAGE_LIMIT), (Some(30), 30)] {
        let boot = bootstrap_in(&state, Some(&task.id), open_page_bounds(limit, None)).unwrap();
        let page = boot.active_thread.unwrap().page;
        assert!(page.has_older);
        let messages: Vec<_> = page.messages.iter().map(|message| message.id).collect();
        let tail: Vec<_> = interactive.page.messages[storage::PAGE_LIMIT - expected..]
            .iter().map(|message| message.id).collect();
        assert_eq!(messages, tail);
    }
}

#[test]
fn bootstrap_lists_everything_and_opens_the_wanted_thread() {
    let (state, project_id) = test_state();
    let older = task_with(&state, &project_id, 3);
    let newest = task_with(&state, &project_id, 2);
    let queued = {
        let store = state.store.lock().unwrap();
        message_queue::add(&store, &older.id, "later", &serde_json::json!([])).unwrap()
    };
    let boot = bootstrap_in(&state, Some(&older.id), open_page_bounds(None, None)).unwrap();
    assert_eq!(boot.projects.len(), 1);
    assert_eq!(boot.sessions.len(), 2);
    assert_eq!(boot.queues, vec![queued]);
    assert_eq!(boot.active_session_id.as_deref(), Some(older.id.as_str()));
    let thread = boot.active_thread.as_ref().unwrap();
    assert_eq!((thread.task.id.as_str(), thread.page.messages.len()), (older.id.as_str(), 3));
    let json = serde_json::to_value(&boot).unwrap();
    for key in ["projects", "sessions", "queues", "activeSessionId", "activeThread"] {
        assert!(json.get(key).is_some(), "{key} in {json}");
    }
    // None asked for: the window decides (a New task, or a thread held back after a crash).
    let none = bootstrap_in(&state, None, open_page_bounds(None, None)).unwrap();
    assert!(none.active_session_id.is_none() && none.active_thread.is_none());
    assert_eq!(none.sessions.len(), 2);
    // A thread deleted since: the newest unarchived one opens instead.
    let fallback = bootstrap_in(&state, Some("deleted"), open_page_bounds(None, None)).unwrap();
    let expected = boot_session(&fallback.sessions, &fallback.projects, Some("deleted")).map(|task| task.id.clone());
    assert_eq!(fallback.active_session_id, expected);
    assert!(fallback.active_session_id.as_deref().is_some_and(|id| id == older.id || id == newest.id));
}

#[test]
fn the_boot_fallback_skips_archived_threads_and_removed_projects() {
    let (state, project_id) = test_state();
    let archived = task_with(&state, &project_id, 1);
    let kept = task_with(&state, &project_id, 1);
    state.store.lock().unwrap().update(&archived.id, None, Some(true), None, None).unwrap();
    let boot = bootstrap_in(&state, None, open_page_bounds(None, None)).unwrap();
    let sessions = boot.sessions;
    assert_eq!(boot_session(&sessions, &boot.projects, Some("gone")).map(|t| t.id.as_str()), Some(kept.id.as_str()));
    assert!(boot_session(&sessions, &[], Some("gone")).is_none(), "no listed project, nothing to open");
    assert_eq!(boot_session(&sessions, &[], Some(&archived.id)).map(|t| t.id.as_str()), Some(archived.id.as_str()), "an asked-for thread opens even when archived");
    assert!(boot_session(&sessions, &boot.projects, Some("")).is_none());
}
