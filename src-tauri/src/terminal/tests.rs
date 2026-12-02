use super::*;
use std::{sync::mpsc, time::Duration};

#[test]
fn antigravity_console_refuses_provider_gemini_dir() {
    let env = |name: &str, value: &str| vec![(name.to_string(), value.to_string())];
    assert_eq!(
        antigravity_provider_env_console_error(&env("GEMINI_DIR", "/custom")),
        Some(ANTIGRAVITY_PROVIDER_ENV_CONSOLE_ERROR)
    );
    assert_eq!(
        antigravity_provider_env_console_error(&env("antigravity_gemini_dir", "/custom")),
        Some(ANTIGRAVITY_PROVIDER_ENV_CONSOLE_ERROR)
    );
    assert_eq!(antigravity_provider_env_console_error(&env("GEMINI_DIR", "   ")), None);
    assert_eq!(antigravity_provider_env_console_error(&env("ANTIGRAVITY_GEMINI_DIR", "")), None);
    assert_eq!(
        antigravity_provider_env_console_error(&env("HTTP_PROXY", "http://localhost:8080")),
        None
    );
    assert_eq!(antigravity_provider_env_console_error(&[]), None);
}

#[test]
fn skill_manager_console_enforces_claude_family_and_uses_advisory_channels() {
    let disabled = BTreeSet::from(["writer:edit".into()]);
    for provider in ["claude", "glm", "mimo", "alibaba"] {
        let context = HarnessContext {
            session_id: "fixture",
            provider,
            resume_id: Some("existing"),
            model: None,
            reasoning_effort: None,
            mode: "ask",
        };
        let args = harness_arguments_with_skills(&context, &disabled).unwrap();
        assert_eq!(
            args.iter()
                .filter(|a| a.starts_with("--disallowedTools"))
                .collect::<Vec<_>>(),
            ["--disallowedTools=Skill(writer:edit)"]
        );
        assert!(args.windows(2).any(|a| a == ["--resume", "existing"]));
    }
    for (provider, flag) in [
        ("pi", "--append-system-prompt"),
        ("omp", "--append-system-prompt"),
        ("grok", "--rules"),
    ] {
        let args = crate::skill_manager::console_arguments(provider, &disabled);
        assert_eq!(args[0], flag);
        assert!(args[1].contains("Do not use these skills in this session: writer:edit."));
    }
    assert!(crate::skill_manager::console_arguments("kimi", &disabled).is_empty());
    assert!(crate::skill_manager::console_arguments("claude", &BTreeSet::new()).is_empty());
}

#[test]
fn skill_manager_console_overrides_and_missing_channels_are_explicit() {
    let disabled = BTreeSet::from(["review".into()]);
    let context = HarnessContext {
        session_id: "fixture",
        provider: "codex",
        resume_id: None,
        model: None,
        reasoning_effort: None,
        mode: "ask",
    };
    let args = harness_arguments_with_skills(&context, &disabled).unwrap();
    assert!(args
        .windows(2)
        .any(|pair| pair[0] == "-c" && pair[1].starts_with("skills.config=")));
    for id in [
        "kimi",
        "antigravity",
        "deepseek",
        "commandcode",
        "kilo",
        "zcode",
    ] {
        assert!(crate::skill_manager::console_arguments(id, &disabled).is_empty());
    }
}

#[test]
fn skill_manager_unrecoverable_settings_open_every_console_with_denies_or_the_off_reminder() {
    let all = BTreeSet::from(["*".to_string()]);
    // Codex: a deny for every skill installed for it, never a refusal.
    let codex = crate::skill_manager::launch_disabled_with("codex", all.clone(), || {
        BTreeSet::from(["review".into()])
    });
    let context = HarnessContext {
        session_id: "fixture",
        provider: "codex",
        resume_id: None,
        model: None,
        reasoning_effort: None,
        mode: "ask",
    };
    let args = harness_arguments_with_skills(&context, &codex).unwrap();
    assert!(
        args.windows(2).any(|pair| pair[0] == "-c"
            && pair[1].contains("review")
            && pair[1].contains("enabled=false")),
        "{args:?}"
    );
    // Claude family: the all-skills tool deny.
    let context = HarnessContext {
        session_id: "fixture",
        provider: "claude",
        resume_id: None,
        model: None,
        reasoning_effort: None,
        mode: "ask",
    };
    assert!(harness_arguments_with_skills(&context, &all)
        .unwrap()
        .iter()
        .any(|arg| arg == "--disallowedTools=Skill"));
    // Ask-only consoles carry the reminder that skills are temporarily off.
    let context = HarnessContext {
        session_id: "fixture",
        provider: "pi",
        resume_id: None,
        model: None,
        reasoning_effort: None,
        mode: "full",
    };
    let args = harness_arguments_with_skills(&context, &all).unwrap();
    assert!(
        args.iter()
            .any(|arg| arg.starts_with("Skills are temporarily off")),
        "{args:?}"
    );
}

#[test]
fn skill_manager_consoles_never_start_a_turn_the_user_did_not_type() {
    let disabled = BTreeSet::from(["review".into(), "Friendly skill".into()]);
    for provider in ["devin", "github-copilot", "opencode"] {
        let context = HarnessContext {
            session_id: "fixture",
            provider,
            resume_id: None,
            model: None,
            reasoning_effort: None,
            mode: "ask",
        };
        let plain = harness_arguments(&context).unwrap();
        assert_eq!(
            harness_arguments_with_skills(&context, &disabled).unwrap(),
            plain,
            "{provider}"
        );
        assert!(
            crate::skill_manager::console_arguments(provider, &disabled).is_empty(),
            "{provider}"
        );
    }
}

#[test]
fn harness_console_uses_literal_resume_arguments_and_never_a_prompt() {
    for (provider, flag) in [
        ("codex", "resume"),
        ("claude", "--resume"),
        ("kimi", "--session"),
        ("glm", "--resume"),
        ("opencode", "--session"),
        ("cline", "--id"),
    ] {
        let context = HarnessContext {
            session_id: "task",
            provider,
            resume_id: Some("session_123"),
            model: Some("example-model"),
            reasoning_effort: None,
            mode: "ask",
        };
        let args = harness_arguments(&context).unwrap();
        assert_eq!(&args[..2], &[flag, "session_123"]);
        assert!(!args
            .iter()
            .any(|arg| arg == "-p" || arg == "--prompt" || arg.starts_with('/')));
        assert!(args
            .windows(2)
            .any(|args| args == ["--model", "example-model"]));
    }
    for id in ["--last", "id\n/prompt", "id; echo bad", "../rollout"] {
        let context = HarnessContext {
            session_id: "task",
            provider: "codex",
            resume_id: Some(id),
            model: None,
            reasoning_effort: None,
            mode: "ask",
        };
        assert!(harness_arguments(&context).is_err());
    }
}
#[test]
fn pi_console_requires_full_access_and_takes_thinking_and_resume() {
    let context = HarnessContext {
        session_id: "task",
        provider: "pi",
        resume_id: Some("01a15ba3-9096-76db-bd69-35168c0ecfa9"),
        model: Some("anthropic/sonnet"),
        reasoning_effort: Some("xhigh"),
        mode: "full",
    };
    let args = harness_arguments(&context).unwrap();
    // The TUI may offer to fork a session from another folder, so it takes `--session`.
    assert_eq!(&args[..2], &["--session", "01a15ba3-9096-76db-bd69-35168c0ecfa9"]);
    assert!(args.windows(2).any(|args| args == ["--model", "anthropic/sonnet"]));
    assert!(args.windows(2).any(|args| args == ["--thinking", "xhigh"]));
    for mode in ["ask", "auto", "plan"] {
        assert!(harness_arguments(&HarnessContext { mode, ..context }).unwrap_err().contains("Full access"));
    }
    assert!(harness_arguments(&HarnessContext { reasoning_effort: Some("max"), ..context }).is_err());
}

#[test]
fn muse_console_resumes_with_the_task_mode_model_and_effort() {
    let context = HarnessContext {
        session_id: "task",
        provider: "muse",
        resume_id: Some("01a16681-4036-7383-ab96-9dd8865524d8"),
        model: Some("muse-spark-1.3"),
        reasoning_effort: Some("low"),
        mode: "plan",
    };
    let args = harness_arguments(&context).unwrap();
    assert_eq!(&args[..2], &["resume", "01a16681-4036-7383-ab96-9dd8865524d8"]);
    for pair in [["--approval-mode", "untrusted"], ["--model", "muse-spark-1.3"], ["--reasoning-effort", "low"]] {
        assert!(args.windows(2).any(|args| args == pair), "{args:?}");
    }
    assert!(args.contains(&"--disable-write".to_owned()) && args.contains(&"--disable-shell".to_owned()));
    // The telemetry opt-out follows `resume <id>`: Muse takes options only after it.
    crate::providers::privacy::FORCE.with(|force| force.set(Some(true)));
    let private = harness_arguments(&context).unwrap();
    crate::providers::privacy::FORCE.with(|force| force.set(None));
    assert_eq!(&private[..2], &["resume", "01a16681-4036-7383-ab96-9dd8865524d8"]);
    let at = private.windows(2).position(|pair| pair == ["-c", "telemetry.enabled=false"]).expect("opt-out");
    assert!(at >= 2);
    assert_eq!([&private[..at], &private[at + 2..]].concat(), args);
    let full = harness_arguments(&HarnessContext { mode: "full", resume_id: None, ..context }).unwrap();
    assert!(full.contains(&"--disable-approval".to_owned()) && full.contains(&"--disable-sandbox".to_owned()));
}

#[test]
fn cline_console_sets_tui_mode_effort_and_resume() {
    let context = HarnessContext {
        session_id: "task",
        provider: "cline",
        resume_id: None,
        model: Some("anthropic/claude-sonnet-5.5"),
        reasoning_effort: Some("high"),
        mode: "plan",
    };
    let args = harness_arguments(&context).unwrap();
    assert_eq!(
        args,
        [
            "-i",
            "--plan",
            "--model",
            "anthropic/claude-sonnet-5.5",
            "--thinking",
            "high"
        ]
    );

    let full_context = HarnessContext {
        session_id: "task",
        provider: "cline",
        resume_id: Some("1792719287191_NBdt7_cli"),
        model: None,
        reasoning_effort: None,
        mode: "full",
    };
    let full_args = harness_arguments(&full_context).unwrap();
    assert_eq!(
        full_args,
        ["--id", "1792719287191_NBdt7_cli", "-i", "--auto-approve", "true"]
    );

    let ask_context = HarnessContext {
        session_id: "task",
        provider: "cline",
        resume_id: None,
        model: None,
        reasoning_effort: None,
        mode: "ask",
    };
    let ask_args = harness_arguments(&ask_context).unwrap();
    assert_eq!(ask_args, ["-i", "--auto-approve", "false"]);
}

#[test]
fn hermes_console_uses_resume_and_yolo_and_model() {
    let context = HarnessContext {
        session_id: "task",
        provider: "hermes",
        resume_id: Some("session-123"),
        model: Some("nous/hermes-3-llama-3.1-405b"),
        reasoning_effort: None,
        mode: "full",
    };
    let args = harness_arguments(&context).unwrap();
    assert_eq!(args, ["--resume", "session-123", "--yolo", "--model", "nous/hermes-3-llama-3.1-405b"]);
}

#[test]
fn cursor_console_resumes_with_its_mode_and_model() {
    let context = HarnessContext {
        session_id: "task",
        provider: "cursor",
        resume_id: Some("aa1e2638-6c14-4a30-8eb8-e7ad3e2238ce"),
        model: Some("gpt-5.5"),
        reasoning_effort: Some("high"),
        mode: "plan",
    };
    let args = harness_arguments(&context).unwrap();
    assert_eq!(args, ["--resume", "aa1e2638-6c14-4a30-8eb8-e7ad3e2238ce", "--plan", "--model", "gpt-5.5"]);
    let full = harness_arguments(&HarnessContext { resume_id: None, model: None, reasoning_effort: None, mode: "full", ..context }).unwrap();
    assert_eq!(full, ["--force"]);
    let standard = harness_arguments(&HarnessContext { resume_id: None, model: None, reasoning_effort: None, mode: "ask", ..context }).unwrap();
    assert!(standard.is_empty());
}

#[test]
fn copilot_console_uses_the_direct_cli_only_when_task_controls_are_not_needed() {
    let context = HarnessContext {
        session_id: "task",
        provider: "github-copilot",
        resume_id: None,
        model: Some("default"),
        reasoning_effort: None,
        mode: "ask",
    };
    assert_eq!(harness_arguments(&context).unwrap(), ["--no-auto-update"]);
    let selected_model = harness_arguments(&HarnessContext {
        model: Some("claude-sonnet-4.5"),
        ..context
    })
    .unwrap();
    assert_eq!(selected_model, ["--no-auto-update", "--model=claude-sonnet-4.5"]);
    for mode in ["auto", "plan", "full"] {
        assert!(harness_arguments(&HarnessContext { mode, ..context })
            .unwrap_err()
            .contains("cannot enforce"));
    }
    assert!(harness_arguments(&HarnessContext {
        resume_id: Some("copilot-session"),
        ..context
    })
    .unwrap_err()
    .contains("cannot resume"));
}

#[test]
fn harness_console_explicitly_preserves_restricted_permissions() {
    let context = HarnessContext {
        session_id: "task",
        provider: "codex",
        resume_id: None,
        model: None,
        reasoning_effort: Some("high"),
        mode: "plan",
    };
    let args = harness_arguments(&context).unwrap();
    assert!(args
        .windows(2)
        .any(|args| args == ["--sandbox", "read-only"]));
    assert!(args
        .windows(2)
        .any(|args| args == ["--ask-for-approval", "never"]));
    assert!(!args.iter().any(|arg| arg.contains("danger")));
    let context = HarnessContext {
        provider: "claude",
        mode: "ask",
        reasoning_effort: None,
        ..context
    };
    let args = harness_arguments(&context).unwrap();
    assert!(args
        .windows(2)
        .any(|args| args == ["--permission-mode", "default"]));
    assert!(!args.iter().any(|arg| arg.contains("danger")));
}

#[test]
fn new_harness_consoles_preserve_modes_and_reject_acp_only_binary() {
    let context = HarnessContext {
        session_id: "task",
        provider: "opencode",
        resume_id: None,
        model: Some("provider/model"),
        reasoning_effort: None,
        mode: "plan",
    };
    let args = harness_arguments(&context).unwrap();
    assert!(args.windows(2).any(|args| args == ["--agent", "plan"]));
    assert!(!args.iter().any(|arg| arg == "--auto"));
    let args = harness_arguments(&HarnessContext {
        provider: "glm",
        mode: "ask",
        ..context
    })
    .unwrap();
    assert!(args
        .windows(2)
        .any(|args| args == ["--permission-mode", "default"]));
    // Only the ACP server installed: no console for the task's antigravity arguments.
    assert!(agy_console_executable(
        Some(Path::new("/opt/agy_acp_server.par").to_path_buf()),
        || None
    )
    .unwrap_err()
    .contains("ACP server"));
    // Grok Build's TUI resumes by ID and takes its native permission modes.
    let args = harness_arguments(&HarnessContext {
        provider: "grok",
        resume_id: Some("01a0c6e4-07e8-7751-a18f-902b23e7446c"),
        model: Some("grok-4.7"),
        reasoning_effort: Some("low"),
        mode: "plan",
        ..context
    })
    .unwrap();
    assert_eq!(
        args,
        [
            "--resume",
            "01a0c6e4-07e8-7751-a18f-902b23e7446c",
            "--no-auto-update",
            "--permission-mode",
            "plan",
            "--model",
            "grok-4.7",
            "--reasoning-effort",
            "low"
        ]
    );
    let full = harness_arguments(&HarnessContext { provider: "grok", mode: "full", ..context }).unwrap();
    assert!(full.windows(2).any(|args| args == ["--permission-mode", "bypassPermissions"]));
    // MiMo is Claude Code underneath: Claude flags, MiMo default model.
    let mimo = harness_arguments(&HarnessContext {
        provider: "mimo",
        model: None,
        mode: "auto",
        ..context
    })
    .unwrap();
    assert_eq!(mimo, ["--permission-mode", "acceptEdits", "--model", "mimo-v2.6-pro"]);
    // Approve for me is Claude Code's auto mode, as in task runs.
    for provider in ["claude", "glm", "mimo", "alibaba"] {
        let review = harness_arguments(&HarnessContext { provider, mode: "review", ..context }).unwrap();
        assert!(review.windows(2).any(|args| args == ["--permission-mode", "auto"]), "{provider}");
    }
}

#[test]
fn antigravity_console_allows_agy_cli_and_rejects_acp_server() {
    assert!(is_agy_executable(Path::new("/usr/local/bin/agy")));
    assert!(is_agy_executable(Path::new(if cfg!(windows) {
        r"C:\Tools\AGY.EXE"
    } else {
        "/tools/AGY.EXE"
    })));
    assert!(!is_agy_executable(Path::new("/opt/agy_acp_server.par")));
    assert!(!is_agy_executable(Path::new(if cfg!(windows) {
        r"C:\Tools\agy_acp_server.exe"
    } else {
        "/tools/agy_acp_server.exe"
    })));

    let context = HarnessContext {
        session_id: "task",
        provider: "antigravity",
        resume_id: Some("conv-123"),
        model: Some("gemini-3-pro"),
        reasoning_effort: Some("high"),
        mode: "plan",
    };
    let agy = Path::new("/usr/local/bin/agy");
    let acp_server = Path::new("/opt/agy_acp_server.par");
    let console_executable = |installed: Option<&Path>, on_path: Option<&Path>| {
        agy_console_executable(installed.map(Path::to_path_buf), || {
            on_path.map(Path::to_path_buf)
        })
    };
    // agy only: the CLI is the console executable, whatever else is installed.
    assert_eq!(
        resolve_harness_executable("antigravity", Some(agy.to_path_buf())),
        Ok(agy.to_path_buf())
    );
    // The server installed next to the CLI (`executable` prefers it): agy comes from PATH,
    // with the agy arguments below.
    assert_eq!(
        console_executable(Some(acp_server), Some(agy)),
        Ok(agy.to_path_buf())
    );
    // Server only: refused. Uninstalled: the generic message, not the ACP-only one.
    assert_eq!(
        console_executable(Some(acp_server), None).unwrap_err(),
        ANTIGRAVITY_ACP_CONSOLE_ERROR
    );
    assert_eq!(
        console_executable(None, None).unwrap_err(),
        "Install this harness before opening its console."
    );
    // Whatever this machine has installed, the real lookup names the CLI or says why not.
    match resolve_harness_executable("antigravity", crate::providers::executable("antigravity")) {
        Ok(path) => assert!(is_agy_executable(&path)),
        Err(error) => assert!(
            error == "Install this harness before opening its console."
                || error == ANTIGRAVITY_ACP_CONSOLE_ERROR,
            "{error}"
        ),
    }
    assert_eq!(
        harness_arguments_for(&context).unwrap(),
        [
            "--conversation",
            "conv-123",
            "--mode",
            "plan",
            "--model",
            "gemini-3-pro",
            "--effort",
            "high"
        ]
    );
    assert_eq!(
        harness_arguments_for(&HarnessContext {
            resume_id: None,
            model: None,
            reasoning_effort: None,
            mode: "auto",
            ..context
        })
        .unwrap(),
        ["--mode", "accept-edits"]
    );
    assert!(harness_arguments_for(&HarnessContext {
        resume_id: None,
        model: None,
        reasoning_effort: None,
        mode: "review",
        ..context
    })
    .unwrap_err()
    .contains("Approve for me"));
    assert_eq!(
        harness_arguments_for(&HarnessContext {
            resume_id: None,
            model: None,
            reasoning_effort: None,
            mode: "full",
            ..context
        })
        .unwrap(),
        ["--dangerously-skip-permissions"]
    );
    // Standard is the documented one-session pin (agentMode ""), never `--mode`, which has
    // no default value. The pin also holds when the console resumes with a model and effort.
    for (standard, expected) in [
        (
            HarnessContext {
                resume_id: None,
                model: None,
                reasoning_effort: Some("custom"),
                mode: "ask",
                ..context
            },
            vec!["--settings", r#"{"agentMode":""}"#],
        ),
        (
            HarnessContext { mode: "ask", ..context },
            vec![
                "--conversation",
                "conv-123",
                "--settings",
                r#"{"agentMode":""}"#,
                "--model",
                "gemini-3-pro",
                "--effort",
                "high",
            ],
        ),
    ] {
        let args = harness_arguments_for(&standard).unwrap();
        assert_eq!(args, expected);
        assert!(args.iter().all(|arg| arg != "--mode" && arg != "default"));
    }
    // Plan, Accept edits and Full access use the CLI's own flags, never the settings pin.
    for mode in ["plan", "auto", "full"] {
        let args = harness_arguments_for(&HarnessContext { mode, ..context }).unwrap();
        assert!(args.iter().all(|arg| arg != "--settings" && !arg.contains("agentMode")), "{mode}");
    }
}

struct TestShell {
    terms: Terminals,
    id: String,
    pid: u32,
    exited: mpsc::Receiver<()>,
}
impl Drop for TestShell {
    fn drop(&mut self) {
        // Failed assertions must not leave their intentionally stubborn shell running.
        unsafe {
            libc::kill(-(self.pid as i32), libc::SIGKILL);
        }
    }
}

fn shell(script: &str) -> TestShell {
    shell_with_harness(script, None)
}

fn shell_with_harness(script: &str, harness: Option<(&str, mpsc::Receiver<()>)>) -> TestShell {
    let pty = native_pty_system().openpty(size(80, 24)).unwrap();
    let mut command = CommandBuilder::new("/bin/sh");
    command.args(["-c", script]);
    let mut child = pty.slave.spawn_command(command).unwrap();
    let pid = child.process_id().unwrap();
    drop(pty.slave);
    let mut reader = pty.master.try_clone_reader().unwrap();
    let closed = Arc::new(AtomicBool::new(false));
    #[cfg(target_os = "linux")]
    let writer: Box<dyn Write + Send> =
        Box::new(LinuxPtyWriter::new(pty.master.as_ref(), closed.clone()).unwrap());
    #[cfg(not(target_os = "linux"))]
    let writer = pty.master.take_writer().unwrap();
    let writer = Arc::new(Mutex::new(writer));
    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
    let (exit_tx, exited) = mpsc::sync_channel(1);
    let id = "terminal-under-test".to_string();
    let terms = Terminals::default();
    let (harness_session, wait) =
        harness.map_or((None, None), |(sid, wait)| (Some(sid.to_owned()), Some(wait)));
    let live_harness = {
        let mut registry = terms.lock().unwrap();
        let live_harness = LiveHarnessGuard::register(&terms, &id, harness_session.as_deref());
        registry.insert(
            id.clone(),
            Terminal {
                master: pty.master,
                writer,
                shell_pid: Some(pid),
                shell_name: "sh".into(),
                closed,
                harness_session,
                run_script: false,
            },
        );
        live_harness
    };
    let registry = terms.clone();
    std::thread::spawn(move || {
        let mut buf = [0; 8192];
        let mut ready = false;
        loop {
            let n = match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                    ) =>
                {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(_) => break,
            };
            if !ready && String::from_utf8_lossy(&buf[..n]).contains("ready") {
                ready = true;
                let _ = ready_tx.send(());
            }
        }
        if let Some(wait) = wait {
            let _ = wait.recv();
        }
        child.wait().unwrap();
        drop(live_harness);
        drop(registry);
        let _ = exit_tx.send(());
    });
    ready_rx
        .recv_timeout(Duration::from_secs(3))
        .expect("Shell did not become ready");
    TestShell {
        terms,
        id,
        pid,
        exited,
    }
}

#[test]
fn closing_harness_stays_active_until_its_child_is_reaped() {
    let (allow_wait, wait) = mpsc::channel();
    let session_id = "closing-harness";
    let shell = shell_with_harness("printf ready; read line", Some((session_id, wait)));
    assert!(harness_running(&shell.terms, session_id).unwrap());
    assert_eq!(active_harness_sessions(&shell.terms).unwrap(), [session_id]);

    close(&shell.terms, &shell.id).unwrap();
    assert!(shell.terms.lock().unwrap().is_empty());
    assert!(harness_running(&shell.terms, session_id).unwrap());
    assert_eq!(active_harness_sessions(&shell.terms).unwrap(), [session_id]);
    let other_terms = Terminals::default();
    assert!(!harness_running(&other_terms, session_id).unwrap());
    assert!(active_harness_sessions(&other_terms).unwrap().is_empty());

    allow_wait.send(()).unwrap();
    shell.exited.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(!harness_running(&shell.terms, session_id).unwrap());
    assert!(active_harness_sessions(&shell.terms).unwrap().is_empty());
}

#[test]
fn terminal_activity_distinguishes_idle_shells_from_foreground_background_and_exec_jobs() {
    for (script, busy) in [
        ("printf ready; read line", false),
        ("sleep 30 & printf ready; read line", true),
        ("printf ready; sleep 30; :", true),
        ("printf ready; exec sleep 30", true),
    ] {
        let shell = shell(script);
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        let result = loop {
            let result = activity(&shell.terms, &shell.id).unwrap();
            if result.running == busy || std::time::Instant::now() >= deadline {
                break result;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(result.running, busy, "{script}: {result:?}");
        assert!(!result.uncertain, "{script}: {result:?}");
        if busy {
            assert!(result.process_names.iter().any(|name| name == "sleep"));
        }
        close(&shell.terms, &shell.id).unwrap();
        shell.exited.recv_timeout(Duration::from_secs(3)).unwrap();
        let result = activity(&shell.terms, &shell.id).unwrap();
        assert!(!result.running && !result.uncertain);
    }
}

#[test]
fn terminal_activity_treats_an_open_harness_console_as_busy() {
    let shell = shell("printf ready; read line");
    shell.terms.lock().unwrap().get_mut(&shell.id).unwrap().harness_session = Some("task".into());
    let result = activity(&shell.terms, &shell.id).unwrap();
    assert!(result.running);
    assert!(!result.uncertain);
    close(&shell.terms, &shell.id).unwrap();
    shell.exited.recv_timeout(Duration::from_secs(3)).unwrap();
}

#[test]
fn terminal_activity_treats_a_run_script_as_busy_even_between_child_processes() {
    let shell = shell("printf ready; read line");
    shell.terms.lock().unwrap().get_mut(&shell.id).unwrap().run_script = true;
    let result = activity(&shell.terms, &shell.id).unwrap();
    assert!(result.running);
    assert!(!result.uncertain);
    close(&shell.terms, &shell.id).unwrap();
    shell.exited.recv_timeout(Duration::from_secs(3)).unwrap();
}

#[test]
fn terminal_activity_protects_a_live_terminal_when_process_identity_is_unknown() {
    let shell = shell("printf ready; read line");
    shell.terms.lock().unwrap().get_mut(&shell.id).unwrap().shell_pid = None;
    let result = activity(&shell.terms, &shell.id).unwrap();
    // Restore ownership before any assertions so fixture cleanup remains reliable.
    shell.terms.lock().unwrap().get_mut(&shell.id).unwrap().shell_pid = Some(shell.pid);
    assert!(result.uncertain);
    assert!(!result.running);
    close(&shell.terms, &shell.id).unwrap();
    shell.exited.recv_timeout(Duration::from_secs(3)).unwrap();
}

#[test]
fn close_reaps_a_shell_that_ignores_hangup() {
    let shell = shell("trap '' HUP; printf ready; while :; do sleep 1; done");
    close(&shell.terms, &shell.id).unwrap();
    assert!(
        shell.exited.recv_timeout(Duration::from_secs(2)).is_ok(),
        "Shell ignoring SIGHUP survived terminal close"
    );
}

#[test]
fn task_deletion_requires_harness_to_close_but_preserves_ordinary_shells() {
    let shell = shell("printf ready; exec sleep 30");
    let (mut state, project) = crate::concurrent_task_tests::test_state();
    let sid = state.store.lock().unwrap()
        .create_session(&project, "codex", "default", "ask").unwrap().id;
    Arc::get_mut(&mut state).unwrap().terminals = shell.terms.clone();
    shell.terms.lock().unwrap().get_mut(&shell.id).unwrap().harness_session = Some(sid.clone());
    assert!(crate::task_deletion::delete_state(&state, &sid).unwrap_err().contains("harness"));
    shell.terms.lock().unwrap().get_mut(&shell.id).unwrap().harness_session = None;
    assert!(crate::task_deletion::delete_state(&state, &sid).is_ok());
    assert!(shell.terms.lock().unwrap().contains_key(&shell.id));
    close(&shell.terms, &shell.id).unwrap();
    shell.exited.recv_timeout(Duration::from_secs(3)).unwrap();
}

#[test]
fn close_is_not_blocked_by_a_full_terminal_input_buffer() {
    let shell =
        shell("trap '' HUP; stty -echo -icanon; printf ready; while :; do sleep 1; done");
    let terms = shell.terms.clone();
    let id = shell.id.clone();
    let (write_tx, write_rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let _ = write_tx.send(write(&terms, &id, &"x".repeat(64 * 1024)));
    });
    assert!(
        write_rx.recv_timeout(Duration::from_millis(150)).is_err(),
        "The test needs a blocked PTY writer"
    );
    let terms = shell.terms.clone();
    let id = shell.id.clone();
    let (close_tx, close_rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let _ = close_tx.send(close(&terms, &id));
    });
    close_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("Blocked writer prevented closing terminal")
        .unwrap();
    let write_result = write_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("Writer stayed blocked after close");
    if cfg!(target_os = "linux") {
        assert!(
            write_result.is_err(),
            "Closed terminal accepted pending input"
        );
    }
    assert!(
        shell.exited.recv_timeout(Duration::from_secs(2)).is_ok(),
        "Closed terminal left a reader or child alive"
    );
}

#[test]
fn linux_writer_cancels_even_while_slave_remains_open_and_never_writes_on_drop() {
    let pty = native_pty_system().openpty(size(80, 24)).unwrap();
    let fd = pty.master.as_raw_fd().unwrap();
    let mut termios = std::mem::MaybeUninit::<libc::termios>::uninit();
    // SAFETY: get attributes initializes termios before use; setting raw mode
    // makes unconsumed input fill the PTY instead of being line-buffered.
    unsafe {
        assert_eq!(libc::tcgetattr(fd, termios.as_mut_ptr()), 0);
        let mut termios = termios.assume_init();
        libc::cfmakeraw(&mut termios);
        assert_eq!(libc::tcsetattr(fd, libc::TCSANOW, &termios), 0);
    }
    let closed = Arc::new(AtomicBool::new(false));
    let mut writer = LinuxPtyWriter::new(pty.master.as_ref(), closed.clone()).unwrap();
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let result = writer.write_all(&vec![b'x'; 64 * 1024]);
        drop(writer);
        let _ = tx.send(result);
    });
    assert!(
        rx.recv_timeout(Duration::from_millis(150)).is_err(),
        "The fixture needs a full PTY input buffer"
    );
    closed.store(true, Ordering::SeqCst);
    let error = rx
        .recv_timeout(Duration::from_secs(2))
        .expect("Closed writer or its destructor remained blocked")
        .unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
    drop(pty.slave);
}
