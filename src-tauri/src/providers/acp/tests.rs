#[test]
fn antigravity_args_give_acp_only_to_the_agy_cli() {
    let args = |program: &str| {
        let mut command = tokio::process::Command::new(program);
        super::antigravity_args(&mut command);
        let args = command.as_std().get_args().map(|arg| arg.to_string_lossy().into_owned()).collect::<Vec<_>>();
        let disable_update = command.as_std().get_envs().find(|(k, _)| *k == "AGY_CLI_DISABLE_AUTO_UPDATE").and_then(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()));
        (args, disable_update)
    };
    for telemetry_off in [false, true] {
        super::super::privacy::FORCE.with(|force| force.set(Some(telemetry_off)));
        let mut expected_agy = vec!["acp".to_owned(), "--process-per-session".to_owned()];
        if telemetry_off {
            expected_agy.push("--disable-telemetry".to_owned());
        }
        if let Some(home) = crate::agent_usage_providers::home().filter(|p| p.is_absolute()) {
            expected_agy.push("--gemini-dir".to_owned());
            expected_agy.push(home.join(".gemini").to_string_lossy().into_owned());
        }
        let mut agy = vec!["agy", "agy.exe", "AGY.EXE", "/usr/local/bin/agy", "/custom/dir/agy"];
        if cfg!(windows) {
            agy.push(r"C:\Program Files\Antigravity\agy.exe");
        }
        for program in agy {
            let (got, env) = args(program);
            assert_eq!(got, expected_agy, "{program} (telemetry_off={telemetry_off})");
            assert_eq!(env.as_deref(), Some("true"), "{program}");
            assert!(!got.iter().any(|a| a == "--dangerously-skip-permissions"), "discovery args stay clean");
        }
        let server: &[&str] = if cfg!(target_os = "linux") { &["--uid="] } else { &[] };
        for program in ["agy_acp_server.par", "agy_acp_server.exe", "/opt/agy_acp_server.par", "/opt/agy/server", "agy-wrapper"] {
            let (got, env) = args(program);
            assert_eq!(got, server, "{program}");
            assert_eq!(env, None, "{program}");
        }
    }
    super::super::privacy::FORCE.with(|force| force.set(None));
}

#[test]
fn antigravity_gemini_dir_respects_command_home_and_overrides() {
    let custom_home = if cfg!(windows) { r"C:\custom-home" } else { "/custom/conn-home" };
    let fallback_home = if cfg!(windows) { r"C:\fallback-home" } else { "/fallback/home" };
    let chosen = if cfg!(windows) { r"C:\chosen\gemini" } else { "/chosen/gemini" };
    let custom = PathBuf::from(custom_home).join(".gemini").to_string_lossy().into_owned();
    let fallback = PathBuf::from(fallback_home).join(".gemini").to_string_lossy().into_owned();
    let arg_list = |command: &tokio::process::Command| {
        command
            .as_std()
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
    };
    let gemini_arg = |command: &tokio::process::Command| {
        let args = arg_list(command);
        args.iter().position(|a| a == "--gemini-dir").map(|pos| args[pos + 1].clone())
    };
    let host_blocked = |command: &tokio::process::Command| {
        command
            .as_std()
            .get_envs()
            .any(|(k, v)| k == "GEMINI_DIR" && v.is_none())
    };

    // No GEMINI_DIR anywhere: the command `HOME` (such as a named connection's) pins
    // `--gemini-dir`, and an inherited host GEMINI_DIR is never passed on.
    let mut command = tokio::process::Command::new("/usr/local/bin/agy");
    command.env("HOME", custom_home);
    super::antigravity_gemini_dir_with(&mut command, Some(PathBuf::from(fallback_home)), false, false, None);
    assert_eq!(gemini_arg(&command), Some(custom.clone()));
    assert!(host_blocked(&command), "Named Connection HOME must keep the host GEMINI_DIR out");

    // Without a command `HOME`/`USERPROFILE`, the process home's `.gemini` is pinned:
    // a host GEMINI_DIR does not suppress it, since agy reads no variable.
    let mut command = tokio::process::Command::new("/usr/local/bin/agy");
    super::antigravity_gemini_dir_with(&mut command, Some(PathBuf::from(fallback_home)), false, false, None);
    assert_eq!(gemini_arg(&command), Some(fallback.clone()));
    assert!(host_blocked(&command));

    // A `GEMINI_DIR` (any letter case) or `ANTIGRAVITY_GEMINI_DIR` on the command, from a
    // named connection or the provider environment, is the directory the user chose: agy
    // reads no variable, so it is passed as `--gemini-dir` and removed.
    for key in ["GEMINI_DIR", "gemini_dir", "ANTIGRAVITY_GEMINI_DIR"] {
        let mut command = tokio::process::Command::new("/usr/local/bin/agy");
        command.env("HOME", custom_home);
        command.env(key, chosen);
        super::antigravity_gemini_dir_with(&mut command, Some(PathBuf::from(fallback_home)), false, false, None);
        assert_eq!(gemini_arg(&command), Some(chosen.to_owned()), "{key}");
        assert_eq!(arg_list(&command).iter().filter(|arg| arg.starts_with("--gemini")).count(), 1, "{key}");
        assert!(
            command.as_std().get_envs().all(|(name, value)| name != key || value.is_none()),
            "{key} must be removed"
        );
    }

    // Case-insensitive `home` / `userprofile` matching on `command`.
    let mut command = tokio::process::Command::new("/usr/local/bin/agy");
    command.env("home", custom_home);
    super::antigravity_gemini_dir_with(&mut command, Some(PathBuf::from(fallback_home)), false, false, None);
    assert_eq!(gemini_arg(&command), Some(custom.clone()));

    // Relative `HOME` falls back to absolute `USERPROFILE` rather than dropping `--gemini-dir`.
    let mut command = tokio::process::Command::new("/usr/local/bin/agy");
    command.env("HOME", "relative/home");
    command.env("userprofile", custom_home);
    super::antigravity_gemini_dir_with(&mut command, Some(PathBuf::from(fallback_home)), false, false, None);
    assert_eq!(gemini_arg(&command), Some(custom.clone()));

    // Relative `HOME` with no `USERPROFILE` falls back to absolute process home.
    let mut command = tokio::process::Command::new("/usr/local/bin/agy");
    command.env("HOME", "relative/home");
    super::antigravity_gemini_dir_with(&mut command, Some(PathBuf::from(fallback_home)), false, false, None);
    assert_eq!(gemini_arg(&command), Some(fallback.clone()));

    // Existing `--gemini-dir` or `--gemini_dir` arg suppresses adding a second one and
    // wins over a GEMINI_DIR variable, which is still removed.
    for existing in [
        vec!["--gemini-dir", "/explicit/gemini"],
        vec!["--gemini-dir=/explicit/gemini"],
        vec!["--gemini_dir", "/explicit/gemini"],
        vec!["--gemini_dir=/explicit/gemini"],
    ] {
        let mut command = tokio::process::Command::new("/usr/local/bin/agy");
        command.args(&existing).env("GEMINI_DIR", chosen);
        super::antigravity_gemini_dir(&mut command);
        let count = arg_list(&command)
            .iter()
            .filter(|arg| arg.starts_with("--gemini-dir") || arg.starts_with("--gemini_dir"))
            .count();
        assert_eq!(count, 1, "existing={existing:?}");
        assert!(host_blocked(&command), "existing={existing:?}");
    }
}

#[test]
fn antigravity_named_connection_relative_paths_fail_before_launch() {
    let custom_home = if cfg!(windows) { r"C:\conn-home" } else { "/conn-home" };
    // agy resolves a relative path against the project folder, which would put the
    // Gemini directory (settings, conversation store, credentials) inside it.
    for (key, value) in [
        ("HOME", "relative/home"),
        ("userprofile", "relative/profile"),
        ("GEMINI_DIR", "relative/gemini"),
        ("antigravity_gemini_dir", "relative/gemini"),
    ] {
        let mut command = tokio::process::Command::new("/usr/local/bin/agy");
        command.env(key, value);
        let err = super::antigravity_gemini_dir_isolated(&mut command, &[("HOME".into(), custom_home.into())], &[])
            .expect_err("a relative path must fail the launch");
        assert_eq!(
            err,
            format!("Antigravity needs an absolute path for {} in this named connection.", key.to_ascii_uppercase()),
            "{key}"
        );
        assert!(command.as_std().get_args().next().is_none(), "a refused launch is not prepared");
    }
    assert!(super::connection_overrides_home(&[("HOME".into(), "relative/home".into())]));

    // The same connection with an absolute HOME launches as before.
    let mut command = tokio::process::Command::new("/usr/local/bin/agy");
    command.env("HOME", custom_home);
    super::antigravity_gemini_dir_isolated(&mut command, &[("HOME".into(), custom_home.into())], &[]).unwrap();
    let args: Vec<_> = command.as_std().get_args().map(|a| a.to_string_lossy().into_owned()).collect();
    assert_eq!(args, ["--gemini-dir".to_owned(), PathBuf::from(custom_home).join(".gemini").to_string_lossy().into_owned()]);
}

#[test]
fn named_connection_gemini_dir_beats_provider_gemini_dir() {
    let shared = if cfg!(windows) { r"C:\shared" } else { "/shared" };
    let isolated = if cfg!(windows) { r"C:\isolated" } else { "/isolated" };
    for key in ["ANTIGRAVITY_GEMINI_DIR", "gemini_dir"] {
        // Merged command env: provider GEMINI_DIR plus the connection's own variable.
        let mut command = tokio::process::Command::new("/usr/local/bin/agy");
        command.env("GEMINI_DIR", shared).env(key, isolated);
        super::antigravity_gemini_dir_isolated(&mut command, &[(key.into(), isolated.into())], &[]).unwrap();
        let args: Vec<_> = command.as_std().get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args, ["--gemini-dir".to_owned(), isolated.to_owned()], "{key}");
    }
    assert_eq!(super::connection_gemini_dir(&[("PATH".into(), "/bin".into())]), None);
    assert_eq!(
        super::connection_gemini_dir(&[("antigravity_gemini_dir".into(), "/b".into()), ("Gemini_Dir".into(), "/a".into())]),
        Some(PathBuf::from("/a"))
    );
}

#[test]
fn named_connection_relative_gemini_dir_args_fail_before_launch() {
    let expected = "Antigravity needs an absolute path for --gemini-dir in this named connection.";
    for args in [
        vec!["--gemini-dir", "rel"],
        vec!["--gemini-dir=rel"],
        vec!["--gemini_dir=rel"],
        vec!["--gemini_dir", "rel"],
        vec!["--gemini-dir"],
        vec!["--gemini-dir=  "],
    ] {
        let mut command = tokio::process::Command::new("/usr/local/bin/agy");
        command.args(&args);
        let owned: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        let err = super::antigravity_gemini_dir_isolated(&mut command, &[], &owned).expect_err("relative must fail");
        assert_eq!(err, expected, "{args:?}");
        assert_eq!(command.as_std().get_args().count(), args.len(), "a refused launch is not prepared");
    }
    let explicit = if cfg!(windows) { r"C:\abs\path" } else { "/abs/path" };
    let mut command = tokio::process::Command::new("/usr/local/bin/agy");
    command.args(["--gemini-dir", explicit]).env("GEMINI_DIR", "/shared");
    super::antigravity_gemini_dir_isolated(
        &mut command,
        &[("ANTIGRAVITY_GEMINI_DIR".into(), "/isolated".into())],
        &["--gemini-dir".into(), explicit.into()],
    )
    .unwrap();
    let args: Vec<_> = command.as_std().get_args().map(|a| a.to_string_lossy().into_owned()).collect();
    assert_eq!(args, ["--gemini-dir".to_owned(), explicit.to_owned()]);
}

use super::super::tests::config;
use super::*;

#[test]
fn acp_errors_preserve_structured_cause_without_serializing_opaque_data() {
    let mut p = Protocol::new(config("antigravity"));
    let error = p.receive(json!({"id":2,"error":{"code":-32603,"message":"Internal error","data":{"message":"ValueError: invalid working directory","apiKey":"fixture-secret","stack":"private opaque metadata"}}})).err().unwrap();
    assert!(error.contains("session creation or resume"));
    assert!(error.contains("ValueError: invalid working directory"));
    assert!(!error.contains("fixture-secret"));
    assert!(!error.contains("private opaque metadata"));
}

// OpenCode ACP 2.3.2 prompt error from issue #391.
fn prompt_auth_error(id: u64) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{
        "code":-32000,"message":"Authentication required: provider authentication required","data":{}
    }})
}

#[test]
fn opencode_prompt_auth_error_names_the_resolved_default_model() {
    let mut p = Protocol::new(config("opencode"));
    assert_eq!(p.receive(capabilities()).unwrap().write[0]["method"], "session/new");
    // Model selection reported by session/new in the issue recording.
    let session = json!({"sessionId":"ses_fixture","configOptions":[
        {"id":"model","category":"model","type":"select","currentValue":"openai/gpt-6.2-sol","options":[
            {"value":"openai/gpt-6.2-sol","name":"GPT-6.2 Sol"},
            {"value":"opencode/deepseek-v4.1-flash-free","name":"DeepSeek V4.1 Flash Free"}]}
    ]});
    let prompt = p.receive(response(2, session)).unwrap();
    assert_eq!(prompt.write[0]["method"], "session/prompt");
    let error = p.receive(prompt_auth_error(3)).err().unwrap();
    assert!(error.contains("cannot use the selected model \"openai/gpt-6.2-sol\""), "{error}");
    assert!(error.contains("Add openai credentials"), "{error}");
    assert!(error.contains("opencode/deepseek-v4.1-flash-free"), "{error}");
    assert!(!error.contains("Sign in using its own CLI"), "{error}");
}

#[test]
fn antigravity_prompt_auth_error_keeps_the_cli_sign_in_hint() {
    let mut p = Protocol::new(config("antigravity"));
    p.receive(capabilities()).unwrap();
    // Antigravity must advertise the task's approval mode before any prompt is sent.
    let session = json!({"sessionId":"remote","modes":{"currentModeId":"default","availableModes":[{"id":"default"}]}});
    let set_mode = p.receive(response(2, session)).unwrap();
    assert_eq!(set_mode.write[0]["method"], "session/set_mode");
    let set_mode_id = set_mode.write[0]["id"].as_u64().unwrap();
    let prompt = p.receive(response(set_mode_id, json!({}))).unwrap();
    assert_eq!(prompt.write[0]["method"], "session/prompt");
    assert_eq!(prompt.write[0]["id"], 3);
    // Antigravity keeps its own `agy` sign-in hint (with the server's words), never
    // OpenCode's model-credential message.
    let error = p.receive(prompt_auth_error(3)).err().unwrap();
    assert!(error.starts_with(ANTIGRAVITY_SIGN_IN), "{error}");
    assert!(error.contains("Authentication required"), "{error}");
    assert!(!error.contains("cannot use the selected model"), "{error}");
}

#[test]
fn opencode_pre_prompt_auth_errors_keep_the_cli_sign_in_hint() {
    for id in [1, 2, 5] {
        let mut cfg = config("opencode");
        cfg.model = "vendor/b".into();
        cfg.resume_id = Some("remote".into());
        let mut p = Protocol::new(cfg);
        assert_eq!(p.initial()["method"], "initialize");
        if id >= 2 {
            assert_eq!(p.receive(capabilities()).unwrap().write[0]["method"], "session/load");
        }
        if id == 5 {
            p.receive(response(2, metadata())).unwrap();
            let selection = p.receive(response(4, json!({}))).unwrap();
            assert_eq!(selection.write[0]["id"], 5);
            assert_eq!(selection.write[0]["params"]["configId"], "model");
        }
        assert_eq!(
            p.receive(prompt_auth_error(id)).err().unwrap(),
            "opencode requires authentication. Sign in using its own CLI or official extension, then retry."
        );
    }
}

#[cfg(unix)]
fn fixture(script: &str) -> Command {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", script]);
    command
}

#[cfg(unix)]
#[tokio::test]
async fn metadata_survives_missing_commands_after_slow_startup() {
    assert!(DISCOVERY_STARTUP >= Duration::from_secs(60));
    let command = fixture(r#"
            sleep 0.1
            read -r initialize
            printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}'
            read -r session
            printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"fixture","models":{"availableModels":[{"modelId":"model-fixture","name":"Model fixture"}]}}}'
            read -r forbidden
        "#);
    let start = std::time::Instant::now();
    let (metadata, commands) = inspect_state(command, &std::env::temp_dir(), true, false, false, Duration::from_secs(2), Duration::from_millis(20)).await.unwrap();
    assert_eq!(metadata["sessionId"], "fixture");
    assert!(parse_models(&metadata).iter().any(|model| model.id == "model-fixture"));
    assert!(commands.is_none());
    assert!(start.elapsed() < Duration::from_secs(1));
}

#[cfg(unix)]
#[tokio::test]
async fn readiness_distinguishes_startup_authentication_and_session_failures() {
    for (reply, state, acp_ready) in [
        (r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":2}}"#, "startupFailed", false),
        (r#"{"jsonrpc":"2.0","id":2,"error":{"code":-32000,"message":"Login required"}}"#, "authenticationRequired", true),
        (r#"{"jsonrpc":"2.0","id":2,"error":{"code":-32603,"message":"Invalid working directory"}}"#, "sessionFailed", true),
        (r#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"ready","modes":{"availableModes":[{"id":"default"}]}}}"#, "ready", true),
    ] {
        let startup = if acp_ready { "read -r init; printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocolVersion\":1}}';" } else { "" };
        let command = fixture(&format!("{startup} read -r request; printf '%s\\n' '{reply}'; read -r forbidden"));
        let status = connection_status(inspect_state(command, &std::env::temp_dir(), false, false, false, Duration::from_secs(2), Duration::from_millis(20)).await);
        assert_eq!(status.state, state);
        assert!(status.installed);
        assert_eq!(status.acp_ready, acp_ready);
        assert_eq!(status.session_ready, state == "ready");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn readiness_reports_timeout_and_stderr_cause_without_credentials() {
    let failure = inspect_state(fixture("read -r init; sleep 2"), &std::env::temp_dir(), false, false, false, Duration::from_millis(20), COMMAND_GRACE).await.unwrap_err();
    assert_eq!(failure.message, ACP_STARTUP_TIMEOUT);
    assert!(!failure.acp_ready);
    let failure = inspect_state(fixture("printf '%s\\n' 'FutureWarning: Python is deprecated' 'Authorization: Bearer fixture-secret' 'ValueError: invalid cwd' >&2; exit 1"), &std::env::temp_dir(), false, false, false, Duration::from_secs(2), COMMAND_GRACE).await.unwrap_err();
    assert!(failure.message.contains("ValueError: invalid cwd"));
    assert!(!failure.message.contains("fixture-secret"));
}

#[cfg(unix)]
#[tokio::test]
async fn readiness_declines_agent_requests_without_authentication_or_prompts() {
    let command = fixture(r#"
            read -r request
            case "$request" in *'"method":"initialize"'*) ;; *) exit 1;; esac
            printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"authMethods":[{"id":"oauth-personal"}]}}'
            read -r request
            case "$request" in *'"method":"session/new"'*) ;; *) exit 1;; esac
            printf '%s\n' '{"jsonrpc":"2.0","id":90,"method":"fs/write_text_file","params":{"path":"unused","content":"must not write"}}'
            read -r request
            case "$request" in *'"code":-32601'*) ;; *) exit 1;; esac
            printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"ready","modes":{"availableModes":[{"id":"default"}]}}}'
            read -r forbidden
        "#);
    let status = connection_status(inspect_state(command, &std::env::temp_dir(), false, false, false, Duration::from_secs(2), COMMAND_GRACE).await);
    assert_eq!(status.state, "ready");
}

#[cfg(unix)]
#[tokio::test]
async fn readiness_reports_session_failed_when_no_approval_mode_is_advertised() {
    // A mode-less server and a plan-only one both lack `default`, which Standard
    // needs and Accept edits / Full access fall back to.
    for session in [r#"{"sessionId":"ready"}"#, r#"{"sessionId":"ready","modes":{"availableModes":[{"id":"plan"}]}}"#] {
        let script = format!(
            r#"read -r init; printf '%s\n' '{{"jsonrpc":"2.0","id":1,"result":{{"protocolVersion":1}}}}'; read -r request; printf '%s\n' '{{"jsonrpc":"2.0","id":2,"result":{session}}}'; read -r forbidden"#
        );
        let status = connection_status(inspect_state(fixture(&script), &std::env::temp_dir(), false, false, false, Duration::from_secs(2), Duration::from_millis(20)).await);
        assert_eq!(status.state, "sessionFailed", "{session}");
        assert!(status.installed);
        assert!(status.acp_ready);
        assert!(!status.session_ready);
        assert_eq!(status.message, ANTIGRAVITY_CHECK_MODE_UNADVERTISED, "{session}");
        assert!(!status.message.contains("this task's approval mode"));
    }
    let plan_only = json!({"modes":{"availableModes":[{"id":"plan"}]}});
    assert!(!antigravity_advertises_mode(&plan_only));
    assert!(antigravity_advertises_mode(&json!({"modes":{"availableModes":[{"id":"plan"},{"id":"default"}]}})));
    assert_eq!(connection_status(Ok((json!({"modes":{"availableModes":[{"id":"default"}]}}), None))).state, "ready");
}

#[cfg(windows)]
#[test]
fn antigravity_new_and_resumed_sessions_use_ordinary_windows_cwd() {
    for resume_id in [None, Some("saved-session".into())] {
        let mut cfg = config("antigravity");
        cfg.cwd = PathBuf::from(r"\\?\C:\project");
        cfg.resume_id = resume_id;
        let request = Protocol::new(cfg).receive(capabilities()).unwrap().write.remove(0);
        assert_eq!(request["params"]["cwd"], r"C:\project");
    }
}

#[tokio::test]
#[ignore = "Needs installed and signed-in official Antigravity ACP server; never sends a prompt"]
async fn installed_antigravity_opens_session_without_prompt() {
    let owned_root = if crate::secret_store::dir().is_none() {
        let root = std::env::temp_dir().join(format!(
            "pandacode-acp-antigravity-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&root).unwrap();
        crate::secret_store::setup(&root);
        Some(root)
    } else {
        None
    };
    let status = provider_check_connection("antigravity".into()).await;
    if let Some(root) = &owned_root {
        let _ = std::fs::remove_dir_all(root);
    }
    let status = status.unwrap();
    assert_eq!(status.state, "ready", "{}", status.message);
}
fn capabilities() -> Value {
    json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true,"promptCapabilities":{"image":true},"mcpCapabilities":{"http":true}}}})
}
fn metadata() -> Value {
    json!({"sessionId":"remote","configOptions":[
        {"id":"model","category":"model","type":"select","currentValue":"vendor/a","options":[{"value":"vendor/a","name":"Model A"},{"value":"vendor/b","name":"Model B"}]},
        {"id":"mode","category":"mode","type":"select","currentValue":"build","options":[{"value":"build","name":"Build"},{"value":"plan","name":"Plan"}]}
    ]})
}
fn response(id: u64, result: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":result})
}
fn copilot_session() -> Value {
    json!({"sessionId":"copilot-session","configOptions":[
        {"type":"select","id":"mode","category":"mode","currentValue":"https://agentclientprotocol.com/protocol/session-modes#agent","options":[
            {"value":"https://agentclientprotocol.com/protocol/session-modes#agent","name":"Agent"},
            {"value":"https://agentclientprotocol.com/protocol/session-modes#plan","name":"Plan"},
            {"value":"https://agentclientprotocol.com/protocol/session-modes#autopilot","name":"Autopilot"}]},
        {"type":"select","id":"allow_all","category":"permissions","currentValue":"off","options":[{"value":"on"},{"value":"off"}]}],
        "modes":{"availableModes":[
            {"id":"https://agentclientprotocol.com/protocol/session-modes#agent","name":"Agent"},
            {"id":"https://agentclientprotocol.com/protocol/session-modes#plan","name":"Plan"},
            {"id":"https://agentclientprotocol.com/protocol/session-modes#autopilot","name":"Autopilot"}]}})
}
#[test]
fn copilot_initializes_via_acp_and_applies_only_advertised_mode_and_permission_values() {
    for (mode, expected_mode, expected_allow_all) in [
        ("ask", "#agent", "off"),
        ("plan", "#plan", "off"),
        ("full", "#agent", "on"),
    ] {
        let mut cfg = config("github-copilot");
        cfg.mode = mode.into();
        let mut p = Protocol::new(cfg);
        assert_eq!(p.initial()["method"], "initialize");
        assert_eq!(
            p.receive(capabilities()).unwrap().write[0]["method"],
            "session/new"
        );
        let selected_mode = p.receive(response(2, copilot_session())).unwrap();
        assert_eq!(
            selected_mode.write[0]["method"],
            "session/set_config_option"
        );
        assert!(selected_mode.write[0]["params"]["value"]
            .as_str()
            .unwrap()
            .ends_with(expected_mode));
        let permissions = p.receive(response(4, json!({}))).unwrap();
        assert_eq!(permissions.write[0]["params"]["configId"], "allow_all");
        assert_eq!(permissions.write[0]["params"]["value"], expected_allow_all);
        let prompt = p.receive(response(8, json!({}))).unwrap();
        assert_eq!(prompt.write[0]["id"], 3);
        assert_eq!(prompt.write[0]["method"], "session/prompt");
    }
}
#[test]
fn copilot_plan_mode_allows_think_and_declines_other_permissions() {
    let mut cfg = config("github-copilot");
    cfg.mode = "plan".into();
    let mut p = Protocol::new(cfg);
    p.remote_id = "copilot-session".into();
    for (kind, expected) in [
        ("think", "yes"),
        ("execute", "no"),
        ("edit", "no"),
        ("other", "cancelled"),
    ] {
        let mut request = json!({"jsonrpc":"2.0","id":"permission","method":"session/request_permission","params":{"sessionId":"copilot-session","toolCall":{"title":"Requested action","kind":kind},"options":[{"optionId":"yes","kind":"allow_once"},{"optionId":"no","kind":"reject_once"}]}});
        if expected == "cancelled" {
            request["params"]["options"] = json!([]);
        }
        let step = p.receive(request).unwrap();
        assert_eq!(
            step.write[0]["result"]["outcome"]["outcome"],
            if expected == "cancelled" {
                "cancelled"
            } else {
                "selected"
            }
        );
        if expected != "cancelled" {
            assert_eq!(step.write[0]["result"]["outcome"]["optionId"], expected);
        }
        if expected == "no" {
            assert!(step
                .events
                .iter()
                .any(|event| event.text.contains("Plan mode declined")));
        }
    }
}
#[test]
fn copilot_plan_mode_sends_read_search_and_fetch_through_normal_approval() {
    let mut cfg = config("github-copilot");
    cfg.mode = "plan".into();
    let mut p = Protocol::new(cfg);
    p.remote_id = "copilot-session".into();
    for kind in ["read", "search", "fetch"] {
        let request = json!({"jsonrpc":"2.0","id":"permission","method":"session/request_permission","params":{"sessionId":"copilot-session","toolCall":{"title":"Requested action","kind":kind},"options":[{"optionId":"yes","kind":"allow_once"},{"optionId":"no","kind":"reject_once"}]}});
        let step = p.receive(request).unwrap();
        assert!(step.write.is_empty(), "{kind} must wait for the user");
    }
}
#[test]
fn copilot_requires_advertised_permission_and_model_settings() {
    let mut p = Protocol::new(config("github-copilot"));
    p.receive(capabilities()).unwrap();
    let mut session = copilot_session();
    session["configOptions"] = json!([session["configOptions"][0].clone()]);
    p.receive(response(2, session)).unwrap();
    assert!(p
        .receive(response(4, json!({})))
        .err()
        .unwrap()
        .contains("Allow All"));
    let mut p = Protocol::new(config("github-copilot"));
    p.remote_id = "copilot-session".into();
    p.acp_config = copilot_session();
    let mut cfg = config("github-copilot");
    cfg.model = "unadvertised-model".into();
    p.config = cfg;
    assert!(p
        .receive(response(8, json!({})))
        .err()
        .unwrap()
        .contains("does not advertise the selected model"));
}
#[test]
fn copilot_authentication_errors_name_its_login_command() {
    let mut p = Protocol::new(config("github-copilot"));
    let error = p
        .receive(
            json!({"jsonrpc":"2.0","id":2,"error":{"code":-32000,"message":"Unauthorized"}}),
        )
        .err()
        .unwrap();
    assert!(error.contains("copilot login"));
}
#[test]
fn copilot_launch_uses_direct_stdio_acp_arguments() {
    let mut command = Command::new("copilot");
    configure(&mut command, &config("github-copilot"));
    assert_eq!(
        command.as_std().get_args().collect::<Vec<_>>(),
        [
            std::ffi::OsStr::new("--no-auto-update"),
            std::ffi::OsStr::new("--acp"),
            std::ffi::OsStr::new("--stdio"),
        ]
    );
}
#[test]
fn startup_status_identifies_each_acknowledged_acp_stage() {
    let status = |step: &Step| step.events.iter().filter(|event| event.kind == "status").map(|event| event.text.as_str()).collect::<Vec<_>>().join(", ");
    for (resume, expected) in [(None, "Opening session"), (Some("saved".into()), "Restoring session")] {
        let mut cfg = config("antigravity");
        cfg.model = "vendor/b".into();
        cfg.reasoning_effort = Some("high".into());
        cfg.resume_id = resume;
        let mut p = Protocol::new(cfg);
        assert_eq!(status(&p.receive(capabilities()).unwrap()), expected);
        let metadata = json!({"sessionId":"remote","configOptions":[
            {"id":"mode","category":"mode","type":"select","options":[{"value":"default"}]},
            {"id":"model","category":"model","type":"select","options":[{"value":"vendor/b"}]},
            {"id":"effort","category":"thought_level","type":"select","options":[{"value":"high"}]}
        ]});
        assert_eq!(status(&p.receive(response(2, metadata)).unwrap()), "Applying task mode");
        assert_eq!(status(&p.receive(response(4, json!({}))).unwrap()), "Applying model settings");
        assert_eq!(status(&p.receive(response(5, json!({}))).unwrap()), "Applying reasoning settings");
        let prompt = p.receive(response(6, json!({}))).unwrap();
        assert_eq!(status(&prompt), "Waiting for response");
        assert_eq!(prompt.write[0]["method"], "session/prompt");
        assert!(p.receive(response(3, json!({}))).unwrap().done);
    }
}
#[test]
fn opencode_waits_for_mode_model_and_dynamic_effort_before_prompt() {
    let mut cfg = config("opencode");
    cfg.model = "vendor/b".into();
    cfg.reasoning_effort = Some("high".into());
    let mut p = Protocol::new(cfg);
    assert_eq!(p.initial()["params"]["protocolVersion"], 1);
    assert_eq!(
        p.receive(capabilities()).unwrap().write[0]["method"],
        "session/new"
    );
    let step = p.receive(response(2, metadata())).unwrap();
    assert_eq!(step.write[0]["params"]["configId"], "mode");
    assert_eq!(step.write[0]["params"]["value"], "build");
    let step = p.receive(response(4, json!({}))).unwrap();
    assert_eq!(step.write[0]["params"]["configId"], "model");
    assert_eq!(step.write[0]["params"]["value"], "vendor/b");
    let step=p.receive(response(5,json!({"configOptions":[{"id":"variant","category":"thought_level","type":"select","currentValue":"low","options":[{"value":"low"},{"value":"high"}]}]}))).unwrap();
    assert_eq!(step.write[0]["params"]["configId"], "variant");
    assert_eq!(step.write[0]["params"]["value"], "high");
    assert_eq!(p.phase, 0);
    assert_eq!(
        p.receive(response(6, json!({}))).unwrap().write[0]["method"],
        "session/prompt"
    );
    assert_eq!(p.phase, 1);
}
/// Frames recorded from `opencode acp` 2.2.5: `effort` appears only once a model
/// with variants is selected, and its reply still says `default` right after a
/// change (session.list then shows the variant applied).
#[test]
fn opencode_v2_recorded_config_options_apply_the_effort() {
    let model = |current: &str| json!({"id":"model","name":"Model","category":"model","type":"select","currentValue":current,"options":[{"value":"opencode/big-pickle","name":"opencode/Big Pickle"},{"value":"opencode/deepseek-v4.1-flash-free","name":"opencode/DeepSeek V4.1 Flash Free"}]});
    let mode = json!({"id":"mode","name":"Session Mode","category":"mode","type":"select","currentValue":"build","options":[{"value":"build","name":"build"},{"value":"plan","name":"plan"}]});
    let effort = json!({"id":"effort","name":"Effort","description":"Available effort levels for this model","category":"thought_level","type":"select","currentValue":"default","options":[{"value":"low","name":"Low"},{"value":"high","name":"High"},{"value":"max","name":"Max"},{"value":"default","name":"Default"}]});
    let mut cfg = config("opencode");
    cfg.model = "opencode/deepseek-v4.1-flash-free".into();
    cfg.reasoning_effort = Some("max".into());
    let mut p = Protocol::new(cfg);
    p.initial();
    p.receive(capabilities()).unwrap();
    let session = json!({"sessionId":"ses_e65e2baf1ffefwvoiHNuedS9dv","configOptions":[model("opencode/big-pickle"),mode.clone()]});
    assert_eq!(p.receive(response(2, session)).unwrap().write[0]["params"]["configId"], "mode");
    let selected = p.receive(response(4, json!({"configOptions":[model("opencode/big-pickle"),mode.clone()]}))).unwrap();
    assert_eq!(selected.write[0]["params"]["configId"], "model");
    let chosen = p.receive(response(5, json!({"configOptions":[model("opencode/deepseek-v4.1-flash-free"),effort.clone(),mode.clone()]}))).unwrap();
    assert_eq!(chosen.write[0]["params"]["configId"], "effort");
    assert_eq!(chosen.write[0]["params"]["value"], "max");
    let prompt = p.receive(response(6, json!({"configOptions":[model("opencode/deepseek-v4.1-flash-free"),effort,mode]}))).unwrap();
    assert_eq!(prompt.write[0]["method"], "session/prompt");
}

#[test]
fn vibe_thinking_is_discovered_for_the_current_model_and_default() {
    let metadata = json!({"configOptions":[
        {"id":"model","category":"model","type":"select","currentValue":"glm",
         "options":[{"value":"glm","name":"GLM"},{"value":"mistral","name":"Mistral"}]},
        {"id":"thinking","category":"thinking","type":"select","currentValue":"high",
         "options":[{"value":"low","name":"Low"},{"value":"high","name":"High"},{"value":"max","name":"Max"}]}
    ]});
    let models = parse_models_for("vibe", &metadata);
    for id in ["default", "glm"] {
        let model = models.iter().find(|model| model.id == id).unwrap();
        assert_eq!(model.reasoning_efforts.iter().map(|effort| effort.id.as_str()).collect::<Vec<_>>(), ["low", "high", "max"]);
        assert_eq!(model.default_reasoning_effort.as_deref(), Some("high"));
    }
    assert!(models.iter().find(|model| model.id == "mistral").unwrap().reasoning_efforts.is_empty());
    assert!(parse_models_for("kilo", &metadata).iter().all(|model| model.reasoning_efforts.is_empty()));
}

#[test]
fn vibe_applies_the_selected_models_advertised_thinking_before_prompting() {
    let mut cfg = config("vibe");
    cfg.model = "mistral".into();
    cfg.reasoning_effort = Some("medium".into());
    let mut p = Protocol::new(cfg);
    p.receive(capabilities()).unwrap();
    let session = json!({"sessionId":"remote","configOptions":[
        {"id":"mode","category":"mode","type":"select","currentValue":"ask","options":[{"value":"ask"}]},
        {"id":"model","category":"model","type":"select","currentValue":"glm","options":[{"value":"glm"},{"value":"mistral"}]},
        {"id":"thinking","category":"thinking","type":"select","currentValue":"high","options":[{"value":"low"},{"value":"high"},{"value":"max"}]}
    ]});
    assert_eq!(p.receive(response(2, session)).unwrap().write[0]["params"]["configId"], "mode");
    assert_eq!(p.receive(response(4, json!({}))).unwrap().write[0]["params"]["value"], "mistral");
    let settings = json!({"configOptions":[
        {"id":"thinking","category":"thinking","type":"select","currentValue":"high","options":[{"value":"low"},{"value":"medium"},{"value":"high"}]}
    ]});
    let thinking = p.receive(response(5, settings)).unwrap();
    assert_eq!(thinking.write[0]["params"]["configId"], "thinking");
    assert_eq!(thinking.write[0]["params"]["value"], "medium");
    assert_eq!(p.receive(response(6, json!({}))).unwrap().write[0]["method"], "session/prompt");
}

#[test]
fn opencode_selects_later_models_from_large_flat_and_grouped_catalogs() {
    for grouped in [false, true] {
        for effort in [None, Some("max")] {
            let mut cfg = config("opencode");
            cfg.model = "deepseek/deepseek-flash".into();
            cfg.reasoning_effort = effort.map(str::to_owned);
            let mut options: Vec<Value> = (0..2023)
                .map(|index| json!({"value":format!("vendor/model-{index}"),"name":format!("Model {index}")}))
                .collect();
            options[1996] = json!({"value":cfg.model,"name":"DeepSeek Flash"});
            let mut session = metadata();
            session["configOptions"][0]["options"] = if grouped {
                json!([{"group":"provider","name":"Provider","options":options}])
            } else {
                json!(options)
            };
            assert!(parse_models(&session).iter().any(|model| model.id == cfg.model));
            assert!(choice_request("remote", 5, &session["configOptions"][0], "vendor/missing").is_err());
            let mut p = Protocol::new(cfg);
            p.receive(capabilities()).unwrap();
            let mode = p.receive(response(2, session)).unwrap();
            assert_eq!(mode.write[0]["params"]["value"], "build");
            let model = p.receive(response(4, json!({}))).unwrap();
            assert_eq!(model.write[0]["method"], "session/set_config_option");
            assert_eq!(model.write[0]["params"]["value"], "deepseek/deepseek-flash");
            let configured = p.receive(response(5, json!({"configOptions":[{
                "id":"effort","category":"thought_level","type":"select",
                "currentValue":"default","options":[{"value":"default"},{"value":"max"}]
            }]}))).unwrap();
            let prompt = if effort.is_some() {
                assert_eq!(configured.write[0]["params"]["configId"], "effort");
                assert_eq!(configured.write[0]["params"]["value"], "max");
                p.receive(response(6, json!({}))).unwrap()
            } else {
                configured
            };
            assert_eq!(prompt.write[0]["method"], "session/prompt");
        }
    }
}
#[test]
fn acp_catalog_limit_bounds_the_flattened_total() {
    let per_group = 20;
    let groups: Vec<Value> = (0..1000)
        .map(|group| json!({"group":format!("group-{group}"),"options":(0..per_group)
            .map(|index| json!({"value":format!("vendor/model-{}",group*per_group+index)}))
            .collect::<Vec<_>>()}))
        .collect();
    let option = json!({"id":"model","options":groups});
    let selected = choices(&option);
    assert_eq!(selected.len(), MODEL_CATALOG_LIMIT);
    let last = format!("vendor/model-{}", MODEL_CATALOG_LIMIT - 1);
    assert_eq!(selected.last().unwrap()["value"], last);
    assert!(choice_request("remote", 5, &option, &last).is_ok());
    assert!(choice_request("remote", 5, &option, "vendor/model-10000").is_err());
}
/// Issue #209: a value the harness does not offer fails with an error that names
/// what was rejected and what is actually available, instead of the generic
/// "selected setting" line that names nothing.
#[test]
fn choice_request_names_the_rejected_setting_value_and_offered_choices() {
    let option = &metadata()["configOptions"][0];
    let error = choice_request("remote", 5, option, "vendor/missing")
        .err()
        .unwrap();
    assert!(
        error.contains("does not advertise the selected model \"vendor/missing\""),
        "{error}"
    );
    assert!(error.contains("It offers:"), "{error}");
    assert!(error.contains("vendor/a"), "{error}");
    assert!(error.contains("vendor/b"), "{error}");
    assert!(!error.contains("…"), "{error}");
    assert!(
        error.contains("Refresh its models or choose the harness default."),
        "{error}"
    );
}
#[test]
fn choice_request_caps_the_offered_list_at_twelve_values() {
    let options: Vec<Value> = (0..20)
        .map(|index| json!({"value": format!("vendor/model-{index:02}")}))
        .collect();
    let option = json!({"id":"model","category":"model","type":"select","options":options});
    let error = choice_request("remote", 5, &option, "vendor/missing")
        .err()
        .unwrap();
    for listed in 0..12 {
        assert!(
            error.contains(&format!("vendor/model-{listed:02}")),
            "{error}"
        );
    }
    for cut in 12..20 {
        assert!(
            !error.contains(&format!("vendor/model-{cut:02}")),
            "{error}"
        );
    }
    assert!(error.contains("…"), "{error}");
    assert!(
        error.contains("Refresh its models or choose the harness default."),
        "{error}"
    );
}
/// The named setting falls back from a missing or empty option id to its category,
/// then to the word "setting".
#[test]
fn choice_request_names_the_category_then_setting_when_the_option_has_no_id() {
    for option in [
        json!({"id":"","category":"thought_level","type":"select","options":[{"value":"low"},{"value":"high"}]}),
        json!({"category":"thought_level","type":"select","options":[{"value":"low"},{"value":"high"}]}),
    ] {
        let error = choice_request("remote", 5, &option, "turbo").err().unwrap();
        assert!(
            error.contains("does not advertise the selected thought_level \"turbo\""),
            "{error}"
        );
        assert!(error.contains("low"), "{error}");
    }
    let anonymous = json!({"type":"select","options":[{"value":"low"},{"value":"high"}]});
    let error = choice_request("remote", 5, &anonymous, "turbo")
        .err()
        .unwrap();
    assert!(
        error.contains("does not advertise the selected setting \"turbo\""),
        "{error}"
    );
    assert!(error.contains("high"), "{error}");
}
#[test]
fn legacy_acp_catalog_keeps_later_models() {
    let available: Vec<Value> = (0..2023)
        .map(|index| json!({"modelId":format!("vendor/model-{index}"),"name":format!("Model {index}")}))
        .collect();
    let models = parse_models(&json!({"models":{"availableModels":available}}));
    assert_eq!(models.len(), 2024);
    assert_eq!(models.last().unwrap().id, "vendor/model-2022");
}
#[tokio::test]
#[ignore = "Needs installed OpenCode; metadata only, never sends a prompt"]
async fn installed_opencode_negotiates_selected_model_without_prompt() {
    let mut cfg = config("opencode");
    cfg.model = std::env::var("PANDACODE_OPENCODE_SMOKE_MODEL")
        .expect("Set PANDACODE_OPENCODE_SMOKE_MODEL to an available provider/model ID");
    cfg.reasoning_effort = std::env::var("PANDACODE_OPENCODE_SMOKE_EFFORT").ok();
    cfg.cwd = std::env::temp_dir().join(format!("pandacode-acp-smoke-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&cfg.cwd).unwrap();
    let path = executable("opencode").expect("Install OpenCode first");
    let mut command = super::super::command(&path).unwrap();
    configure(&mut command, &cfg);
    let mut pipe = Pipe::spawn(command, &cfg.cwd, Duration::from_secs(30)).unwrap();
    let mut protocol = Protocol::new(cfg.clone());
    let result: Result<(), String> = async {
        pipe.send(&protocol.initial()).await.map_err(|_| "Could not initialize OpenCode")?;
        loop {
            let frame = pipe.read().await.map_err(|_| "Could not read OpenCode metadata")?;
            if frame.get("method").is_some() && frame.get("id").is_some() {
                pipe.send(&json!({"jsonrpc":"2.0","id":frame["id"],"error":{"code":-32601,"message":"Metadata smoke test does not execute requests"}}))
                    .await.map_err(|_| "Could not reject server request")?;
                continue;
            }
            for request in protocol.receive(frame)?.write {
                if request["method"] == "session/prompt" {
                    // Reaching this boundary proves settings were accepted.
                    // Never submit the prompt or spend model tokens.
                    return Ok(());
                }
                pipe.send(&request).await.map_err(|_| "Could not negotiate OpenCode settings")?;
            }
        }
    }.await;
    pipe.finish().await;
    let _ = std::fs::remove_dir(&cfg.cwd);
    result.unwrap();
}
// Shapes recorded from `grok agent stdio` 1.0.30/1.0.40 on 2026-09-21.
fn grok_capabilities() -> Value {
    json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,
        "agentCapabilities":{"loadSession":true,"promptCapabilities":{"image":false,"audio":false,"embeddedContext":true},"mcpCapabilities":{"http":true,"sse":true},"sessionCapabilities":{"list":{},"resume":{},"close":{}}},
        "authMethods":[{"id":"cached_token","name":"cached_token","description":"Cached token from ~/.grok/auth.json"},{"id":"grok.com","name":"Grok","description":"Sign in with Grok"}],
        "_meta":{"defaultAuthMethodId":"cached_token","agentVersion":"1.0.40","modelState":grok_model_state()}}})
}
fn grok_model_state() -> Value {
    json!({"currentModelId":"grok-4.7","availableModels":[
        {"modelId":"grok-4.7","name":"Grok 4.7","description":"SpaceXAI's latest frontier model","_meta":{"totalContextTokens":500000,"supportsReasoningEffort":true,"reasoningEffort":"high","reasoningEfforts":[
            {"id":"xhigh","value":"xhigh","label":"Extra High","description":"Maximum reasoning for the hardest tasks.","default":false},
            {"id":"high","value":"high","label":"High","description":"Thorough reasoning and quality. Recommended.","default":true},
            {"id":"medium","value":"medium","label":"Medium","description":"Strong quality with a faster turnaround.","default":false},
            {"id":"low","value":"low","label":"Low","description":"Fastest responses. Best for simple tasks.","default":false}]}},
        {"modelId":"grok-4.6","name":"Grok 4.6","description":"","_meta":{"totalContextTokens":256000,"supportsReasoningEffort":false}},
        {"modelId":"my-model","name":"GLM Coding Plan","description":"","_meta":{}}]})
}
fn grok_session() -> Value {
    json!({"sessionId":"01a0c6e4-07e8-7751-a18f-902b23e7446c","models":grok_model_state(),"configOptions":[
        {"id":"model","name":"Model","category":"model","type":"select","currentValue":"grok-4.7","options":[{"value":"grok-4.7","name":"Grok 4.7"},{"value":"grok-4.7-build-fast","name":"Grok 4.7 Fast"},{"value":"grok-4.6","name":"Grok 4.6"}]},
        {"id":"reasoning_effort","name":"Reasoning Effort","category":"thought_level","type":"select","currentValue":"high","options":[{"value":"xhigh","name":"Extra High"},{"value":"high","name":"High"},{"value":"medium","name":"Medium"},{"value":"low","name":"Low"}]}]})
}
fn grok_permission(kind: &str, read_only: bool) -> Value {
    json!({"jsonrpc":"2.0","id":0,"method":"session/request_permission","params":{"sessionId":"01a0c6e4-07e8-7751-a18f-902b23e7446c",
        "toolCall":{"toolCallId":"call-1","kind":kind,"title":"Write `hello.txt`","rawInput":{"file_path":"hello.txt"},"_meta":{"x.ai/tool":{"name":"write","read_only":read_only}}},
        "options":[{"optionId":"allow-edits-session","name":"Yes, allow all edits during this session","kind":"allow_always"},{"optionId":"allow-once","name":"Yes","kind":"allow_once"},{"optionId":"reject-once","name":"No, and tell Grok what to do differently","kind":"reject_once"}]}})
}
/// A Grok protocol past its handshake, plus the prompt text it sent.
fn grok_ready(mode: &str) -> (Protocol, String) {
    let mut cfg = config("grok");
    cfg.mode = mode.into();
    let mut p = Protocol::new(cfg);
    p.receive(grok_capabilities()).unwrap();
    p.receive(response(7, json!({"_meta":{"email":"you@example.com"}}))).unwrap();
    let step = p.receive(response(2, grok_session())).unwrap();
    assert_eq!(step.write[0]["method"], "session/prompt", "default model and effort go straight to the prompt");
    let text = step.write[0]["params"]["prompt"][0]["text"].as_str().unwrap().to_owned();
    (p, text)
}

#[test]
fn grok_authenticates_with_cached_credentials_then_sets_model_and_effort_before_prompting() {
    let mut cfg = config("grok");
    cfg.model = "grok-4.7-build-fast".into();
    cfg.reasoning_effort = Some("medium".into());
    let mut p = Protocol::new(cfg);
    assert_eq!(p.initial()["method"], "initialize");
    let step = p.receive(grok_capabilities()).unwrap();
    assert_eq!(step.write.len(), 1);
    assert_eq!(step.write[0]["id"], 7);
    assert_eq!(step.write[0]["method"], "authenticate");
    assert_eq!(step.write[0]["params"]["methodId"], "cached_token");
    let step = p.receive(response(7, json!({"_meta":{"subscription_tier":"X Premium"}}))).unwrap();
    assert_eq!(step.write[0]["method"], "session/new");
    assert_eq!(step.write[0]["params"]["cwd"], "/tmp");
    // No session mode exists for Grok, so the model is configured directly.
    let step = p.receive(response(2, grok_session())).unwrap();
    assert!(step.events.iter().any(|event| event.kind == "session"));
    assert_eq!(step.write[0]["method"], "session/set_config_option");
    assert_eq!(step.write[0]["params"]["configId"], "model");
    assert_eq!(step.write[0]["params"]["value"], "grok-4.7-build-fast");
    let step = p.receive(response(5, json!({}))).unwrap();
    assert_eq!(step.write[0]["params"]["configId"], "reasoning_effort");
    assert_eq!(step.write[0]["params"]["value"], "medium");
    let step = p.receive(response(6, json!({}))).unwrap();
    assert_eq!(step.write[0]["method"], "session/prompt");
    assert_eq!(step.write[0]["params"]["prompt"][0]["text"], "Explain this project");
    assert_eq!(p.phase, 1);
}

#[test]
fn grok_without_cached_credentials_or_with_a_failed_authenticate_asks_to_sign_in() {
    let mut p = Protocol::new(config("grok"));
    let mut capabilities = grok_capabilities();
    capabilities["result"]["authMethods"] = json!([{"id":"grok.com","name":"Grok"}]);
    capabilities["result"]["_meta"]["defaultAuthMethodId"] = Value::Null;
    assert_eq!(p.receive(capabilities).err().unwrap(), GROK_SIGN_IN);
    let mut p = Protocol::new(config("grok"));
    p.receive(grok_capabilities()).unwrap();
    let failed = json!({"jsonrpc":"2.0","id":7,"error":{"code":-32603,"message":"token expired"}});
    assert_eq!(p.receive(failed).err().unwrap(), GROK_SIGN_IN);
    // Images are refused up front because the agent does not advertise them.
    let mut p = Protocol::new(config("grok"));
    p.image_blocks.push(json!({"type":"image"}));
    assert!(p.receive(grok_capabilities()).err().unwrap().contains("does not accept images"));
}

#[test]
fn grok_plan_mode_prefixes_the_prompt_and_declines_state_changing_permissions() {
    let (mut p, text) = grok_ready("plan");
    assert!(text.starts_with(READ_ONLY_PLAN_PREFIX));
    assert!(text.ends_with("Explain this project"));
    let step = p.receive(grok_permission("edit", false)).unwrap();
    assert_eq!(step.write[0]["result"]["outcome"]["optionId"], "reject-once");
    assert!(step.events.iter().any(|event| event.kind == "status" && event.text.contains("Plan mode declined")));
    assert!(p.pending.is_empty(), "nothing waits on the user");
    let step = p.receive(grok_permission("read", true)).unwrap();
    assert_eq!(step.write[0]["result"]["outcome"]["optionId"], "allow-once");
    // Other modes keep the user in the loop for edits and leave the prompt alone.
    let (mut p, text) = grok_ready("ask");
    assert_eq!(text, "Explain this project");
    let step = p.receive(grok_permission("edit", false)).unwrap();
    assert!(step.write.is_empty());
    let approval = step.events.iter().find(|event| event.kind == "approval").unwrap();
    // Approving takes the one-time choice, never "allow all edits during this session".
    assert!(approval.data.as_ref().is_none_or(|data| data[crate::providers::LASTING_ONLY].is_null()));
    assert_eq!(p.approve(approval.request_id.as_ref().unwrap(), true).unwrap()["result"]["outcome"]["optionId"], "allow-once");
    let (mut p, text) = grok_ready("auto");
    assert!(!text.contains("Plan mode"));
    let step = p.receive(grok_permission("edit", false)).unwrap();
    assert_eq!(step.write[0]["result"]["outcome"]["optionId"], "allow-once");
}

#[test]
fn grok_reports_context_usage_from_frame_metadata_and_follows_model_switches() {
    let (mut p, _) = grok_ready("ask");
    p.phase = 1;
    let session = "01a0c6e4-07e8-7751-a18f-902b23e7446c";
    let chunk = |text: &str, total: u64| json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}},"_meta":{"totalTokens":total}});
    let step = p.receive(chunk("OK", 2281)).unwrap();
    let usage = step.events.iter().find(|event| event.kind == "usage").expect("usage");
    assert_eq!(usage.data.as_ref().unwrap()["usedTokens"], 2281);
    assert_eq!(usage.data.as_ref().unwrap()["contextWindow"], 500000);
    assert!(step.events.iter().any(|event| event.kind == "text" && event.text == "OK"));
    // The same total again is not re-announced.
    assert!(!p.receive(chunk(" then", 2281)).unwrap().events.iter().any(|event| event.kind == "usage"));
    p.receive(json!({"jsonrpc":"2.0","method":"_x.ai/session_notification","params":{"sessionId":session,"update":{"sessionUpdate":"model_changed","model_id":"grok-4.6","reasoning_effort":"high"}}})).unwrap();
    assert_eq!(p.active_model, "grok-4.6");
    let step = p.receive(chunk(".", 4000)).unwrap();
    assert_eq!(step.events.iter().find(|event| event.kind == "usage").unwrap().data.as_ref().unwrap()["contextWindow"], 256000);
    // Extension notifications for other sessions and unknown methods are ignored.
    assert!(p.receive(json!({"jsonrpc":"2.0","method":"_x.ai/queue/changed","params":{"sessionId":session,"entries":[]}})).unwrap().events.is_empty());
    let step = p.receive(json!({"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn","_meta":{"totalTokens":27703,"modelId":"grok-4.7"}}})).unwrap();
    assert!(step.done);
    assert_eq!(step.events.iter().find(|event| event.kind == "usage").unwrap().data.as_ref().unwrap()["usedTokens"], 27703);
}

#[test]
fn grok_thoughts_surface_as_one_reasoning_status_per_stretch() {
    let (mut p, _) = grok_ready("ask");
    p.phase = 1;
    let session = "01a0c6e4-07e8-7751-a18f-902b23e7446c";
    let thought = json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"The user"}}}});
    let statuses = |step: &Step| step.events.iter().filter(|event| event.kind == "status" && event.text == "Reasoning").count();
    assert_eq!(statuses(&p.receive(thought.clone()).unwrap()), 1);
    assert_eq!(statuses(&p.receive(thought.clone()).unwrap()), 0);
    p.receive(json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"OK"}}}})).unwrap();
    assert_eq!(statuses(&p.receive(thought).unwrap()), 1);
}

#[test]
fn grok_launch_flags_follow_the_approval_mode_and_selection() {
    let args = |mode: &str, model: &str, effort: Option<&str>| {
        let mut cfg = config("grok");
        cfg.mode = mode.into();
        cfg.model = model.into();
        cfg.reasoning_effort = effort.map(str::to_owned);
        let mut command = Command::new("grok");
        configure(&mut command, &cfg);
        command.as_std().get_args().map(|arg| arg.to_string_lossy().into_owned()).collect::<Vec<_>>()
    };
    assert_eq!(args("ask", "default", None), ["--no-auto-update", "--permission-mode", "default", "agent", "stdio"]);
    assert_eq!(args("plan", "default", None), ["--no-auto-update", "--permission-mode", "default", "agent", "stdio"]);
    assert_eq!(args("auto", "grok-4.7", Some("low")), ["--no-auto-update", "--permission-mode", "acceptEdits", "agent", "--model", "grok-4.7", "--reasoning-effort", "low", "stdio"]);
    assert_eq!(args("full", "default", None), ["--no-auto-update", "--permission-mode", "bypassPermissions", "agent", "--always-approve", "stdio"]);
}

#[test]
fn grok_models_come_from_the_initialize_model_state_with_context_and_efforts() {
    let models = parse_grok_models(&grok_model_state());
    assert_eq!(models.iter().map(|model| model.id.as_str()).collect::<Vec<_>>(), ["default", "grok-4.7", "grok-4.6", "my-model"]);
    let flagship = &models[1];
    assert_eq!(flagship.name, "Grok 4.7");
    assert_eq!(flagship.context_window, Some(500000));
    assert_eq!(flagship.reasoning_efforts.iter().map(|effort| effort.id.as_str()).collect::<Vec<_>>(), ["low", "medium", "high", "xhigh"]);
    assert_eq!(flagship.reasoning_efforts[3].name, "Extra High");
    assert_eq!(flagship.default_reasoning_effort.as_deref(), Some("high"));
    assert_eq!(models[2].context_window, Some(256000));
    assert!(models[2].reasoning_efforts.is_empty());
    assert_eq!(models[3].context_window, None);
    assert_eq!(parse_grok_models(&json!({})).len(), 1, "no state means only the default choice");
}

#[tokio::test]
#[ignore = "Needs installed and signed-in Grok Build; metadata only, never sends a prompt"]
async fn installed_grok_negotiates_settings_without_prompt() {
    let path = executable("grok").expect("Install Grok Build first");
    let models = grok_models(&path).await.unwrap();
    assert!(models.len() > 1, "{models:?}");
    let chosen = models.iter().find(|model| model.id != "default" && !model.reasoning_efforts.is_empty()).expect("a model with efforts");
    let mut cfg = config("grok");
    cfg.model = chosen.id.clone();
    cfg.reasoning_effort = Some(chosen.reasoning_efforts.last().unwrap().id.clone());
    cfg.cwd = std::env::temp_dir().join(format!("pandacode-grok-smoke-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&cfg.cwd).unwrap();
    let mut command = super::super::command(&path).unwrap();
    configure(&mut command, &cfg);
    let mut pipe = Pipe::spawn(command, &cfg.cwd, Duration::from_secs(30)).unwrap();
    let mut protocol = Protocol::new(cfg.clone());
    let result: Result<(), String> = async {
        pipe.send(&protocol.initial()).await.map_err(|_| "Could not initialize Grok")?;
        loop {
            let frame = pipe.read().await.map_err(|_| "Could not read Grok metadata")?;
            if frame.get("method").is_some() && frame.get("id").is_some() {
                pipe.send(&json!({"jsonrpc":"2.0","id":frame["id"],"error":{"code":-32601,"message":"Metadata smoke test does not execute requests"}}))
                    .await.map_err(|_| "Could not reject server request")?;
                continue;
            }
            for request in protocol.receive(frame)?.write {
                if request["method"] == "session/prompt" {
                    return Ok(());
                }
                pipe.send(&request).await.map_err(|_| "Could not negotiate Grok settings")?;
            }
        }
    }.await;
    pipe.finish().await;
    let _ = std::fs::remove_dir(&cfg.cwd);
    result.unwrap();
}

#[test]
fn resume_uses_capabilities_without_silently_starting_fresh() {
    for provider in ["opencode", "antigravity"] {
        let mut cfg = config(provider);
        cfg.resume_id = Some("existing".into());
        let mut p = Protocol::new(cfg.clone());
        let request = p.receive(capabilities()).unwrap().write.remove(0);
        assert_eq!(request["method"], "session/load");
        assert_eq!(request["params"]["sessionId"], "existing");
        let mut supported = capabilities();
        supported["result"]["agentCapabilities"]["sessionCapabilities"] = json!({"resume":{}});
        let mut p = Protocol::new(cfg.clone());
        assert_eq!(
            p.receive(supported).unwrap().write[0]["method"],
            "session/resume"
        );
        let mut unsupported = capabilities();
        unsupported["result"]["agentCapabilities"]["loadSession"] = json!(false);
        assert!(Protocol::new(cfg)
            .receive(unsupported)
            .err()
            .unwrap()
            .contains("resume"));
    }
}
#[test]
fn colab_mcp_rides_beside_the_bridge_on_new_load_and_resume() {
    let colab = super::mcp_host::acp_mcp_servers(&[super::mcp_host::Stdio::new(
        super::mcp_host::COLAB_MCP,
        "/bin/uvx".into(),
        vec!["colab-mcp".into()],
    )]);
    assert_eq!(colab, vec![json!({"name":"colab-mcp","command":"/bin/uvx","args":["colab-mcp"],"env":[]})]);
    let bridge = json!({"type":"http","name":"pandacode_architect","url":"http://127.0.0.1:1/mcp","headers":[]});
    for (provider, saved, resume, method) in [
        ("antigravity", false, false, "session/new"),
        ("opencode", true, false, "session/load"),
        ("kilo", true, true, "session/resume"),
        ("hermes", false, false, "session/new"),
    ] {
        let mut cfg = config(provider);
        cfg.resume_id = saved.then(|| "saved".into());
        let mut p = Protocol::new(cfg);
        p.mcp_server = Some(bridge.clone());
        p.extra_mcp_servers = colab.clone();
        let mut cap = capabilities();
        if resume {
            cap["result"]["agentCapabilities"]["sessionCapabilities"] = json!({"resume":{}});
        }
        let step = p.receive(cap).unwrap();
        let session = &step.write[0];
        assert_eq!(session["method"], method, "{provider}");
        assert_eq!(session["params"]["mcpServers"], json!([bridge, colab[0]]), "{provider}");
    }
    // Without HTTP MCP the optional bridge drops out but stdio Colab still goes.
    let mut p = Protocol::new(config("antigravity"));
    p.mcp_server = Some(bridge.clone());
    p.mcp_required = false;
    p.extra_mcp_servers = colab.clone();
    let mut cap = capabilities();
    cap["result"]["agentCapabilities"]["mcpCapabilities"] = json!({});
    let step = p.receive(cap).unwrap();
    assert_eq!(step.write[0]["params"]["mcpServers"], json!(colab));
    // Off by default: the session carries exactly what it did before.
    let mut p = Protocol::new(config("antigravity"));
    p.mcp_server = Some(bridge.clone());
    assert!(p.extra_mcp_servers.is_empty());
    let step = p.receive(capabilities()).unwrap();
    assert_eq!(step.write[0]["params"]["mcpServers"], json!([bridge]));
}

#[test]
fn unsupported_images_mcp_or_effort_fail_before_any_prompt() {
    let mut p = Protocol::new(config("antigravity"));
    p.image_blocks.push(json!({"type":"image"}));
    let mut cap = capabilities();
    cap["result"]["agentCapabilities"]["promptCapabilities"]["image"] = json!(false);
    assert!(p.receive(cap).err().unwrap().contains("image"));
    let mut p = Protocol::new(config("antigravity"));
    p.mcp_server = Some(json!({}));
    let mut cap = capabilities();
    cap["result"]["agentCapabilities"]["mcpCapabilities"]["http"] = json!(false);
    assert!(p.receive(cap).err().unwrap().contains("MCP"));
    let mut p = Protocol::new(config("antigravity"));
    p.mcp_server = Some(json!({}));
    p.mcp_required = false;
    let mut cap = capabilities();
    cap["result"]["agentCapabilities"]["mcpCapabilities"]["http"] = json!(false);
    let step = p.receive(cap).unwrap();
    assert_eq!(step.write[0]["method"], "session/new");
    assert_eq!(step.write[0]["params"]["mcpServers"], json!([]));
    let mut cfg = config("opencode");
    cfg.reasoning_effort = Some("ultra".into());
    let mut p = Protocol::new(cfg);
    p.acp_config = metadata();
    p.remote_id = "remote".into();
    assert!(p.receive(response(4, json!({}))).is_err());
}

#[test]
fn vibe_http_mcp_is_accepted_when_capability_advertisement_is_missing() {
    let bridge = json!({
        "type": "http",
        "name": "pandacode_architect",
        "url": "http://127.0.0.1:1/mcp",
        "headers": [{"name": "Authorization", "value": "Bearer test"}]
    });
    let mut p = Protocol::new(config("vibe"));
    p.mcp_server = Some(bridge.clone());
    let step = p
        .receive(json!({
            "id": 1,
            "result": {
                "protocolVersion": 1,
                "agentCapabilities": {
                    "loadSession": true,
                    "promptCapabilities": {"image": true}
                },
                "agentInfo": {
                    "name": "@mistralai/mistral-vibe",
                    "title": "Mistral Vibe",
                    "version": "3.1.5"
                }
            }
        }))
        .unwrap();
    assert_eq!(step.write[0]["method"], "session/new");
    assert_eq!(step.write[0]["params"]["mcpServers"], json!([bridge]));

    let mut explicit_unsupported = Protocol::new(config("vibe"));
    explicit_unsupported.mcp_server = Some(json!({"type":"http","name":"pandacode_architect"}));
    let error = explicit_unsupported
        .receive(json!({
            "id": 1,
            "result": {
                "protocolVersion": 1,
                "agentCapabilities": {"mcpCapabilities": {"http": false}},
                "agentInfo": {"name": "@mistralai/mistral-vibe", "version": "3.1.5"}
            }
        }))
        .err()
        .unwrap();
    assert!(error.contains("HTTP MCP"));
}

#[test]
fn a_generic_harness_without_the_selected_mode_runs_in_its_own_mode() {
    // A generic harness whose own modes lack a plan choice (#269) keeps the session
    // alive and PandaCode enforces the read-only plan rules instead.
    let mut cfg = config("hermes");
    cfg.mode = "plan".into();
    let mut p = Protocol::new(cfg);
    assert_eq!(p.initial()["method"], "initialize");
    p.receive(capabilities()).unwrap();
    let step = p.receive(response(2, json!({"sessionId":"remote","modes":{"currentModeId":"agent","availableModes":[{"id":"agent","name":"Agent"}]}}))).unwrap();
    assert_eq!(step.write[0]["method"], "session/prompt");
    assert!(step.write[0]["params"]["prompt"][0]["text"].as_str().unwrap().starts_with(READ_ONLY_PLAN_PREFIX));
    assert!(step.events.iter().any(|event| event.kind == "status" && event.text.contains("no Plan mode; it runs in its Agent mode")));
    let edit = json!({"jsonrpc":"2.0","id":"p1","method":"session/request_permission","params":{"sessionId":"remote","toolCall":{"title":"Edit src/main.rs","kind":"edit"},"options":[{"optionId":"allow","kind":"allow_once"},{"optionId":"reject","kind":"reject_once"}]}});
    let declined = p.receive(edit).unwrap();
    assert_eq!(declined.write[0]["result"]["outcome"]["optionId"], "reject");
    assert!(declined.events.iter().any(|event| event.kind == "status" && event.text.contains("Plan mode declined")));
    let read = json!({"jsonrpc":"2.0","id":"p2","method":"session/request_permission","params":{"sessionId":"remote","toolCall":{"title":"Read Cargo.toml","kind":"read"},"options":[{"optionId":"allow","kind":"allow_once"},{"optionId":"reject","kind":"reject_once"}]}});
    assert_eq!(p.receive(read).unwrap().write[0]["result"]["outcome"]["optionId"], "allow");
    // Reads without an allow option keep the ordinary approval path.
    let fetch = json!({"jsonrpc":"2.0","id":"p4","method":"session/request_permission","params":{"sessionId":"remote","toolCall":{"title":"Fetch docs","kind":"fetch"},"options":[{"optionId":"always","kind":"allow_always"},{"optionId":"reject","kind":"reject_once"}]}});
    let asked = p.receive(fetch).unwrap();
    assert!(asked.write.is_empty());
    assert!(asked.events.iter().any(|event| event.kind == "approval"));
    let write_only = json!({"jsonrpc":"2.0","id":"p3","method":"session/request_permission","params":{"sessionId":"remote","toolCall":{"title":"Run deploy","kind":"execute"},"options":[{"optionId":"allow","kind":"allow_once"}]}});
    assert_eq!(p.receive(write_only).unwrap().write[0]["result"]["outcome"]["outcome"], "cancelled");

    // Hermes reaches the same fallback when its mode option lacks a
    // counterpart; its own plan rules keep applying first.
    let mut cfg = config("hermes");
    cfg.mode = "plan".into();
    let mut p = Protocol::new(cfg);
    p.receive(capabilities()).unwrap();
    let step = p.receive(response(2, json!({"sessionId":"remote","configOptions":[{"id":"mode","category":"mode","type":"select","currentValue":"chat","options":[{"value":"chat","name":"Chat"}]}]}))).unwrap();
    assert_eq!(step.write[0]["method"], "session/prompt");
    assert!(step.write[0]["params"]["prompt"][0]["text"].as_str().unwrap().starts_with(READ_ONLY_PLAN_PREFIX));
    assert!(step.events.iter().any(|event| event.kind == "status" && event.text.contains("no Plan mode; it runs in its Chat mode")));
    let read = json!({"jsonrpc":"2.0","id":"p5","method":"session/request_permission","params":{"sessionId":"remote","toolCall":{"title":"Read Cargo.toml","kind":"read"},"options":[{"optionId":"allow","kind":"allow_once"},{"optionId":"reject","kind":"reject_once"}]}});
    assert_eq!(p.receive(read).unwrap().write[0]["result"]["outcome"]["optionId"], "allow");

    // Accept edits runs in the harness's own mode with a status note and no plan prefix.
    let mut cfg = config("hermes");
    cfg.mode = "auto".into();
    let mut p = Protocol::new(cfg);
    p.receive(capabilities()).unwrap();
    let step = p.receive(response(2, json!({"sessionId":"remote","modes":{"currentModeId":"agent","availableModes":[{"id":"agent","name":"Agent"}]}}))).unwrap();
    assert_eq!(step.write[0]["method"], "session/prompt");
    assert!(step.write[0]["params"]["prompt"][0]["text"].as_str().unwrap().starts_with("Explain this project"));
    assert!(step.events.iter().any(|event| event.kind == "status" && event.text.contains("Accept edits")));

    // The same fallback applies when the harness advertises its modes as a
    // mode option without a plan choice.
    let mut cfg = config("hermes");
    cfg.mode = "plan".into();
    let mut p = Protocol::new(cfg);
    p.receive(capabilities()).unwrap();
    let step = p.receive(response(2, json!({"sessionId":"remote","configOptions":[{"id":"mode","category":"mode","type":"select","currentValue":"agent","options":[{"value":"agent","name":"Agent"}]}]}))).unwrap();
    assert_eq!(step.write[0]["method"], "session/prompt");
    assert!(step.write[0]["params"]["prompt"][0]["text"].as_str().unwrap().starts_with(READ_ONLY_PLAN_PREFIX));
    assert!(step.events.iter().any(|event| event.kind == "status" && event.text.contains("no Plan mode; it runs in its Agent mode")));

    // A harness whose own mode approves more than the chosen one is never
    // a fallback: Plan and Standard refuse an edit or bypass mode, Accept
    // edits refuses a bypass mode, and Full access takes any.
    for (mode, current, fails) in [("plan", "autoEdit", true), ("default", "yolo", true), ("auto", "accept-edits", false), ("auto", "bypassPermissions", true), ("full", "yolo", false)] {
        let mut cfg = config("hermes");
        cfg.mode = mode.into();
        let mut p = Protocol::new(cfg);
        p.receive(capabilities()).unwrap();
        let result = p.receive(response(2, json!({"sessionId":"remote","modes":{"currentModeId":current,"availableModes":[{"id":current}]}})));
        assert_eq!(result.is_err(), fails, "{mode} in {current}");
        if fails { assert!(result.err().unwrap().contains("approves more than")); }
    }

    // With no mode information at all the run still fails rather than
    // guess what the harness would allow.
    let mut cfg = config("hermes");
    cfg.mode = "plan".into();
    assert!(Protocol::new(cfg)
        .receive(response(2, json!({"sessionId":"remote"})))
        .err()
        .unwrap()
        .contains("planning"));

    // Harnesses whose modes are their approval policy still fail rather
    // than widen access; Antigravity's message says what to do about it.
    for (provider, expected) in [
        ("opencode", "This harness does not advertise the selected task mode."),
        ("antigravity", "Antigravity did not offer this task's approval mode, so the task did not start; it would have run in agy's own default mode. Run `agy update` in a terminal outside PandaCode (or use its official installer), or select the agy CLI instead of the standalone ACP server, then retry."),
    ] {
        let mut cfg = config(provider);
        cfg.mode = "plan".into();
        let mut p = Protocol::new(cfg);
        p.receive(capabilities()).unwrap();
        assert_eq!(
            p.receive(response(2, json!({"sessionId":"remote","modes":{"availableModes":[{"id":"build"}]}})))
                .err()
                .unwrap(),
            expected,
            "{provider}"
        );
    }
}

#[test]
fn antigravity_mode_reach_and_bare_resumed_session_fail_closed() {
    assert_eq!(mode_reach("antigravity", "auto"), 3);
    assert_eq!(mode_reach("antigravity", "AUTO"), 3);
    assert_eq!(mode_reach("antigravity", "accept-edits"), 2);
    assert_eq!(mode_reach("hermes", "auto"), 2);

    // Bare resumed Antigravity session (missing configOptions and modes)
    // must fail closed in every approval mode rather than silently keep a
    // previously persisted `auto` mode.
    for mode in ["ask", "auto", "plan", "full"] {
        let mut cfg = config("antigravity");
        cfg.mode = mode.into();
        cfg.resume_id = Some("saved-sess".into());
        let mut p = Protocol::new(cfg);
        p.receive(capabilities()).unwrap();
        let err = p
            .receive(response(2, json!({"sessionId": "saved-sess"})))
            .err()
            .unwrap();
        assert!(
            err.contains("Antigravity did not offer this task's approval mode") && err.contains("agy update"),
            "mode={mode}: {err}"
        );
    }
}
fn permission() -> Value {
    json!({"jsonrpc":"2.0","id":"p1","method":"session/request_permission","params":{"sessionId":"remote","toolCall":{"title":"Run command","kind":"execute"},"options":[{"optionId":"yes","kind":"allow_once"},{"optionId":"no","kind":"reject_once"}]}})
}
#[test]
fn acp_approvals_wait_in_standard_and_auto_edit_modes_and_cancel_foreign_requests() {
    for provider in ["opencode", "antigravity"] {
        for mode in ["ask", "auto"] {
            let mut cfg = config(provider);
            cfg.mode = mode.into();
            let mut p = Protocol::new(cfg);
            p.remote_id = "remote".into();
            let step = p.receive(permission()).unwrap();
            assert!(step.write.is_empty());
            let request = step
                .events
                .iter()
                .find(|event| event.kind == "approval")
                .unwrap()
                .request_id
                .as_ref()
                .unwrap();
            assert_eq!(
                p.approve(request, false).unwrap()["result"]["outcome"]["optionId"],
                "no"
            );
            let mut foreign = permission();
            foreign["params"]["sessionId"] = json!("other");
            assert_eq!(
                p.receive(foreign).unwrap().write[0]["result"]["outcome"]["outcome"],
                "cancelled"
            );
        }
        let mut cfg = config(provider);
        cfg.mode = "full".into();
        let mut p = Protocol::new(cfg);
        p.remote_id = "remote".into();
        assert_eq!(
            p.receive(permission()).unwrap().write[0]["result"]["outcome"]["optionId"],
            "yes"
        );
    }
}
#[test]
fn full_acp_permissions_take_a_single_grant_but_never_guess_between_grants() {
    for provider in ["opencode", "antigravity"] {
        for (options, selected) in [
            (json!([{"optionId":"q0_opt_0","kind":"allow_once"},{"optionId":"no","kind":"reject_once"}]), false),
            (json!([{"optionId":"q12_opt_0","kind":"allow_once"},{"optionId":"q12_opt_1","kind":"allow_once"}]), false),
            // Two one-time allows read as a question, as before Full access answered itself.
            (json!([{"optionId":"one","kind":"allow_once"},{"optionId":"two","kind":"allow_once"}]), false),
            (json!([{"optionId":"one","kind":"allow_once"},{"optionId":"no","kind":"reject_once"}]), true),
        ] {
            let mut cfg = config(provider);
            cfg.mode = "full".into();
            let mut p = Protocol::new(cfg);
            p.remote_id = "remote".into();
            let mut request = permission();
            request["params"]["options"] = options;
            let step = p.receive(request).unwrap();
            if selected {
                assert_eq!(step.write[0]["result"]["outcome"]["outcome"], "selected");
                assert_eq!(step.write[0]["result"]["outcome"]["optionId"], "one");
                assert!(!step.events.iter().any(|event| event.kind == "approval"));
            } else {
                assert_eq!(step.write[0]["result"]["outcome"]["outcome"], "cancelled");
                assert!(step.events.iter().any(|event| event.kind == "status"));
            }
        }
    }
    for mode in ["ask", "auto", "plan"] {
        let inline = configuration(mode, None, &Default::default(), &Default::default());
        let unserved: Value = serde_json::from_str(&inline).unwrap();
        assert!(!unserved.to_string().contains("pandacode_explore"), "{mode}: no rule for a tool this run does not list");
        let (inline, _) = crate::skill_manager::opencode_tool_grants_with(
            &inline, None, &[crate::providers::EXPLORE_TOOL], &Default::default(),
        ).unwrap();
        let config: Value = serde_json::from_str(&inline).unwrap();
        assert_eq!(config["permission"]["pandacode_architect_pandacode_explore"], "allow", "{mode}");
        assert_eq!(config["agent"]["plan"]["permission"]["pandacode_architect_pandacode_explore"], "allow", "{mode}");
        assert_eq!(config["permission"].as_object().unwrap().keys().next().unwrap(), "*", "{mode}");
    }
    let full: Value = serde_json::from_str(&configuration("full", None, &Default::default(), &Default::default())).unwrap();
    assert_eq!(full["permission"]["*"], "allow");
    assert_eq!(full["agent"]["build"]["permission"]["*"], "allow");
    assert_eq!(full["agent"]["plan"]["permission"]["*"], "allow");
}

#[test]
fn opencode_configuration_preserves_exact_denies_and_mode_defaults() {
    let tool = "pandacode_architect_pandacode_explore";
    let alias = format!("{tool} *");
    let saved = format!(r#"{{
            // Keep the selected mode's policy for other actions.
            "permission": {{"{tool}": "deny", "read": "deny"}},
            "agent": {{
                "build": {{"permission": {{"{alias}": "deny"}}}},
                "plan": {{"permission": {{"{tool}": "deny"}}}}
            }},
        }}"#);
    for (mode, effect) in [("auto", "ask"), ("full", "allow"), ("plan", "deny")] {
        let value: Value = serde_json::from_str(&configuration(mode, Some(&saved), &Default::default(), &Default::default())).unwrap();
        assert!(value.get("permissions").is_none() && value.get("agents").is_none());
        assert_eq!(value["permission"]["*"], effect);
        assert_eq!(value["permission"][tool], "deny");
        assert_ne!(value["permission"]["read"], "deny");
        assert_eq!(value["agent"]["build"]["permission"][&alias], "deny");
        assert_eq!(value["agent"]["plan"]["permission"][tool], "deny");
    }
}

#[test]
fn opencode_native_mode_policy_overrides_saved_rules_in_both_schemas() {
    let tool = "pandacode_architect_pandacode_explore";
    let prior = json!({"permissions":[
        {"action":"edit","resource":"*","effect":"allow"},
        {"action":"shell","resource":"*","effect":"allow"},
        {"action":tool,"resource":"*","effect":"deny"}
    ]});
    let mut inline = prior.clone();
    inline["agents"] = json!({"plan": prior, "build": prior});
    let inline = inline.to_string();
    let disabled = std::collections::BTreeSet::from(["review".into()]);
    for (mode, default, edit) in [
        ("plan", "deny", "deny"),
        ("auto", "ask", "allow"),
        ("ask", "ask", "ask"),
        ("full", "allow", "allow"),
    ] {
        let output = configuration(mode, Some(&inline), &disabled, &Default::default());
        let config: Value = serde_json::from_str(&output).unwrap();
        for (legacy, native) in [
            (&config, &config),
            (&config["agent"]["plan"], &config["agents"]["plan"]),
            (&config["agent"]["build"], &config["agents"]["build"]),
        ] {
            let rules = native["permissions"].as_array().unwrap();
            assert_eq!(
                rules[0],
                json!({"action":"*","resource":"*","effect":default})
            );
            for (action, expected) in [
                ("edit", edit),
                ("shell", default),
                ("bash", default),
                (tool, "deny"),
            ] {
                let rule = rules
                    .iter()
                    .rfind(|rule| rule["action"] == action || rule["action"] == "*")
                    .unwrap();
                assert_eq!(rule["effect"], expected, "{mode}/{action}: {native}");
            }
            assert_eq!(legacy["permission"]["*"], default);
            assert_eq!(legacy["permission"]["skill"]["review"], "deny");
            assert!(rules
                .iter()
                .any(|rule| rule
                    == &json!({"action":"skill","resource":"review","effect":"deny"})));
        }
    }
}

#[test]
fn full_acp_permissions_keep_lasting_only_grants_interactive() {
    for provider in ["opencode", "antigravity"] {
        let mut cfg = config(provider);
        cfg.mode = "full".into();
        let mut p = Protocol::new(cfg);
        p.remote_id = "remote".into();
        let mut request = permission();
        request["params"]["options"] = json!([{"optionId":"always","kind":"allow_always"}]);
        let step = p.receive(request).unwrap();
        assert!(step.write.is_empty());
        assert!(step.events.iter().any(|event| event.kind == "approval"));
    }
}

#[test]
fn auto_edit_acp_permissions_do_not_select_between_multiple_grants() {
    for provider in ["opencode", "antigravity"] {
        let mut cfg = config(provider);
        cfg.mode = "auto".into();
        let mut p = Protocol::new(cfg);
        p.remote_id = "remote".into();
        let mut request = permission();
        request["params"]["toolCall"]["kind"] = json!("edit");
        request["params"]["options"] = json!([{"optionId":"one","kind":"allow_once"},{"optionId":"two","kind":"allow_once"}]);
        let step = p.receive(request).unwrap();
        assert_eq!(step.write[0]["result"]["outcome"]["outcome"], "cancelled");
        assert!(step.events.iter().any(|event| event.kind == "status"));
        assert!(!step.events.iter().any(|event| event.kind == "approval"));
    }
}

#[test]
fn acp_streaming_preserves_boundaries_tools_usage_and_isolation() {
    for provider in ["opencode", "antigravity"] {
        let mut p = Protocol::new(config(provider));
        p.remote_id = "remote".into();
        let chunk = json!({"method":"session/update","params":{"sessionId":"remote","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"hello"}}}});
        assert!(p.receive(chunk.clone()).unwrap().events.is_empty());
        p.phase = 1;
        let before = p.receive(chunk.clone()).unwrap();
        assert_eq!(before.events.last().unwrap().text, "hello");
        let tool = json!({"method":"session/update","params":{"sessionId":"remote","update":{"sessionUpdate":"tool_call","toolCallId":"one","title":"Read file","status":"in_progress","rawInput":{"path":"src/main.ts"}}}});
        assert!(p.receive(tool).unwrap().events.iter().any(|event| event
            .tool
            .as_ref()
            .is_some_and(|tool| tool.input.contains("main.ts"))));
        let after = p.receive(chunk.clone()).unwrap();
        assert_ne!(before.events[0].data, after.events[0].data);
        let mut foreign = chunk;
        foreign["params"]["sessionId"] = json!("other");
        assert!(p.receive(foreign).unwrap().events.is_empty());
        assert_eq!(p.cancel()["method"], "session/cancel");
        assert!(
            p.receive(response(3, json!({"stopReason":"end_turn"})))
                .unwrap()
                .done
        );
    }
}
#[test]
fn vibe_requires_the_selected_advertised_approval_policy() {
    let session = json!({
        "configOptions": [{
            "id": "mode", "category": "mode", "type": "select",
            "currentValue": "accept-edits",
            "options": [
                {"value": "ask", "name": "Ask"},
                {"value": "accept-edits", "name": "Accept Edits"},
                {"value": "auto-approve", "name": "Auto Approve"}
            ]
        }]
    });
    for (mode, expected) in [("ask", "ask"), ("auto", "accept-edits"), ("full", "auto-approve")] {
        let mut cfg = config("vibe");
        cfg.mode = mode.into();
        let mut p = Protocol::new(cfg);
        p.remote_id = "remote".into();
        p.acp_config = session.clone();
        let mut step = Step::default();
        p.acp_mode(&mut step).unwrap();
        assert_eq!(step.write[0]["method"], "session/set_config_option");
        assert_eq!(step.write[0]["params"]["value"], expected);
    }
    for mode in ["ask", "auto", "full", "plan"] {
        let mut cfg = config("vibe");
        cfg.mode = mode.into();
        let mut p = Protocol::new(cfg);
        p.remote_id = "remote".into();
        p.acp_config = json!({});
        assert!(p.acp_mode(&mut Step::default()).is_err(), "{mode}");
    }
    let mut p = Protocol::new(config("vibe"));
    p.acp_config = json!({
        "configOptions": [{
            "id": "mode", "category": "mode", "type": "select",
            "currentValue": "accept-edits",
            "options": [{"value": "accept-edits", "name": "Accept Edits"}]
        }]
    });
    assert!(p.acp_mode(&mut Step::default()).is_err());
    let mut cfg = config("vibe");
    cfg.mode = "plan".into();
    let mut p = Protocol::new(cfg);
    p.acp_config = session;
    assert!(p.acp_mode(&mut Step::default()).is_err());
}

#[test]
fn vibe_starts_without_arguments_and_disables_telemetry() {
    let mut command = Command::new("vibe-acp");
    configure(&mut command, &config("vibe"));
    assert!(command.as_std().get_args().next().is_none());
    assert!(command.as_std().get_envs().any(|(key, value)| {
        key == "VIBE_ENABLE_TELEMETRY" && value.is_some_and(|value| value == "false")
    }));
}

#[test]
fn commands_use_supported_binary_args_and_permissions_are_process_local() {
    let mut c = Command::new("opencode");
    let mut cfg = config("opencode");
    cfg.mode = "plan".into();
    c.env_remove("OPENCODE_CONFIG_CONTENT")
        .env_remove("OPENCODE_PERMISSION")
        .env_remove("OPENCODE_CONFIG")
        .env_remove("OPENCODE_CONFIG_DIR");
    super::super::configure_command(&mut c, &cfg);
    assert_eq!(
        c.as_std().get_args().collect::<Vec<_>>(),
        [std::ffi::OsStr::new("acp")]
    );
    let inline = c
        .as_std()
        .get_envs()
        .find(|(k, _)| *k == "OPENCODE_CONFIG_CONTENT")
        .unwrap()
        .1
        .unwrap();
    let value: Value = serde_json::from_str(inline.to_str().unwrap()).unwrap();
    assert_eq!(value["permission"]["*"], "deny");
    assert_eq!(value["permission"]["read"], "allow");
    for (tool, expected) in [("webfetch", "allow"), ("websearch", "allow"), ("list", "allow"), ("external_directory", "ask"), ("edit", "deny"), ("bash", "deny")] {
        let actual = value["permission"].get(tool).unwrap_or(&value["permission"]["*"]);
        assert_eq!(actual, expected, "{tool}");
    }
    assert_eq!(value["agent"]["plan"]["permission"]["*"], "deny");
    let mut c = Command::new("agy_acp_server.par");
    configure(&mut c, &config("antigravity"));
    assert!(!c.as_std().get_args().any(|arg| arg == "acp"));
    let mut c = Command::new("/usr/local/bin/agy");
    super::super::privacy::FORCE.with(|force| force.set(Some(true)));
    configure(&mut c, &config("antigravity"));
    let agy_args: Vec<_> = c.as_std().get_args().map(|a| a.to_string_lossy().into_owned()).collect();
    assert_eq!(&agy_args[..3], ["acp", "--process-per-session", "--disable-telemetry"]);
    assert!(!agy_args.iter().any(|arg| arg == "--dangerously-skip-permissions"));
    let mut full_cfg = config("antigravity");
    full_cfg.mode = "full".into();
    let mut c_full = Command::new("/usr/local/bin/agy");
    configure(&mut c_full, &full_cfg);
    assert!(c_full.as_std().get_args().any(|arg| arg == "--dangerously-skip-permissions"));
    super::super::privacy::FORCE.with(|force| force.set(None));
    let mut c_hermes = Command::new("hermes");
    configure(&mut c_hermes, &config("hermes"));
    assert!(c_hermes.as_std().get_args().any(|arg| arg == "acp"));
}

#[test]
fn hermes_storage_unavailable_reports_setup_and_model_guidance() {
    let mut p = Protocol::new(config("hermes"));
    assert_eq!(p.initial()["method"], "initialize");
    let step = p.receive(capabilities()).unwrap();
    assert_eq!(step.write[0]["method"], "session/new");
    let error = p.receive(json!({
        "jsonrpc": "2.0",
        "id": 2,
        "error": {
            "code": -32603,
            "message": "Internal error",
            "data": { "details": "storage_unavailable" }
        }
    })).err().unwrap();
    assert!(error.contains("Hermes Agent is not configured with a default model"));
    assert!(error.contains("hermes model"));
}

#[test]
fn hermes_provider_not_configured_reports_provider_guidance() {
    let mut p = Protocol::new(config("hermes"));
    assert_eq!(p.initial()["method"], "initialize");
    let step = p.receive(capabilities()).unwrap();
    assert_eq!(step.write[0]["method"], "session/new");
    let error = p.receive(json!({
        "jsonrpc": "2.0",
        "id": 3,
        "error": {
            "code": -32603,
            "message": "Internal error",
            "data": "admitted_turn_failed\nagent.auxiliary_unavailable.ProviderNotConfiguredError: No LLM provider configured."
        }
    })).err().unwrap();
    assert!(error.contains("Hermes Agent has no inference provider configured"));
    assert!(error.contains("model.provider"));
}

#[test]
fn hermes_full_access_sets_yolo_env_and_selects_dont_ask_mode() {
    let mut cfg = config("hermes");
    cfg.mode = "full".into();
    let mut c = Command::new("hermes");
    configure(&mut c, &cfg);
    assert_eq!(c.as_std().get_envs().find(|(k, _)| *k == "HERMES_YOLO_MODE").unwrap().1.unwrap(), "1");

    let mut p = Protocol::new(cfg);
    assert_eq!(p.initial()["method"], "initialize");
    p.receive(capabilities()).unwrap();
    let session = json!({
        "sessionId": "hermes-123",
        "modes": {
            "availableModes": [
                { "id": "default", "name": "Default" },
                { "id": "accept_edits", "name": "Accept Edits" },
                { "id": "dont_ask", "name": "Don't Ask" }
            ],
            "currentModeId": "default"
        }
    });
    let step = p.receive(response(2, session)).unwrap();
    assert_eq!(step.write[0]["method"], "session/set_mode");
    assert_eq!(step.write[0]["params"]["modeId"], "dont_ask");
}

#[test]
fn hermes_specific_errors_not_masked_by_code_32000() {
    let mut p = Protocol::new(config("hermes"));
    assert_eq!(p.initial()["method"], "initialize");
    let step = p.receive(capabilities()).unwrap();
    assert_eq!(step.write[0]["method"], "session/new");
    let error = p.receive(json!({
        "jsonrpc": "2.0",
        "id": 3,
        "error": {
            "code": -32000,
            "message": "Server error",
            "data": "agent.auxiliary_unavailable.ProviderNotConfiguredError: No LLM provider configured."
        }
    })).err().unwrap();
    assert!(error.contains("Hermes Agent has no inference provider configured"), "{error}");

    let mut p2 = Protocol::new(config("hermes"));
    p2.receive(capabilities()).unwrap();
    let error2 = p2.receive(json!({
        "jsonrpc": "2.0",
        "id": 3,
        "error": {
            "code": -32000,
            "message": "Key limit exceeded",
            "data": "Key limit exceeded (total limit)"
        }
    })).err().unwrap();
    assert!(error2.contains("API key quota or credit limit exceeded"), "{error2}");
}

#[test]
fn hermes_plan_mode_declines_state_changing_tools_and_allows_reads() {
    let mut cfg = config("hermes");
    cfg.mode = "plan".into();
    cfg.prompt = "Audit the codebase".into();
    let mut p = Protocol::new(cfg);
    p.remote_id = "hermes-session-plan".into();
    let mut prompt_step = Step::default();
    p.kimi_prompt(&mut prompt_step);
    let prompt_text = prompt_step.write[0]["params"]["prompt"][0]["text"].as_str().unwrap();
    assert!(prompt_text.starts_with(READ_ONLY_PLAN_PREFIX));

    let edit_req = json!({
        "jsonrpc": "2.0",
        "id": 10,
        "method": "session/request_permission",
        "params": {
            "sessionId": "hermes-session-plan",
            "toolCall": {
                "toolCallId": "call-1",
                "title": "Edit src/main.rs",
                "kind": "edit"
            },
            "options": [
                { "optionId": "allow", "kind": "allow_once" },
                { "optionId": "reject", "kind": "reject_once" }
            ]
        }
    });
    let edit_step = p.receive(edit_req).unwrap();
    assert_eq!(edit_step.write[0]["result"]["outcome"]["optionId"], "reject");
    assert!(edit_step.events.iter().any(|e| e.kind == "status" && e.text.contains("Plan mode declined")));

    let read_req = json!({
        "jsonrpc": "2.0",
        "id": 11,
        "method": "session/request_permission",
        "params": {
            "sessionId": "hermes-session-plan",
            "toolCall": {
                "toolCallId": "call-2",
                "title": "Read Cargo.toml",
                "kind": "read"
            },
            "options": [
                { "optionId": "allow", "kind": "allow_once" },
                { "optionId": "reject", "kind": "reject_once" }
            ]
        }
    });
    let read_step = p.receive(read_req).unwrap();
    assert_eq!(read_step.write[0]["result"]["outcome"]["optionId"], "allow");
}
#[test]
fn glm_explicit_model_remains_a_cli_override_and_default_is_real_glm() {
    for model in ["default", "glm-5.3-flash"] {
        let mut cfg = config("glm");
        cfg.model = model.into();
        let mut command = Command::new("claude");
        super::super::configure_command(&mut command, &cfg);
        let args = command
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().to_string())
            .collect::<Vec<_>>();
        let index = args.iter().position(|arg| arg == "--model").unwrap();
        assert_eq!(
            args[index + 1],
            if model == "default" { "glm-5.3" } else { model }
        );
    }
}

#[test]
fn grouped_acp_models_keep_labels_and_do_not_infer_effort_for_other_models() {
    let models = parse_models(
        &json!({"configOptions":[{"id":"model","category":"model","type":"select","currentValue":"a","options":[{"group":"vendor","options":[{"value":"a","name":"Actual A"},{"value":"b","name":"Actual B"}]}]},{"id":"effort","category":"thought_level","type":"select","currentValue":"high","options":[{"value":"high"}]}]}),
    );
    assert_eq!(models[1].name, "Actual A");
    assert_eq!(models[2].name, "Actual B");
    assert_eq!(models[1].reasoning_efforts.len(), 1);
    assert!(models[2].reasoning_efforts.is_empty());
}

fn acp_steer(p: &mut Protocol, id: &str, text: &str) -> (Step, Result<Value, String>) {
    let (tx, mut rx) = tokio::sync::oneshot::channel();
    let step = p.acp_steer(id.into(), text.into(), tx);
    (step, rx.try_recv().unwrap())
}

fn steer_statuses(step: &Step) -> Vec<(String, String, String)> {
    step.events.iter().filter(|event| event.kind == "steer").map(|event| {
        let data = event.data.as_ref().unwrap();
        (data["id"].as_str().unwrap().into(), data["status"].as_str().unwrap().into(), data["mode"].as_str().unwrap().into())
    }).collect()
}

// Recorded from grok 1.0.62 `agent stdio`: a turn end, trimmed to the fields read here.
fn grok_turn_end() -> Value {
    json!({"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn","_meta":{"sessionId":"01a16446-2e56-77e2-8bb5-ed2ce3a57f81","requestId":"59162bb0-f403-47e6-a050-70c29e8c39e9","promptId":"59162bb0-f403-47e6-a050-70c29e8c39e9","totalTokens":27887,"modelId":"grok-4.7","inputTokens":27849,"outputTokens":31}}})
}

#[test]
fn held_steers_go_out_as_the_next_prompt_and_keep_the_run_open() {
    let (mut p, _) = grok_ready("plan");
    let (step, reply) = acp_steer(&mut p, "s1", "  use the parser  ");
    assert!(step.write.is_empty(), "Grok cannot take input mid-turn");
    assert_eq!(reply.unwrap(), json!({"steered":true,"id":"s1","mode":"next-turn"}));
    assert_eq!(steer_statuses(&step), [("s1".into(), "pending".into(), "next-turn".into())]);
    acp_steer(&mut p, "s2", "and add tests").1.unwrap();

    let step = p.receive(grok_turn_end()).unwrap();
    assert!(!step.done, "the run waits for the steered turn");
    assert_eq!(step.write.len(), 1);
    let prompt = &step.write[0];
    assert_eq!(prompt["method"], "session/prompt");
    assert_eq!(prompt["id"], 3);
    assert_eq!(prompt["params"]["sessionId"], p.remote_id);
    let text = prompt["params"]["prompt"][0]["text"].as_str().unwrap();
    assert!(text.starts_with(READ_ONLY_PLAN_PREFIX) && text.ends_with("use the parser\n\nand add tests"), "{text}");
    let delivered: Vec<_> = steer_statuses(&step).into_iter().map(|(id, status, _)| (id, status)).collect();
    assert_eq!(delivered, [("s1".into(), "delivered".into()), ("s2".into(), "delivered".into())]);

    let step = p.receive(grok_turn_end()).unwrap();
    assert!(step.done && step.write.is_empty());
}

#[test]
fn steers_before_the_first_prompt_wait_and_cancelled_turns_fail_them() {
    let mut p = Protocol::new(config("kimi"));
    let (step, reply) = acp_steer(&mut p, "early", "hi");
    assert!(step.write.is_empty());
    assert_eq!(reply.unwrap()["mode"], "next-turn");
    p.remote_id = "main".into();
    p.phase = 1;
    // Recorded Kimi Code 0.26 cancel answer.
    let step = p.kimi_steered(json!({"jsonrpc":"2.0","id":3,"result":{"stopReason":"cancelled"}})).unwrap();
    assert!(step.done && step.write.is_empty());
    assert_eq!(steer_statuses(&step), [("early".into(), "failed".into(), "next-turn".into())]);

    let mut p = Protocol::new(config("kimi"));
    p.remote_id = "main".into();
    p.phase = 1;
    acp_steer(&mut p, "k", "next").1.unwrap();
    let step = p.kimi_steered(json!({"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}})).unwrap();
    assert!(!step.done);
    assert_eq!(step.write[0]["params"]["prompt"][0]["text"], "next");
    acp_steer(&mut p, "lost", "never sent").1.unwrap();
    assert_eq!(steer_statuses(&p.acp_steers_failed()), [("lost".into(), "failed".into(), "next-turn".into())]);
}

#[test]
fn steers_are_bounded_and_validated() {
    let mut p = Protocol::new(config("deepseek"));
    assert!(acp_steer(&mut p, "a", "   ").1.is_err());
    assert!(acp_steer(&mut p, "a", &"x".repeat(crate::MESSAGE_LIMIT + 1)).1.is_err());
    for n in 0..MAX_STEERS {
        acp_steer(&mut p, &n.to_string(), "ok").1.unwrap();
    }
    let (step, reply) = acp_steer(&mut p, "over", "ok");
    assert!(reply.is_err() && step.events.is_empty());
}

#[test]
fn opencode_steers_live_and_finishes_when_both_prompts_answer() {
    let mut p = Protocol::new(config("opencode"));
    p.remote_id = "ses_e9bb8a9f5ffeWeueZ0ePLK1srM".into();
    p.phase = 1;
    let (step, reply) = acp_steer(&mut p, "live", "The codeword is BANANA.");
    assert_eq!(reply.unwrap(), json!({"steered":true,"id":"live","mode":"live"}));
    assert_eq!(step.write[0]["method"], "session/prompt");
    assert_eq!(step.write[0]["params"]["prompt"][0]["text"], "The codeword is BANANA.");
    let request = step.write[0]["id"].as_u64().unwrap();
    assert!(STEER_IDS.contains(&request));
    let statuses: Vec<_> = steer_statuses(&step).into_iter().map(|(_, status, _)| status).collect();
    assert_eq!(statuses, ["pending", "delivered"]);
    // Recorded from OpenCode 1.19.0: both requests answer together at turn end.
    let usage = json!({"inputTokens":113,"outputTokens":4,"totalTokens":23054,"thoughtTokens":25,"cachedReadTokens":22912});
    let first = p.receive(json!({"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn","usage":usage,"_meta":{}}})).unwrap();
    assert!(!first.done, "the live steer is still open");
    let (step, reply) = acp_steer(&mut p, "late", "one more");
    assert!(step.write.is_empty(), "after the turn answered, a steer waits for the next turn");
    assert_eq!(reply.unwrap()["mode"], "next-turn");
    let second = p.receive(json!({"jsonrpc":"2.0","id":request,"result":{"stopReason":"end_turn","usage":usage,"_meta":{}}})).unwrap();
    assert!(!second.done);
    assert_eq!(second.write[0]["params"]["prompt"][0]["text"], "one more");
    assert!(p.receive(json!({"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn","_meta":{}}})).unwrap().done);

    // A refused live steer never fails the run; it goes with the next turn instead.
    let mut p = Protocol::new(config("opencode"));
    p.remote_id = "s".into();
    p.phase = 1;
    let request = acp_steer(&mut p, "busy", "retry me").0.write[0]["id"].clone();
    let step = p.receive(json!({"jsonrpc":"2.0","id":request,"error":{"code":-32603,"message":"busy"}})).unwrap();
    assert!(!step.done);
    let step = p.receive(json!({"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}})).unwrap();
    assert!(!step.done);
    assert_eq!(step.write[0]["params"]["prompt"][0]["text"], "retry me");
}

#[test]
fn opencode_allow_tools_discovers_builtin_and_project_v1_v2_agents() {
    let root = std::env::temp_dir().join(format!(
        "pandacode-acp-opencode-agents-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::write(
        root.join("opencode.json"),
        r#"{
                "agent": {"custom-v1": {"permission": {"edit": "deny"}}, "locked": {"permission": {"*": "deny"}}},
                "agents": {"custom-v2": {"permissions": [{"action": "edit", "resource": "*", "effect": "deny"}]}}
            }"#,
    )
    .unwrap();

    let mut command = Command::new("opencode");
    command.current_dir(&root);
    command.env("OPENCODE_CONFIG_CONTENT", "{}");
    allow_tools(&mut command, &["pandacode_explore"]);

    let inline = command
        .as_std()
        .get_envs()
        .find(|(k, _)| *k == "OPENCODE_CONFIG_CONTENT")
        .and_then(|(_, v)| v.and_then(|v| v.to_str()))
        .unwrap();
    let value: Value = serde_json::from_str(inline).unwrap();
    let tool = "pandacode_architect_pandacode_explore";
    let trailing = "pandacode_architect_pandacode_explore *";
    for agent in ["build", "plan", "general", "explore", "custom-v1", "custom-v2"] {
        let rules = value["agents"][agent]["permissions"].as_array().unwrap();
        for action in [tool, trailing] {
            assert!(
                rules.iter().any(|rule| rule["action"] == action && rule["effect"] == "allow"),
                "{agent}/{action}: {value}"
            );
        }
    }
    // An agent-wide `*` deny matches the served tool, so its grant is withheld.
    let mut locked = value["agents"]["locked"]["permissions"].as_array().into_iter().flatten();
    assert!(!locked.any(|rule| rule["effect"] == "allow"), "{value}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn opencode_allow_tools_keeps_opaque_inline_and_withholds_grants() {
    let opaque = r#"{"provider":{"work": broken"#;
    let tool = "pandacode_architect_pandacode_explore";
    let trailing = "pandacode_architect_pandacode_explore *";

    // Unparseable inline config may hide a deny: no OPENCODE_PERMISSION grant is created.
    let mut command = Command::new("opencode");
    command.env("OPENCODE_CONFIG_CONTENT", opaque);
    command.env_remove("OPENCODE_PERMISSION");
    allow_tools(&mut command, &["pandacode_explore"]);
    let inline = super::super::command_environment(&command, "OPENCODE_CONFIG_CONTENT").unwrap();
    assert_eq!(inline, opaque);
    assert!(super::super::command_environment(&command, "OPENCODE_PERMISSION").is_none());

    // An existing OPENCODE_PERMISSION keeps its rules and gains no tool grants.
    let mut command = Command::new("opencode");
    command.env("OPENCODE_CONFIG_CONTENT", opaque);
    command.env("OPENCODE_PERMISSION", r#"{"skill":{"review":"deny"}}"#);
    allow_tools(&mut command, &["pandacode_explore"]);
    let inline = super::super::command_environment(&command, "OPENCODE_CONFIG_CONTENT").unwrap();
    let perm = super::super::command_environment(&command, "OPENCODE_PERMISSION").unwrap();
    assert_eq!(inline, opaque);
    let perm_val: Value = serde_json::from_str(&perm).unwrap();
    assert_eq!(perm_val["skill"]["review"], "deny");
    assert!(perm_val.get(tool).is_none(), "{perm_val}");
    assert!(perm_val.get(trailing).is_none(), "{perm_val}");
}

#[test]
fn opencode_allow_tools_preserves_env_and_file_tokens_in_inline_config() {
    let root = std::env::temp_dir().join(format!(
        "pandacode-acp-opencode-tokens-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::write(
        root.join("opencode.jsonc"),
        r#"{
                "provider": {"work": {"options": {"timeout": {env:TIMEOUT}}}},
                "agents": {"custom-v2": {"permissions": [{"action": "edit", "resource": "*", "effect": "deny"}]}}
            }"#,
    )
    .unwrap();

    let tool = "pandacode_architect_pandacode_explore";
    let trailing = "pandacode_architect_pandacode_explore *";

    // 2.x inline config with `{env:...}` and `{file:...}` receives native 2.x grants inline
    // for all built-ins + discovered agents without falling back to OPENCODE_PERMISSION.
    let inline_v2 = r#"{"provider":{"work":{"options":{"timeout":{env:TIMEOUT},"cert":{file:./cert.pem}}}},"permissions":[{"action":"*","resource":"*","effect":"ask"}],"agents":{"build":{"permissions":[{"action":"*","resource":"*","effect":"deny"}]}}}"#;
    let mut command = Command::new("opencode");
    command.current_dir(&root);
    command.env("OPENCODE_CONFIG_CONTENT", inline_v2);
    command.env_remove("OPENCODE_PERMISSION");
    allow_tools(&mut command, &["pandacode_explore"]);
    let out = super::super::command_environment(&command, "OPENCODE_CONFIG_CONTENT").unwrap();
    assert!(
        super::super::command_environment(&command, "OPENCODE_PERMISSION").is_none(),
        "inline config parsed cleanly; no OPENCODE_PERMISSION fallback needed"
    );
    assert!(out.contains(r#""timeout":{env:TIMEOUT}"#), "{out}");
    assert!(out.contains(r#""cert":{file:./cert.pem}"#), "{out}");
    let normalized = out
        .replace("{env:TIMEOUT}", "\"ENV\"")
        .replace("{file:./cert.pem}", "\"FILE\"");
    let parsed: Value = serde_json::from_str(&normalized).unwrap();
    assert!(parsed.get("permission").is_none(), "{out}");
    assert!(parsed.get("agent").is_none(), "{out}");
    for agent in ["build", "plan", "general", "explore", "custom-v2"] {
        let rules = parsed["agents"][agent]["permissions"].as_array().unwrap();
        let last_two = &rules[rules.len() - 2..];
        assert_eq!(
            last_two,
            &[
                json!({"action": tool, "resource": "*", "effect": "allow"}),
                json!({"action": trailing, "resource": "*", "effect": "allow"}),
            ],
            "{agent}: {out}"
        );
    }

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn antigravity_soft_errors_fail_turn_and_emit_limited_only_for_quota_and_credits() {
    let chunk = |text: &str| {
        json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "ag-1",
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": text}
                }
            }
        })
    };

    // Credits exhausted -> emits `limited` event (resetsAt: null) and fails via `step.failure`.
    let mut p = Protocol::new(config("antigravity"));
    p.remote_id = "ag-1".into();
    p.phase = 1;
    p.receive(chunk("⚠ Your AI credits balance is too low to continue.")).unwrap();
    let step = p.receive(response(3, json!({"stopReason": "end_turn"}))).unwrap();
    assert!(!step.done);
    let limited = step.events.iter().find(|e| e.kind == "limited").expect("limited event");
    assert!(limited.data.as_ref().unwrap()["resetsAt"].is_null());
    assert!(step.failure.as_deref().unwrap().contains("AI credits balance"));

    // Individual quota reached -> emits `limited` event with parsed `resetsAt` and fails.
    let mut p = Protocol::new(config("antigravity"));
    p.remote_id = "ag-1".into();
    p.phase = 1;
    p.receive(chunk("⚠ Individual quota reached for Gemini 4 Neon. Resets in 2h 15m.")).unwrap();
    let step = p.receive(response(3, json!({"stopReason": "end_turn"}))).unwrap();
    let limited = step.events.iter().find(|e| e.kind == "limited").expect("limited event");
    assert!(limited.data.as_ref().unwrap()["resetsAt"].as_i64().is_some());
    assert!(step.failure.as_deref().unwrap().contains("Individual quota reached"));

    // Stream interrupted -> fails without emitting `limited`.
    let mut p = Protocol::new(config("antigravity"));
    p.remote_id = "ag-1".into();
    p.phase = 1;
    p.receive(chunk("⚠ The stream was interrupted.")).unwrap();
    let err = p.receive(response(3, json!({"stopReason": "end_turn"}))).err().unwrap();
    assert!(err.contains("stream was interrupted"));

    // Model produced invalid output -> fails without emitting `limited`.
    let mut p = Protocol::new(config("antigravity"));
    p.remote_id = "ag-1".into();
    p.phase = 1;
    p.receive(chunk("⚠ Model produced invalid output.")).unwrap();
    let err = p.receive(response(3, json!({"stopReason": "end_turn"}))).err().unwrap();
    assert!(err.contains("invalid output"));

    // Trailing fatal `⚠` after partial prose -> detected.
    let mut p = Protocol::new(config("antigravity"));
    p.remote_id = "ag-1".into();
    p.phase = 1;
    p.receive(chunk("Starting analysis...\n⚠ The stream was interrupted.")).unwrap();
    let err = p.receive(response(3, json!({"stopReason": "end_turn"}))).err().unwrap();
    assert!(err.contains("stream was interrupted"));

    // Verbose >2 KiB warning retries stay within rolling 4096-byte tail and still detect.
    let mut p = Protocol::new(config("antigravity"));
    p.remote_id = "ag-1".into();
    p.phase = 1;
    let padding = format!("⚠ API error (attempt 1/3): {}\n", "x".repeat(2500));
    p.receive(chunk(&padding)).unwrap();
    p.receive(chunk("⚠ API error (attempt 2/3): RESOURCE_EXHAUSTED (code 429). Resets in 45m.\n⚠ The stream was interrupted.")).unwrap();
    let step = p.receive(response(3, json!({"stopReason": "end_turn"}))).unwrap();
    assert!(!step.done);
    let limited = step.events.iter().find(|e| e.kind == "limited").expect("limited event");
    assert!(limited.data.as_ref().unwrap()["resetsAt"].as_i64().is_some());

    // `agent_thought_chunk` clears preceding turn text so earlier prose does not pollute later segment.
    let mut p = Protocol::new(config("antigravity"));
    p.remote_id = "ag-1".into();
    p.phase = 1;
    p.receive(chunk("⚠ Individual quota reached. Resets in 2h.")).unwrap();
    p.receive(json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "ag-1",
            "update": {"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "Continuing"}}
        }
    })).unwrap();
    p.receive(chunk("All done.")).unwrap();
    let step = p.receive(response(3, json!({"stopReason": "end_turn"}))).unwrap();
    assert!(step.done && step.failure.is_none());

    // Normal reply mentioning `⚠` mid-sentence or with prose after `⚠` -> succeeds cleanly.
    for benign in [
        "When quota runs out, agy prints \"⚠ Individual quota reached. Resets in 2h.\" on stderr.",
        "⚠ Individual quota reached. Resets in 2h.\nThat is the message agy prints when your quota is full.",
    ] {
        let mut p = Protocol::new(config("antigravity"));
        p.remote_id = "ag-1".into();
        p.phase = 1;
        p.receive(chunk(benign)).unwrap();
        let step = p.receive(response(3, json!({"stopReason": "end_turn"}))).unwrap();
        assert!(step.done, "{benign}");
        assert!(step.failure.is_none(), "{benign}");
        assert!(!step.events.iter().any(|e| e.kind == "limited"), "{benign}");
    }
}

#[test]
fn antigravity_rpc_errors_classify_rate_limits_and_sign_in() {
    let mut p = Protocol::new(config("antigravity"));
    let step = p
        .receive(json!({
            "jsonrpc": "2.0",
            "id": 3,
            "error": {
                "code": -32603,
                "message": "API error: RESOURCE_EXHAUSTED (code 429). Resets in 45m."
            }
        }))
        .unwrap();
    let limited = step.events.iter().find(|e| e.kind == "limited").expect("limited event");
    assert!(limited.data.as_ref().unwrap()["resetsAt"].as_i64().is_some());
    assert!(step.failure.as_deref().unwrap().contains("RESOURCE_EXHAUSTED"));

    let mut p = Protocol::new(config("antigravity"));
    let err = p
        .receive(json!({
            "jsonrpc": "2.0",
            "id": 2,
            "error": {"code": -32000, "message": "Authentication required"}
        }))
        .err()
        .unwrap();
    assert!(err.contains("agy acp --login"), "{err}");

    // -32000 with explicit credit/quota/429 error on Antigravity classifies as rate-limited
    // rather than ANTIGRAVITY_SIGN_IN.
    for message in [
        "Your AI credits balance is too low",
        "API error: RESOURCE_EXHAUSTED (code 429). Resets in 20m.",
        "Individual quota reached. Resets in 1h.",
    ] {
        let mut p = Protocol::new(config("antigravity"));
        let step = p
            .receive(json!({
                "jsonrpc": "2.0",
                "id": 3,
                "error": {"code": -32000, "message": message}
            }))
            .unwrap();
        assert!(
            step.events.iter().any(|e| e.kind == "limited"),
            "-32000 credit/quota error must emit limited event: {message}"
        );
        assert!(
            step.failure.as_deref().is_some_and(|f| f.contains(message)),
            "-32000 credit/quota error must set step.failure: {message}"
        );
    }

    // Otherwise -32000 auth error STILL returns ANTIGRAVITY_SIGN_IN BEFORE
    // missing-session fallback, even if its message mentions "not found" / "session not found",
    // followed by what the server said (agy's own texts included).
    for message in [
        "Authentication required",
        "authentication required. Run 'agy acp --login' to log in.",
        "Credentials not found; session not found",
        "Not authenticated: failed to read session",
    ] {
        let mut cfg = config("antigravity");
        cfg.resume_id = Some("saved-sess".into());
        let mut p = Protocol::new(cfg);
        let mut caps = capabilities();
        caps["result"]["agentCapabilities"]["sessionCapabilities"] = json!({"resume": {}, "load": {}});
        p.receive(caps).unwrap();
        let err = p
            .receive(json!({
                "jsonrpc": "2.0",
                "id": 2,
                "error": {"code": -32000, "message": message}
            }))
            .err()
            .unwrap_or_else(|| panic!("expected a sign-in error for {message:?}"));
        assert_eq!(
            err,
            format!("{ANTIGRAVITY_SIGN_IN} (The server said: ACP session creation or resume: {message})"),
            "{message}"
        );
    }
}

#[test]
fn antigravity_missing_session_resume_answered_with_32000_recovers_the_thread() {
    let frame = |message: &str| json!({"jsonrpc":"2.0","id":2,"error":{"code":-32000,"message":message}});
    assert!(!acp_sign_in_error(&frame("Session not found: saved-sess")));
    assert!(acp_sign_in_error(&frame("Credentials not found; session not found")));
    // A missing session that merely mentions a token still recovers the thread.
    assert!(!acp_sign_in_error(&frame("Session not found: saved-sess (token budget unchanged)")));
    for message in ["Invalid access token", "refresh token expired", "OAuth failed", "missing auth token", "bad id token"] {
        assert!(acp_sign_in_error(&frame(message)), "{message}");
    }
    // agy's real resume failures, both answered with -32000.
    for message in [
        "Session not found: saved-sess",
        "Failed to read session saved-sess; retry, or load it with session/load",
    ] {
        // With the load capability the session is loaded.
        let mut cfg = config("antigravity");
        cfg.resume_id = Some("saved-sess".into());
        let mut p = Protocol::new(cfg);
        let mut caps = capabilities();
        caps["result"]["agentCapabilities"]["sessionCapabilities"] = json!({"resume": {}, "load": {}});
        p.receive(caps).unwrap();
        let step = p.receive(frame(message)).unwrap();
        assert_eq!(step.write[0]["method"], "session/load", "{message}");
        assert!(step.events.iter().all(|e| e.kind != "limited"), "{message}");

        // Without it, a fresh session starts with the note.
        let mut cfg = config("antigravity");
        cfg.resume_id = Some("saved-sess".into());
        let mut p = Protocol::new(cfg);
        let mut caps = capabilities();
        caps["result"]["agentCapabilities"]["loadSession"] = json!(false);
        caps["result"]["agentCapabilities"]["sessionCapabilities"] = json!({"resume": {}});
        p.receive(caps).unwrap();
        let step = p.receive(frame(message)).unwrap();
        assert_eq!(step.write[0]["method"], "session/new", "{message}");
        assert!(
            step.events.iter().any(|e| e.kind == "note" && e.text == "Saved session could not be resumed; started a fresh session."),
            "{message}"
        );
    }

    // Any other harness keeps its sign-in text for the same frame.
    let mut cfg = config("opencode");
    cfg.resume_id = Some("saved-sess".into());
    let mut p = Protocol::new(cfg);
    p.receive(capabilities()).unwrap();
    assert_eq!(
        p.receive(frame("Session not found: saved-sess")).err().unwrap(),
        "opencode requires authentication. Sign in using its own CLI or official extension, then retry."
    );
}

#[cfg(unix)]
#[tokio::test]
async fn antigravity_context_window_errors_are_neither_sign_in_nor_account_limits() {
    const CONTEXT: &str = "context window quota exceeded, try a shorter prompt";
    assert!(antigravity_context_error(&json!({"error":{"code":-32000,"message":"The CONTEXT window is full"}})));
    assert!(antigravity_context_error(&json!({"error":{"code":-32000,"message":"Quota","data":{"details":"context length exceeded"}}})));
    assert!(!antigravity_context_error(&json!({"error":{"code":-32000,"message":"Login required"}})));

    // Live, at session/prompt: the server's own text, with no sign-in advice.
    let mut p = Protocol::new(config("antigravity"));
    let err = p
        .receive(json!({"jsonrpc":"2.0","id":3,"error":{"code":-32000,"message":CONTEXT}}))
        .err()
        .expect("the server's own error");
    assert_eq!(err, format!("antigravity: ACP session/prompt: {CONTEXT}"));

    // Live, at session/resume: the same, and no session/load or session/new retry.
    let mut cfg = config("antigravity");
    cfg.resume_id = Some("saved-sess".into());
    let mut p = Protocol::new(cfg);
    let mut caps = capabilities();
    caps["result"]["agentCapabilities"]["sessionCapabilities"] = json!({"resume": {}, "load": {}});
    p.receive(caps).unwrap();
    let err = p
        .receive(json!({"jsonrpc":"2.0","id":2,"error":{"code":-32000,"message":CONTEXT}}))
        .err()
        .expect("the server's own error");
    assert_eq!(err, format!("antigravity: ACP session creation or resume: {CONTEXT}"));
    assert!(!p.acp_load_fallback_tried && !p.acp_fresh_fallback_tried);

    // Any other harness keeps its sign-in text for the same frame.
    let mut p = Protocol::new(config("opencode"));
    assert_eq!(
        p.receive(json!({"jsonrpc":"2.0","id":3,"error":{"code":-32000,"message":CONTEXT}})).err().unwrap(),
        "opencode requires authentication. Sign in using its own CLI or official extension, then retry."
    );

    // Discovery: no sign-in wording either.
    let dir = std::env::temp_dir().join(format!("pandacode-agy-context-{}", uuid::Uuid::new_v4()));
    let failure = named_server_failure(&dir, "agy", true, r#"{"jsonrpc":"2.0","id":2,"error":{"code":-32000,"message":"context window quota exceeded, try a shorter prompt"}}"#, true).await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!failure.authentication_required, "{}", failure.message);
    assert_eq!(failure.message, "ACP session/new: context window quota exceeded, try a shorter prompt");
    assert_eq!(connection_status(Err(failure)).state, "sessionFailed");
}

#[test]
fn acp_missing_session_error_rejects_generic_not_found_and_bare_method_names() {
    // ACP standard RESOURCE_NOT_FOUND (-32002) matches regardless of wording.
    assert!(acp_missing_session_error(&json!({
        "error": {"code": -32002, "message": "Resource not found"}
    })));
    for matched in [
        "Failed to read session abc",
        "Session not found",
        "No such session: abc",
        "Unknown session id",
        "Session does not exist",
        "Cannot read session",
        "Could not find session",
        "Invalid session",
        "Please create a session or load it with session/load",
        "Conversation abc was not found",
    ] {
        assert!(
            acp_missing_session_error(&json!({"error": {"code": -32603, "message": matched}})),
            "should match: {matched}"
        );
    }
    for unmatched in [
        "File /Users/me/project/foo.rs not found",
        "Method session/load is not supported by this server",
        "Model gemini-9 not found",
        "Command not found: git",
    ] {
        assert!(
            !acp_missing_session_error(&json!({"error": {"code": -32603, "message": unmatched}})),
            "must NOT match: {unmatched}"
        );
    }
}

#[test]
fn session_resume_error_falls_back_to_session_load_and_merges_config() {
    let mut cfg = config("antigravity");
    cfg.resume_id = Some("saved-sess".into());
    cfg.model = "gemini-4-neon".into();
    let mut p = Protocol::new(cfg);

    let mut caps = capabilities();
    caps["result"]["agentCapabilities"]["sessionCapabilities"] = json!({"resume": {}, "load": {}});
    let step = p.receive(caps).unwrap();
    assert_eq!(step.write[0]["method"], "session/resume");
    assert_eq!(step.write[0]["params"]["sessionId"], "saved-sess");

    // Streamed stale state during failed `session/resume` must be cleared before
    // `session/load` fallback runs.
    p.receive(json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "saved-sess",
            "update": {
                "sessionUpdate": "config_option_update",
                "configOptions": [
                    {"id": "mode", "category": "mode", "type": "select", "currentValue": "plan", "options": [{"value": "plan"}]}
                ]
            }
        }
    }))
    .unwrap();
    p.receive(json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "saved-sess",
            "update": {"sessionUpdate": "usage_update", "used": 999, "size": 500000}
        }
    }))
    .unwrap();
    p.early_kimi_commands = Some(b"stale".to_vec());
    assert!(!p.acp_config.is_null());
    assert_eq!(p.acp_context_window, Some(500000));
    assert!(p.acp_saw_any_usage_update);

    // `session/resume` fails with unreadable session -> retries id 2 as `session/load`
    // and resets stale session state.
    let retry = p
        .receive(json!({
            "jsonrpc": "2.0",
            "id": 2,
            "error": {"code": -32603, "message": "Failed to read session saved-sess"}
        }))
        .unwrap();
    assert_eq!(retry.write[0]["id"], 2);
    assert_eq!(retry.write[0]["method"], "session/load");
    assert_eq!(retry.write[0]["params"]["sessionId"], "saved-sess");
    assert!(p.acp_config.is_null(), "stale acp_config must be cleared on session/load fallback");
    assert_eq!(p.acp_context_window, None);
    assert!(!p.acp_saw_any_usage_update);
    assert!(p.early_kimi_commands.is_none());

    // Streamed `config_option_update` arrives before `id == 2` response.
    p.receive(json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "saved-sess",
            "update": {
                "sessionUpdate": "config_option_update",
                "configOptions": [
                    {"id": "mode", "category": "mode", "type": "select", "currentValue": "default", "options": [{"value": "default"}]},
                    {"id": "model", "category": "model", "type": "select", "currentValue": "gemini-4-neon", "options": [{"value": "gemini-4-neon"}]}
                ]
            }
        }
    }))
    .unwrap();

    // Empty `config_option_update` (`configOptions: []`) must NOT wipe previously streamed options!
    p.receive(json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "saved-sess",
            "update": {
                "sessionUpdate": "config_option_update",
                "configOptions": []
            }
        }
    }))
    .unwrap();

    // `id == 2` response lacks `configOptions` -> previously streamed options are preserved!
    let loaded = p
        .receive(response(2, json!({"sessionId": "saved-sess", "configOptions": null})))
        .unwrap();
    // Both mode and model already match currentValue, so `unchanged()` skips straight to prompt.
    assert_eq!(loaded.write[0]["method"], "session/prompt");

    // Dead `resume_id`: `session/resume` (-32002) -> `session/load` -> fresh `session/new`, and never loops!
    let mut cfg2 = config("antigravity");
    cfg2.resume_id = Some("gone-sess".into());
    let mut p2 = Protocol::new(cfg2);
    let mut caps2 = capabilities();
    caps2["result"]["agentCapabilities"]["sessionCapabilities"] = json!({"resume": {}});
    p2.receive(caps2).unwrap();
    let retry2 = p2
        .receive(json!({"jsonrpc":"2.0","id":2,"error":{"code":-32002,"message":"Resource not found"}}))
        .unwrap();
    assert_eq!(retry2.write[0]["method"], "session/load");
    assert_eq!(retry2.write[0]["params"]["sessionId"], "gone-sess");

    // Stale config/usage streamed during the doomed `session/load` must be wiped on fresh `session/new`.
    p2.receive(json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "gone-sess",
            "update": {
                "sessionUpdate": "config_option_update",
                "configOptions": [
                    {"id": "mode", "category": "mode", "type": "select", "currentValue": "default", "options": [{"value": "default"}]}
                ]
            }
        }
    }))
    .unwrap();
    p2.receive(json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "gone-sess",
            "update": {"sessionUpdate": "usage_update", "used": 42, "size": 128000}
        }
    }))
    .unwrap();
    p2.early_kimi_commands = Some(b"stale".to_vec());

    let fresh = p2
        .receive(json!({"jsonrpc":"2.0","id":2,"error":{"code":-32002,"message":"Resource not found"}}))
        .unwrap();
    assert_eq!(fresh.write[0]["id"], 2);
    assert_eq!(fresh.write[0]["method"], "session/new");
    assert!(fresh.write[0]["params"].get("sessionId").is_none());
    assert!(p2.remote_id.is_empty());
    assert!(p2.config.resume_id.is_none());
    assert!(p2.acp_config.is_null(), "stale acp_config must be cleared on session/new fallback");
    assert_eq!(p2.acp_context_window, None);
    assert!(p2.acp_pending_phase0_usage.is_none(), "phase-0 usage from the dead session is discarded");
    assert!(!p2.acp_saw_any_usage_update);
    assert!(p2.early_kimi_commands.is_none());
    assert!(
        fresh.events.iter().any(|e| e.kind == "note" && e.text == "Saved session could not be resumed; started a fresh session."),
        "fresh fallback must emit a persisted note event"
    );
    assert!(
        fresh.events.iter().any(|e| e.kind == "status" && e.text == "Opening session"),
        "fresh fallback must update startup status"
    );

    // With `remote_id` empty, a `config_option_update` with `sessionId: ""` must be ignored.
    p2.receive(json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "",
            "update": {
                "sessionUpdate": "config_option_update",
                "configOptions": [
                    {"id": "mode", "category": "mode", "type": "select", "currentValue": "default", "options": [{"value": "default"}]}
                ]
            }
        }
    }))
    .unwrap();
    assert!(p2.acp_config.is_null(), "config_option_update must be ignored when remote_id is empty");

    // If the fresh `session/new` ALSO fails, return the RPC error (never loop!).
    let err = p2
        .receive(json!({"jsonrpc":"2.0","id":2,"error":{"code":-32603,"message":"Session not found"}}))
        .err()
        .unwrap();
    assert!(err.contains("Session not found"), "{err}");

    // Direct `session/load` (no `resume` capability) also falls back to fresh `session/new`.
    let mut cfg3 = config("antigravity");
    cfg3.resume_id = Some("gone-direct".into());
    let mut p3 = Protocol::new(cfg3);
    let step3 = p3.receive(capabilities()).unwrap();
    assert_eq!(step3.write[0]["method"], "session/load");
    let fresh3 = p3
        .receive(json!({"jsonrpc":"2.0","id":2,"error":{"code":-32603,"message":"Session not found"}}))
        .unwrap();
    assert_eq!(fresh3.write[0]["method"], "session/new");
    assert!(fresh3.write[0]["params"].get("sessionId").is_none());
    assert!(fresh3.events.iter().any(|e| e.kind == "status" && e.text == "Opening session"));
}

#[test]
fn rotated_account_does_not_open_a_fresh_session_for_a_missing_resume() {
    let mut cfg = config("antigravity");
    cfg.resume_id = Some("rotated".into());
    cfg.no_fresh_resume_fallback = true;
    let mut p = Protocol::new(cfg);
    let mut caps = capabilities();
    caps["result"]["agentCapabilities"]["sessionCapabilities"] = json!({"resume": {}, "load": {}});
    p.receive(caps).unwrap();
    p.acp_pending_phase0_usage = Some((9, Some(100)));
    let load = p
        .receive(json!({"jsonrpc":"2.0","id":2,"error":{"code":-32002,"message":"Session not found"}}))
        .unwrap();
    assert_eq!(load.write[0]["method"], "session/load");
    assert!(p.acp_pending_phase0_usage.is_none());
    let err = p
        .receive(json!({"jsonrpc":"2.0","id":2,"error":{"code":-32002,"message":"Session not found"}}))
        .err()
        .unwrap();
    assert!(err.contains("Session not found"), "{err}");
    assert!(!p.acp_fresh_fallback_tried);
}

#[test]
fn antigravity_resume_error_that_quotes_a_limit_rotates_instead_of_retrying() {
    let frame = json!({"jsonrpc":"2.0","id":2,"error":{"code":-32001,"message":"session not found: quota exceeded for this model"}});
    assert!(acp_missing_session_error(&frame), "the frame also reads as a missing session");
    for rotated in [false, true] {
        let mut cfg = config("antigravity");
        cfg.resume_id = Some("saved-sess".into());
        cfg.no_fresh_resume_fallback = rotated;
        let mut p = Protocol::new(cfg);
        let mut caps = capabilities();
        caps["result"]["agentCapabilities"]["sessionCapabilities"] = json!({"resume": {}, "load": {}});
        p.receive(caps).unwrap();
        let step = p.receive(frame.clone()).unwrap();
        assert_eq!(step.events.iter().filter(|e| e.kind == "limited").count(), 1, "one limited event rotates the account");
        assert!(step.failure.as_deref().is_some_and(|failure| failure.contains("quota exceeded for this model")), "{:?}", step.failure);
        assert!(step.write.is_empty(), "neither session/load nor session/new is written: {:?}", step.write);
        assert!(!p.acp_load_fallback_tried && !p.acp_fresh_fallback_tried);
    }

    // Any other harness keeps its missing-session retry for the same frame.
    let mut cfg = config("opencode");
    cfg.resume_id = Some("saved-sess".into());
    let mut p = Protocol::new(cfg);
    assert_eq!(p.receive(capabilities()).unwrap().write[0]["method"], "session/load");
    let step = p.receive(frame).unwrap();
    assert_eq!(step.write[0]["method"], "session/new");
    assert!(!step.events.iter().any(|e| e.kind == "limited"));
}

#[test]
fn resume_without_a_load_capability_goes_straight_to_a_fresh_session() {
    let mut caps = capabilities();
    caps["result"]["agentCapabilities"]["loadSession"] = json!(false);
    caps["result"]["agentCapabilities"]["sessionCapabilities"] = json!({"resume": {}});
    for rotated in [false, true] {
        let mut cfg = config("antigravity");
        cfg.resume_id = Some("saved-sess".into());
        cfg.no_fresh_resume_fallback = rotated;
        let mut p = Protocol::new(cfg);
        assert_eq!(p.receive(caps.clone()).unwrap().write[0]["method"], "session/resume");
        let outcome = p.receive(json!({"jsonrpc":"2.0","id":2,"error":{"code":-32603,"message":"Session not found"}}));
        if rotated {
            let err = outcome.err().expect("a rotated account returns the error");
            assert!(err.contains("Session not found"), "{err}");
            assert!(!p.acp_fresh_fallback_tried);
        } else {
            let step = outcome.unwrap();
            assert_eq!(step.write.len(), 1, "only the fresh session/new: {:?}", step.write);
            assert_eq!(step.write[0]["method"], "session/new");
            assert!(step.write[0]["params"].get("sessionId").is_none());
            assert!(step.events.iter().any(|e| e.kind == "note" && e.text == "Saved session could not be resumed; started a fresh session."));
        }
        assert!(!p.acp_load_fallback_tried, "an agent that cannot load sessions never sees session/load");
    }
}

#[test]
fn model_switch_clears_the_previous_context_window() {
    let mut p = Protocol::new(config("antigravity"));
    p.remote_id = "ag-model".into();
    p.acp_context_window = Some(500_000);
    p.acp_config = json!({"configOptions":[{"id":"model","type":"select","category":"model","currentValue":"gemini-4-neon","options":[{"value":"gemini-4-neon"}]}]});
    let step = p.receive(json!({"jsonrpc":"2.0","id":5,"result":{"configOptions":[{"id":"model","type":"select","category":"model","currentValue":"gemini-4-neon","options":[{"value":"gemini-4-neon"}]}]}})).unwrap();
    assert_eq!(p.acp_context_window, None);
    assert!(step.write.iter().any(|request| request["method"] == "session/prompt"));
}

#[test]
fn grok_catalog_does_not_inherit_antigravity_effort_variants() {
    let metadata = json!({
        "configOptions": [{
            "id": "model",
            "type": "select",
            "category": "model",
            "options": [{"value": "gemini-base", "name": "Gemini Base"}]
        }],
        "models": {"availableModels": [
            {"modelId": "gemini-base-high"},
            {"modelId": "gemini-base-low"}
        ]}
    });
    let grok = parse_models_for("grok", &metadata);
    let grok_base = grok.iter().find(|model| model.id == "gemini-base").unwrap();
    assert!(grok_base.reasoning_efforts.is_empty(), "grok must not derive antigravity efforts");
    let agy = parse_models(&metadata);
    let agy_base = agy.iter().find(|model| model.id == "gemini-base").unwrap();
    assert!(agy_base.reasoning_efforts.iter().any(|effort| effort.id == "high"));
    assert!(agy_base.reasoning_efforts.iter().any(|effort| effort.id == "low"));
}

#[test]
fn named_connection_home_strips_global_gemini_dir_spellings() {
    let custom_home = if cfg!(windows) { r"C:\conn-home" } else { "/conn-home" };
    let chosen = if cfg!(windows) { r"C:\connection\gemini" } else { "/connection/gemini" };
    let mut command = tokio::process::Command::new("/usr/local/bin/agy");
    command.env("HOME", custom_home);
    command.env("GEMINI_DIR", "/global/gemini");
    command.env("gemini_dir", "/global/other");
    super::antigravity_gemini_dir_with(
        &mut command,
        Some(PathBuf::from("/process/home")),
        true,
        false,
        None,
    );
    let args: Vec<_> = command.as_std().get_args().map(|arg| arg.to_string_lossy().into_owned()).collect();
    let pos = args.iter().position(|arg| arg == "--gemini-dir").expect("pinned gemini dir");
    assert_eq!(args[pos + 1], PathBuf::from(custom_home).join(".gemini").to_string_lossy());
    assert_eq!(args.iter().filter(|arg| arg.starts_with("--gemini")).count(), 1);
    for key in ["GEMINI_DIR", "gemini_dir"] {
        assert!(
            command.as_std().get_envs().any(|(name, value)| name == key && value.is_none()),
            "{key} must be removed"
        );
    }

    // A connection that relocates HOME and chooses its own directory keeps that
    // choice, as the argument agy reads; the variable itself is removed.
    let mut kept = tokio::process::Command::new("/usr/local/bin/agy");
    kept.env("HOME", custom_home);
    kept.env("GEMINI_DIR", chosen);
    super::antigravity_gemini_dir_with(&mut kept, None, true, true, None);
    let args: Vec<_> = kept.as_std().get_args().map(|arg| arg.to_string_lossy().into_owned()).collect();
    assert_eq!(args, ["--gemini-dir".to_owned(), chosen.to_owned()]);
    assert!(kept.as_std().get_envs().any(|(name, value)| name == "GEMINI_DIR" && value.is_none()));
    assert!(super::connection_overrides_home(&[("HOME".into(), custom_home.into())]));
    assert!(!super::connection_overrides_home(&[("PATH".into(), "/bin".into())]));
    assert!(super::connection_sets_gemini_dir(&[("gemini_dir".into(), "/g".into())], &[]));
    assert!(super::connection_sets_gemini_dir(&[("ANTIGRAVITY_GEMINI_DIR".into(), "/g".into())], &[]));
    assert!(super::connection_sets_gemini_dir(&[], &["--gemini-dir".into(), "/g".into()]));
    assert!(!super::connection_sets_gemini_dir(&[("HOME".into(), custom_home.into())], &["--other".into()]));
}

#[test]
fn live_steer_reply_settles_a_stopped_acp_run() {
    let mut p = Protocol::new(config("opencode"));
    p.acp_steers.live.push((2000, "steer-1".into(), "keep going".into()));
    assert!(p.acp_stop_settled(&json!({"jsonrpc":"2.0","id":2000,"result":{"stopReason":"end_turn"}})));
    assert!(p.acp_stop_settled(&json!({"jsonrpc":"2.0","id":3,"error":{"code":-32800,"message":"cancelled"}})));
    assert!(!p.acp_stop_settled(&json!({"jsonrpc":"2.0","id":2000,"method":"session/update"})));
    assert!(!p.acp_stop_settled(&json!({"jsonrpc":"2.0","id":2001,"result":{}})));
}

#[test]
fn vibe_uses_acp_cancel_settlement() {
    assert!(stop_before_prompt_returns("vibe", 0));
    assert!(!stop_before_prompt_returns("vibe", 1));
    let vibe = Protocol::new(config("vibe"));
    assert!(vibe.acp_stop_settled(&json!({"jsonrpc":"2.0","id":3,"result":{"stopReason":"cancelled"}})));
}

#[test]
fn session_capabilities_reject_null_and_false() {
    for bad in [Value::Null, json!(false), json!("yes"), json!(1)] {
        let mut cfg = config("antigravity");
        cfg.resume_id = Some("existing".into());
        let mut caps = capabilities();
        caps["result"]["agentCapabilities"]["loadSession"] = json!(false);
        caps["result"]["agentCapabilities"]["sessionCapabilities"] = json!({
            "resume": bad,
            "load": bad,
            "close": bad,
        });
        assert!(!session_capability(&caps["result"]["agentCapabilities"], "resume"));
        assert!(!session_capability(&caps["result"]["agentCapabilities"], "load"));
        assert!(!session_capability(&caps["result"]["agentCapabilities"], "close"));
        let err = Protocol::new(cfg).receive(caps).err().unwrap();
        assert!(err.contains("cannot resume"), "{bad}: {err}");
    }
    let valid_obj = json!({"sessionCapabilities": {"resume": {}, "load": true, "close": {}}});
    assert!(session_capability(&valid_obj, "resume"));
    assert!(session_capability(&valid_obj, "load"));
    assert!(session_capability(&valid_obj, "close"));
}

#[cfg(unix)]
#[tokio::test]
async fn inspect_state_delivers_session_close_after_grace_timeout_and_mentions_agy_login() {
    let closed = std::env::temp_dir().join(format!("pandacode-close-{}", uuid::Uuid::new_v4()));
    let command = fixture(&format!(
        r#"
            read -r init
            printf '%s\n' '{{"jsonrpc":"2.0","id":1,"result":{{"protocolVersion":1,"agentCapabilities":{{"sessionCapabilities":{{"close":{{}}}}}}}}}}'
            read -r sess
            printf '%s\n' '{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"close-me"}}}}'
            read -r close_req
            case "$close_req" in
                *'"method":"session/close"'*'"sessionId":"close-me"'*)
                    printf 'closed' > '{}'
                    printf '%s\n' '{{"jsonrpc":"2.0","id":9,"result":{{}}}}'
                    ;;
            esac
            "#,
        closed.display()
    ));
    // wait_commands=true with short grace forces the command-grace timeout before session/close.
    let (metadata, commands) = inspect_state(
        command,
        &std::env::temp_dir(),
        true,
        false,
        false,
        Duration::from_secs(2),
        Duration::from_millis(25),
    )
    .await
    .unwrap();
    assert_eq!(metadata["sessionId"], "close-me");
    assert!(commands.is_none());
    assert_eq!(std::fs::read_to_string(&closed).unwrap_or_default(), "closed");
    let _ = std::fs::remove_file(&closed);

    // `sessionCapabilities.close: null` or `false` must NOT send `session/close`.
    for bad in ["null", "false"] {
        let unexpected = std::env::temp_dir().join(format!("pandacode-noclose-{}", uuid::Uuid::new_v4()));
        let command = fixture(&format!(
            r#"
                read -r init
                printf '%s\n' '{{"jsonrpc":"2.0","id":1,"result":{{"protocolVersion":1,"agentCapabilities":{{"sessionCapabilities":{{"close":{bad}}}}}}}}}'
                read -r sess
                printf '%s\n' '{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"keep-open"}}}}'
                if read -r next; then
                    printf '%s' "$next" > '{}'
                fi
                "#,
            unexpected.display()
        ));
        inspect_state(
            command,
            &std::env::temp_dir(),
            false,
            false,
            false,
            Duration::from_secs(2),
            Duration::from_millis(20),
        )
        .await
        .unwrap();
        assert!(!unexpected.exists(), "close={bad} must not send session/close");
    }

    // `-32000` auth error mentions `agy acp --login`.
    let auth_cmd = fixture(
        r#"
            read -r init
            printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}'
            read -r sess
            printf '%s\n' '{"jsonrpc":"2.0","id":2,"error":{"code":-32000,"message":"Login required"}}'
            read -r hold
            "#,
    );
    let failure = inspect_state(
        auth_cmd,
        &std::env::temp_dir(),
        false,
        false,
        false,
        Duration::from_secs(2),
        Duration::from_millis(20),
    )
    .await
    .unwrap_err();
    assert!(failure.authentication_required);
    assert!(failure.message.contains("agy acp --login"), "{}", failure.message);
}

#[cfg(unix)]
#[tokio::test]
async fn inspect_state_rejects_server_requests_while_closing() {
    let replied = std::env::temp_dir().join(format!("pandacode-close-reply-{}", uuid::Uuid::new_v4()));
    let command = fixture(&format!(
        r#"
            read -r init
            printf '%s\n' '{{"jsonrpc":"2.0","id":1,"result":{{"protocolVersion":1,"agentCapabilities":{{"sessionCapabilities":{{"close":{{}}}}}}}}}}'
            read -r sess
            printf '%s\n' '{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"close-me"}}}}'
            read -r close_req
            printf '%s\n' '{{"jsonrpc":"2.0","id":9,"method":"session/request_permission","params":{{}}}}'
            read -r first
            printf '%s\n' "$first" > '{}'
            printf '%s\n' '{{"jsonrpc":"2.0","id":77,"method":"session/request_permission","params":{{}}}}'
            read -r second
            printf '%s\n' "$second" >> '{}'
            printf '%s\n' '{{"jsonrpc":"2.0","id":9,"result":{{}}}}'
            "#,
        replied.display(),
        replied.display()
    ));
    let (metadata, _) = inspect_state(
        command,
        &std::env::temp_dir(),
        false,
        false,
        false,
        Duration::from_secs(2),
        Duration::from_millis(50),
    )
    .await
    .unwrap();
    assert_eq!(metadata["sessionId"], "close-me");
    let replies = std::fs::read_to_string(&replied).unwrap_or_default();
    assert!(replies.contains("\"id\":9"), "{replies}");
    assert!(replies.contains("\"id\":77"), "{replies}");
    assert_eq!(replies.matches("-32601").count(), 2, "{replies}");
    let _ = std::fs::remove_file(&replied);
}

#[cfg(unix)]
const INITIALIZED: &str = r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}"#;

#[cfg(unix)]
/// `/bin/sh` behind an `agy` or `agy_acp_server.par` link, so discovery runs
/// under that executable's real program name. `reply` answers `initialize`,
/// or the `session/new` after it once `ready`.
async fn named_server_failure(dir: &Path, program: &str, ready: bool, reply: &str, antigravity: bool) -> DiscoveryFailure {
    std::fs::create_dir_all(dir).unwrap();
    let link = dir.join(program);
    if !link.exists() {
        std::os::unix::fs::symlink("/bin/sh", &link).unwrap();
    }
    let script = if ready {
        format!("read -r init; printf '%s\\n' '{INITIALIZED}'; read -r sess; printf '%s\\n' '{reply}'; read -r hold")
    } else {
        format!("read -r init; printf '%s\\n' '{reply}'; read -r hold")
    };
    let mut command = Command::new(dir.join(program));
    command.args(["-c", &script]);
    inspect_state(command, &std::env::temp_dir(), false, false, antigravity, Duration::from_secs(2), Duration::from_millis(20))
        .await
        .unwrap_err()
}

#[cfg(unix)]
fn assert_account_limit(failure: DiscoveryFailure, acp_ready: bool, own_text: &str, state: &str) {
    assert_eq!(failure.acp_ready, acp_ready, "{}", failure.message);
    assert!(!failure.authentication_required, "{}", failure.message);
    for forbidden in ["Sign in", "Authentication is required", "agy acp --login"] {
        assert!(!failure.message.contains(forbidden), "{forbidden} must not appear in: {}", failure.message);
    }
    assert!(
        failure
            .message
            .starts_with("The Antigravity account has reached its quota, is out of credits or is rate limited."),
        "{}",
        failure.message
    );
    assert!(failure.message.ends_with(own_text), "the server's own text must follow: {}", failure.message);
    let status = connection_status(Err(failure));
    assert_eq!(status.state, state);
    assert!(!status.session_ready);
}

#[cfg(unix)]
#[tokio::test]
async fn antigravity_discovery_reports_out_of_credits_as_a_limit_not_sign_in() {
    let dir = std::env::temp_dir().join(format!("pandacode-agy-credits-{}", uuid::Uuid::new_v4()));
    // Both Antigravity launch paths: the agy CLI and the standalone server binary.
    for program in ["agy", "agy_acp_server.par"] {
        assert_account_limit(
            named_server_failure(&dir, program, true, r#"{"jsonrpc":"2.0","id":2,"error":{"code":-32000,"message":"AI credits balance is too low. Add credits to continue."}}"#, true).await,
            true,
            "ACP session/new: AI credits balance is too low. Add credits to continue.",
            "sessionFailed",
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[tokio::test]
async fn antigravity_discovery_reports_a_429_as_a_limit_not_sign_in() {
    let dir = std::env::temp_dir().join(format!("pandacode-agy-429-{}", uuid::Uuid::new_v4()));
    let frame = |id: u64| {
        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"RESOURCE_EXHAUSTED: Too many requests (code 429). Resets in 45m."}}).to_string()
    };
    // A 429 on `initialize` fails startup; on `session/new` it fails the session.
    for (program, ready, stage, state) in [
        ("agy", true, "session/new", "sessionFailed"),
        ("agy_acp_server.par", false, "initialize", "startupFailed"),
    ] {
        assert_account_limit(
            named_server_failure(&dir, program, ready, &frame(if ready { 2 } else { 1 }), true).await,
            ready,
            &format!("ACP {stage}: RESOURCE_EXHAUSTED: Too many requests (code 429). Resets in 45m."),
            state,
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[tokio::test]
async fn discovery_keeps_sign_in_for_a_real_sign_in_error_and_for_other_harnesses() {
    let dir = std::env::temp_dir().join(format!("pandacode-agy-login-{}", uuid::Uuid::new_v4()));
    // A genuine Antigravity sign-in error still asks for `agy acp --login`: the old
    // fixture and agy's own "Authentication required".
    for message in ["Login required", "Authentication required"] {
        let failure = named_server_failure(&dir, "agy", true, &json!({"jsonrpc":"2.0","id":2,"error":{"code":-32000,"message":message}}).to_string(), true).await;
        assert!(failure.authentication_required, "{message}");
        assert_eq!(
            failure.message,
            format!("Authentication is required by the ACP server. Sign in using its CLI (such as `agy acp --login`) or official extension, then check again.\nACP session/new: {message}"),
            "{message}"
        );
        assert_eq!(connection_status(Err(failure)).state, "authenticationRequired", "{message}");
    }
    let _ = std::fs::remove_dir_all(&dir);

    // Another harness answering the same credits frame is reported as before.
    let command = fixture(&format!(
        "read -r init; printf '%s\\n' '{INITIALIZED}'; read -r sess; printf '%s\\n' '{}'; read -r hold",
        r#"{"jsonrpc":"2.0","id":2,"error":{"code":-32000,"message":"AI credits balance is too low. Add credits to continue."}}"#
    ));
    let failure = inspect_state(command, &std::env::temp_dir(), false, false, false, Duration::from_secs(2), Duration::from_millis(20))
        .await
        .unwrap_err();
    assert!(failure.authentication_required);
    assert_eq!(
        failure.message,
        "Authentication is required by the ACP server. Sign in using its CLI (such as `agy acp --login`) or official extension, then check again.\nACP session/new: AI credits balance is too low. Add credits to continue."
    );
    assert_eq!(connection_status(Err(failure)).state, "authenticationRequired");
}

#[cfg(unix)]
#[test]
fn agent_temp_is_swept_once_per_process_across_discoveries() {
    if crate::secret_store::dir().is_none() {
        let root = std::env::temp_dir().join(format!("pandacode-acp-sweep-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        crate::secret_store::setup(&root);
    }
    // A running agent keeps its unpacked runtime in agent-temp, so a second discovery
    // or connection check must not sweep under it.
    let before = super::super::agent_temp_sweeps();
    let _first = ScratchDir::new("acp-sweep").unwrap();
    let _second = ScratchDir::new("acp-sweep").unwrap();
    assert_eq!(super::super::agent_temp_sweeps(), before.max(1), "one sweep per process");
}

#[cfg(unix)]
#[test]
fn scratch_dir_lives_in_the_private_agent_temp_folder() {
    use std::os::unix::fs::PermissionsExt;
    if crate::secret_store::dir().is_none() {
        let root = std::env::temp_dir().join(format!("pandacode-acp-scratch-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        crate::secret_store::setup(&root);
    }
    let base = crate::secret_store::dir().unwrap().join(super::super::AGENT_TEMP_DIR);
    let scratch = ScratchDir::new("acp-models").unwrap();
    let path = scratch.path().to_path_buf();
    assert!(path.starts_with(&base), "{}", path.display());
    assert_eq!(path.parent().unwrap().file_name().unwrap(), "agent-temp");
    assert!(path.file_name().unwrap().to_string_lossy().starts_with("pandacode-acp-models-"));
    assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o700);
    assert_eq!(std::fs::metadata(path.parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);
    drop(scratch);
    assert!(!path.exists());
}

#[test]
fn agy_1_5_13_models_derive_per_model_efforts_from_available_models() {
    // Recorded shape from `agy 1.5.13 acp` `session/new`.
    let session = json!({
        "sessionId": "agy-session-1",
        "configOptions": [
            {
                "id": "mode",
                "category": "mode",
                "type": "select",
                "currentValue": "default",
                "options": [
                    {"value": "default", "name": "Default"},
                    {"value": "accept-edits", "name": "Accept Edits"},
                    {"value": "plan", "name": "Plan"},
                    {"value": "auto", "name": "Auto"}
                ]
            },
            {
                "id": "model",
                "category": "model",
                "type": "select",
                "currentValue": "gemini-4-neon",
                "options": [
                    {"value": "gemini-4-neon", "name": "Gemini 4 Neon"},
                    {"value": "gemini-4-carbon", "name": "Gemini 4 Carbon"},
                    {"value": "gemini-pro-orchestrator-2", "name": "Gemini Pro Orchestrator"},
                    {"value": "gpt-oss-120b-medium", "name": "GPT-OSS 120B (Medium)"}
                ]
            },
            {
                "id": "thought_level",
                "category": "thought_level",
                "type": "select",
                "currentValue": "high",
                "options": [
                    {"value": "low", "name": "Low"},
                    {"value": "medium", "name": "Medium"},
                    {"value": "high", "name": "High"},
                    {"value": "xhigh", "name": "Extra"}
                ]
            }
        ],
        "models": {
            "currentModelId": "gemini-4-neon-high",
            "availableModels": [
                {"modelId": "gemini-4-neon-low", "name": "Gemini 4 Neon (Low)"},
                {"modelId": "gemini-4-neon-medium", "name": "Gemini 4 Neon (Medium)"},
                {"modelId": "gemini-4-neon-high", "name": "Gemini 4 Neon (High)"},
                {"modelId": "gemini-4-neon-xhigh", "name": "Gemini 4 Neon (Extra)"},
                {"modelId": "gemini-4-carbon-low", "name": "Gemini 4 Carbon (Low)"},
                {"modelId": "gemini-4-carbon-medium", "name": "Gemini 4 Carbon (Medium)"},
                {"modelId": "gemini-4-carbon-high", "name": "Gemini 4 Carbon (High)"},
                {"modelId": "gemini-pro-orchestrator-2", "name": "Gemini Pro Orchestrator"},
                {"modelId": "gpt-oss-120b-medium", "name": "GPT-OSS 120B (Medium)"}
            ]
        }
    });
    let models = parse_models(&session);
    let find = |id: &str| models.iter().find(|m| m.id == id).unwrap();

    let neon = find("gemini-4-neon");
    assert_eq!(
        neon.reasoning_efforts.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
        ["low", "medium", "high", "xhigh"]
    );
    assert_eq!(neon.reasoning_efforts[3].name, "Extra");
    assert_eq!(neon.default_reasoning_effort.as_deref(), Some("high"));

    let carbon = find("gemini-4-carbon");
    assert_eq!(
        carbon.reasoning_efforts.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
        ["low", "medium", "high"]
    );
    assert_eq!(carbon.default_reasoning_effort.as_deref(), Some("high"));

    assert!(find("gemini-pro-orchestrator-2").reasoning_efforts.is_empty());
    assert!(find("gpt-oss-120b-medium").reasoning_efforts.is_empty());

    // Guards: explicit empty `thought_level: []` on `current` stays authoritative,
    // and standalone base models like `foo-max` in `configOptions["model"]` are not
    // misread as effort variants of `foo`.
    let guarded = json!({
        "configOptions": [
            {
                "id": "model",
                "category": "model",
                "type": "select",
                "currentValue": "gemini-4-neon",
                "options": [
                    {"value": "gemini-4-neon", "name": "Gemini 4 Neon"},
                    {"value": "foo", "name": "Foo"},
                    {"value": "foo-max", "name": "Foo Max"}
                ]
            },
            {
                "id": "thought_level",
                "category": "thought_level",
                "type": "select",
                "currentValue": "",
                "options": []
            }
        ],
        "models": {
            "currentModelId": "gemini-4-neon",
            "availableModels": [
                {"modelId": "gemini-4-neon-high"},
                {"modelId": "foo"},
                {"modelId": "foo-low"},
                {"modelId": "foo-max"}
            ]
        }
    });
    let guarded_models = parse_models(&guarded);
    let find_g = |id: &str| guarded_models.iter().find(|m| m.id == id).unwrap();
    assert!(
        find_g("gemini-4-neon").reasoning_efforts.is_empty(),
        "explicit empty thought_level on current model must stay empty"
    );
    assert_eq!(
        find_g("foo").reasoning_efforts.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
        ["low"],
        "standalone base model foo-max must not be derived as an effort variant of foo"
    );
}

#[test]
fn antigravity_modes_unchanged_skips_redundant_rpcs_and_stop_settled() {
    let mode_options = json!([
        {"value": "default", "name": "Default"},
        {"value": "accept-edits", "name": "Accept Edits"},
        {"value": "plan", "name": "Plan"},
        {"value": "auto", "name": "Auto"}
    ]);
    for (mode, expected) in [
        ("ask", "default"),
        ("auto", "accept-edits"),
        ("plan", "plan"),
        ("full", "auto"),
    ] {
        let mut cfg = config("antigravity");
        cfg.mode = mode.into();
        let mut p = Protocol::new(cfg);
        p.receive(capabilities()).unwrap();
        let current = if expected == "default" { "plan" } else { "default" };
        let step = p
            .receive(response(
                2,
                json!({
                    "sessionId": "ag-mode",
                    "configOptions": [{
                        "id": "mode",
                        "category": "mode",
                        "type": "select",
                        "currentValue": current,
                        "options": mode_options
                    }]
                }),
            ))
            .unwrap();
        assert_eq!(step.write[0]["method"], "session/set_config_option", "{mode}");
        assert_eq!(step.write[0]["params"]["value"], expected, "{mode}");
    }

    // Unchanged mode/model/thought_level skips all 3 `session/set_config_option` RPCs.
    let mut cfg = config("antigravity");
    cfg.mode = "ask".into();
    cfg.model = "gemini-4-neon".into();
    cfg.reasoning_effort = Some("high".into());
    let mut p = Protocol::new(cfg);
    p.receive(capabilities()).unwrap();
    let step = p
        .receive(response(
            2,
            json!({
                "sessionId": "ag-fast",
                "configOptions": [
                    {"id": "mode", "category": "mode", "type": "select", "currentValue": "default", "options": mode_options},
                    {"id": "model", "category": "model", "type": "select", "currentValue": "gemini-4-neon", "options": [{"value": "gemini-4-neon"}]},
                    {"id": "thought_level", "category": "thought_level", "type": "select", "currentValue": "high", "options": [{"value": "high"}]}
                ]
            }),
        ))
        .unwrap();
    assert_eq!(step.write.len(), 1);
    assert_eq!(step.write[0]["method"], "session/prompt");

    // `acp_stop_settled` recognizes ACP `id == 3` replies and ignores notifications or other ids.
    let settled = Protocol::new(config("antigravity"));
    assert!(settled.acp_stop_settled(&json!({"jsonrpc":"2.0","id":3,"result":{"stopReason":"cancelled"}})));
    assert!(Protocol::new(config("opencode")).acp_stop_settled(&json!({"jsonrpc":"2.0","id":3,"error":{"code":-32000,"message":"cancelled"}})));
    assert!(!settled.acp_stop_settled(&json!({"jsonrpc":"2.0","id":2,"result":{"sessionId":"s"}})));
    assert!(!settled.acp_stop_settled(&json!({"jsonrpc":"2.0","method":"session/update","params":{}})));
    assert!(!Protocol::new(config("claude")).acp_stop_settled(&json!({"jsonrpc":"2.0","id":3,"result":{}})));
}

#[test]
fn turn_end_usage_fallback_is_antigravity_only() {
    // Antigravity's turn-end `result.usage` is window occupancy; other agents report a
    // per-call sum there, so their meter keeps the last `usage_update`.
    let end = response(3, json!({"stopReason": "end_turn", "usage": {"inputTokens": 500, "totalTokens": 600}}));
    let mut agy = Protocol::new(config("antigravity"));
    agy.remote_id = "ag-end".into();
    let step = agy.receive(end.clone()).unwrap();
    assert_eq!(step.events.iter().find(|e| e.kind == "usage").expect("antigravity turn-end usage").data.as_ref().unwrap()["usedTokens"], 500);
    for provider in ["opencode", "cline"] {
        let mut p = Protocol::new(config(provider));
        p.remote_id = "remote".into();
        let step = p.receive(end.clone()).unwrap();
        assert!(step.done, "{provider}");
        assert!(step.events.iter().all(|e| e.kind != "usage"), "{provider} keeps its last usage_update");
    }
}

#[test]
fn antigravity_usage_update_before_prompt_thought_null_type_and_turn_end_usage() {
    let mut p = Protocol::new(config("antigravity"));
    p.remote_id = "ag-u".into();
    // Phase 0 `usage_update` is kept, but not emitted until the session is open.
    let step = p
        .receive(json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "ag-u",
                "update": {"sessionUpdate": "usage_update", "used": 12000, "size": 1000000}
            }
        }))
        .unwrap();
    assert!(step.events.iter().all(|e| e.kind != "usage"), "phase 0 usage waits");
    assert_eq!(p.acp_pending_phase0_usage, Some((12000, Some(1_000_000))));
    assert_eq!(p.acp_context_window, Some(1_000_000));
    assert!(p.acp_saw_any_usage_update);
    assert!(!p.acp_saw_usage_update);
    let mut flushed = Step::default();
    p.flush_pending_phase0_usage(&mut flushed);
    let usage = flushed.events.iter().find(|e| e.kind == "usage").expect("deferred phase 0 usage");
    assert_eq!(usage.data.as_ref().unwrap()["usedTokens"], 12000);
    assert_eq!(usage.data.as_ref().unwrap()["contextWindow"], 1000000);
    assert!(p.acp_pending_phase0_usage.is_none());
    assert!(!p.acp_saw_usage_update);

    // `agent_thought_chunk` with missing `type` is accepted.
    p.phase = 1;
    let thought = p
        .receive(json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "ag-u",
                "update": {"sessionUpdate": "agent_thought_chunk", "content": {"text": "Thinking..."}}
            }
        }))
        .unwrap();
    assert!(thought.events.iter().any(|e| e.kind == "thinking" && e.text == "Thinking..."));

    // Turn-end `result.usage` reported when no turn-phase `usage_update` arrived:
    // prefers `inputTokens` and preserves `contextWindow` from phase-0 `usage_update`,
    // including when turn-end reports `contextWindow: 0`.
    let end = p
        .receive(response(
            3,
            json!({"stopReason": "end_turn", "usage": {"inputTokens": 500, "outputTokens": 100, "totalTokens": 600, "contextWindow": 0}}),
        ))
        .unwrap();
    assert!(end.done);
    let end_usage = end.events.iter().find(|e| e.kind == "usage").expect("turn-end usage");
    assert_eq!(end_usage.data.as_ref().unwrap()["usedTokens"], 500);
    assert_eq!(end_usage.data.as_ref().unwrap()["contextWindow"], 1000000);

    // `usage_update` with `size: 0` preserves cached `acp_context_window` instead of dropping usage.
    let zero_size = p
        .receive(json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "ag-u",
                "update": {"sessionUpdate": "usage_update", "used": 18000, "size": 0}
            }
        }))
        .unwrap();
    let zero_size_usage = zero_size.events.iter().find(|e| e.kind == "usage").expect("size: 0 usage");
    assert_eq!(zero_size_usage.data.as_ref().unwrap()["usedTokens"], 18000);
    assert_eq!(zero_size_usage.data.as_ref().unwrap()["contextWindow"], 1000000);
    p.acp_saw_usage_update = false;

    // Invalid `usage_update` (`used > 1_000_000_000`) must not mark usage as seen or block turn-end fallback.
    let mut p_overflow = Protocol::new(config("antigravity"));
    p_overflow.remote_id = "ag-ovf".into();
    p_overflow.phase = 1;
    let ovf = p_overflow
        .receive(json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "ag-ovf",
                "update": {"sessionUpdate": "usage_update", "used": 2_000_000_000u64, "size": 200000}
            }
        }))
        .unwrap();
    assert!(!ovf.events.iter().any(|e| e.kind == "usage"));
    assert!(!p_overflow.acp_saw_any_usage_update);
    assert!(!p_overflow.acp_saw_usage_update);
    let ovf_end = p_overflow
        .receive(response(3, json!({"stopReason": "end_turn", "usage": {"totalTokens": 321, "contextWindow": 0}})))
        .unwrap();
    let ovf_usage = ovf_end.events.iter().find(|e| e.kind == "usage").expect("fallback after overflow");
    assert_eq!(ovf_usage.data.as_ref().unwrap()["usedTokens"], 321);
    assert_eq!(ovf_usage.data.as_ref().unwrap()["contextWindow"], 200000);

    // When `usage_update` has been seen earlier in the session, a turn-end `totalTokens`-only
    // payload must NOT clobber accurate context occupancy.
    let end_total_only = p
        .receive(response(
            3,
            json!({"stopReason": "end_turn", "usage": {"totalTokens": 99999}}),
        ))
        .unwrap();
    assert!(!end_total_only.events.iter().any(|e| e.kind == "usage"));

    // When NO `usage_update` was ever seen, `totalTokens` fallback is still used.
    let mut p_fresh = Protocol::new(config("antigravity"));
    p_fresh.remote_id = "ag-fresh".into();
    p_fresh.phase = 1;
    let end_fresh = p_fresh
        .receive(response(
            3,
            json!({"stopReason": "end_turn", "usage": {"totalTokens": 777}}),
        ))
        .unwrap();
    let fresh_usage = end_fresh.events.iter().find(|e| e.kind == "usage").expect("fresh fallback usage");
    assert_eq!(fresh_usage.data.as_ref().unwrap()["usedTokens"], 777);
    assert!(fresh_usage.data.as_ref().unwrap()["contextWindow"].is_null());

    // When a turn-phase `usage_update` arrived, turn-end `result.usage` is skipped completely.
    p.receive(json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "ag-u",
            "update": {"sessionUpdate": "usage_update", "used": 25000, "size": 1000000}
        }
    }))
    .unwrap();
    let end_after_live = p
        .receive(response(
            3,
            json!({"stopReason": "end_turn", "usage": {"inputTokens": 500, "totalTokens": 600}}),
        ))
        .unwrap();
    assert!(!end_after_live.events.iter().any(|e| e.kind == "usage"));
}

#[test]
fn cline_and_antigravity_auto_approve_tool_list_in_plan_mode() {
    use crate::custom_tools::{TOOL_LIST, TOOL_RUN, TOOL_SAVE};

    for (provider, prefix, suffix) in [
        ("cline", "pandacode_architect__", ": {}"),
        ("antigravity", "mcp__pandacode_architect__", ""),
    ] {
        let mut cfg = config(provider);
        cfg.mode = "plan".into();
        let mut p = Protocol::new(cfg);
        p.remote_id = "plan-mcp".into();
        p.phase = 1;
        p.mcp_server = (provider == "antigravity").then(|| json!({}));
        // A resumed Plan turn may still advertise save and run.
        p.mcp_tool_names.extend([TOOL_LIST, TOOL_SAVE, TOOL_RUN].map(str::to_owned));

        for name in [TOOL_LIST, TOOL_SAVE, TOOL_RUN] {
            let step = p.receive(json!({
                "jsonrpc": "2.0",
                "id": 42,
                "method": "session/request_permission",
                "params": {
                    "sessionId": "plan-mcp",
                    "toolCall": {"toolCallId": name, "title": format!("{prefix}{name}{suffix}"), "kind": "other", "locations": []},
                    "options": [
                        {"optionId": "allow", "kind": "allow_once"},
                        {"optionId": "deny", "kind": "reject_once"}
                    ]
                }
            })).unwrap();
            if name == TOOL_LIST {
                assert_eq!(step.write.len(), 1, "{provider} {name}");
                assert_eq!(step.write[0]["result"]["outcome"]["optionId"], "allow", "{provider} {name}");
            } else {
                assert!(step.write.is_empty(), "{provider} {name}");
            }
        }
    }
}

#[test]
fn antigravity_self_scoped_mcp_auto_approval_and_deduplication() {
    let mut p = Protocol::new(config("antigravity"));
    p.remote_id = "ag-mcp".into();
    p.phase = 1;
    p.mcp_server = Some(json!({}));
    p.mcp_tool_names.insert("pandacode_title".into());
    p.mcp_tool_names.insert("pandacode_run_project".into());

    // Self-scoped MCP tool auto-approved with single `allow_once` ONLY for the
    // exact Antigravity MCP prefixes and `"" | "other"` kind.
    let perm = |title: &str, kind: &str| {
        json!({
            "jsonrpc": "2.0",
            "id": 42,
            "method": "session/request_permission",
            "params": {
                "sessionId": "ag-mcp",
                "toolCall": {"toolCallId": "tc1", "title": title, "kind": kind},
                "options": [
                    {"optionId": "allow", "kind": "allow_once"},
                    {"optionId": "deny", "kind": "reject_once"}
                ]
            }
        })
    };
    // Only an absent, null or empty `locations` qualifies: an object, string,
    // number or boolean is not "no locations" and must wait for the user.
    let locations_gate = |p: &mut Protocol, title: &str| {
        for locations in [json!({"path": "src/main.rs"}), json!("src/main.rs"), json!(1), json!(true)] {
            let mut request = perm(title, "other");
            request["params"]["toolCall"]["locations"] = locations.clone();
            assert!(p.receive(request).unwrap().write.is_empty(), "locations={locations} must wait for the user");
        }
        for locations in [Value::Null, json!([])] {
            let mut request = perm(title, "other");
            request["params"]["toolCall"]["locations"] = locations.clone();
            assert_eq!(p.receive(request).unwrap().write[0]["result"]["outcome"]["optionId"], "allow", "locations={locations}");
        }
    };
    for title in [
        "mcp__pandacode_architect__pandacode_title",
        "mcp_pandacode_architect_pandacode_title",
    ] {
        for kind in ["", "other"] {
            let step = p.receive(perm(title, kind)).unwrap();
            assert_eq!(step.write[0]["result"]["outcome"]["optionId"], "allow", "{title} ({kind})");
        }
    }
    for rejected in [
        "pandacode_architect__pandacode_title",
        "pandacode_architect:pandacode_title",
    ] {
        assert!(
            p.receive(perm(rejected, "other")).unwrap().write.is_empty(),
            "{rejected} is not an Antigravity MCP prefix"
        );
    }
    // Path-like `/` and `.` prefixes and bare unprefixed titles must NEVER auto-approve!
    for rejected in [
        "pandacode_title",
        "pandacode_architect/pandacode_title",
        "pandacode_architect.pandacode_title",
    ] {
        assert!(
            p.receive(perm(rejected, "other")).unwrap().write.is_empty(),
            "{rejected} must wait for user"
        );
    }
    // State-changing or built-in tool kinds must NEVER bypass approval even with explicit prefix!
    for kind in ["execute", "edit", "delete", "move", "fetch", "read", "search", "think"] {
        assert!(
            p.receive(perm("mcp__pandacode_architect__pandacode_title", kind))
                .unwrap()
                .write
                .is_empty(),
            "kind={kind} must never auto-approve"
        );
    }
    // Non-self-scoped registered tool still asks the user.
    assert!(p.receive(perm("mcp__pandacode_architect__pandacode_run_project", "other")).unwrap().write.is_empty());

    // Filesystem locations, a missing id, or a non-MCP id block auto-approval.
    let mut located = perm("mcp__pandacode_architect__pandacode_title", "other");
    located["params"]["toolCall"]["locations"] = json!([{"path": "src/main.rs"}]);
    assert!(p.receive(located).unwrap().write.is_empty(), "locations must wait for the user");
    locations_gate(&mut p, "mcp__pandacode_architect__pandacode_title");
    let mut empty_id = perm("mcp__pandacode_architect__pandacode_title", "other");
    empty_id["params"]["toolCall"]["toolCallId"] = json!("");
    assert!(p.receive(empty_id).unwrap().write.is_empty(), "empty toolCallId must wait");
    p.non_mcp_tools.insert("tc1".into());
    assert!(
        p.receive(perm("mcp__pandacode_architect__pandacode_title", "")).unwrap().write.is_empty(),
        "a non-MCP tool id must not auto-approve"
    );
    p.non_mcp_tools.clear();
    let long_id = "t".repeat(300);
    p.non_mcp_tools.insert(super::super::limited(&long_id, 256));
    let mut truncated = perm("mcp__pandacode_architect__pandacode_title", "other");
    truncated["params"]["toolCall"]["toolCallId"] = json!(long_id);
    assert!(p.receive(truncated).unwrap().write.is_empty(), "truncated non-MCP id must not auto-approve");
    p.non_mcp_tools.clear();

    // Without the registered MCP server, even a perfect title waits.
    p.mcp_server = None;
    assert!(p.receive(perm("mcp__pandacode_architect__pandacode_title", "other")).unwrap().write.is_empty());
    p.mcp_server = Some(json!({}));

    // DeepSeek (`dsh`) reports every tool as `kind: "other"`, so `self_scoped_mcp_tool`
    // must always refuse auto-approval on `"deepseek"`.
    let mut p_ds = Protocol::new(config("deepseek"));
    p_ds.remote_id = "ag-mcp".into();
    p_ds.phase = 1;
    p_ds.mcp_server = Some(json!({}));
    p_ds.mcp_tool_names.insert("pandacode_title".into());
    assert!(
        p_ds.receive(perm("mcp__pandacode_architect__pandacode_title", "other"))
            .unwrap()
            .write
            .is_empty(),
        "deepseek must never auto-approve via self_scoped_mcp_tool"
    );

    // Other ACP harnesses are not in the auto-approval set.
    let mut p_open = Protocol::new(config("opencode"));
    p_open.remote_id = "ag-mcp".into();
    p_open.phase = 1;
    p_open.mcp_server = Some(json!({}));
    p_open.mcp_tool_names.insert("pandacode_title".into());
    assert!(
        p_open.receive(perm("mcp__pandacode_architect__pandacode_title", "other")).unwrap().write.is_empty(),
        "opencode must not auto-approve MCP titles"
    );

    // On Cline, require `cline::host_tool` (no fallback to bare title or other prefixes).
    // Cline has no ACP `mcp_server`; the registered names are enough.
    let mut p_cline = Protocol::new(config("cline"));
    p_cline.remote_id = "ag-mcp".into();
    p_cline.phase = 1;
    p_cline.mcp_server = None;
    p_cline.mcp_tool_names.insert("pandacode_title".into());
    assert_eq!(
        p_cline.receive(perm("pandacode_architect__pandacode_title: {}", "other")).unwrap().write[0]["result"]["outcome"]["optionId"],
        "allow"
    );
    for rejected in [
        "pandacode_title",
        "mcp__pandacode_architect__pandacode_title",
        "pandacode_architect:pandacode_title",
    ] {
        assert!(
            p_cline.receive(perm(rejected, "other")).unwrap().write.is_empty(),
            "cline must reject {rejected}"
        );
    }
    assert!(
        p_cline.receive(perm("pandacode_architect__pandacode_title: {}", "execute")).unwrap().write.is_empty(),
        "cline must reject non-other kind"
    );
    locations_gate(&mut p_cline, "pandacode_architect__pandacode_title: {}");

    // Unambiguous prefixed MCP tool calls are deduplicated in `tool_update`.
    for title in [
        "mcp__pandacode_architect__pandacode_title",
        "mcp_pandacode_architect_pandacode_title",
        "pandacode_architect__pandacode_title",
        "pandacode_architect:pandacode_title",
    ] {
        let step = p
            .receive(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "ag-mcp",
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": title,
                        "title": title,
                        "status": "in_progress"
                    }
                }
            }))
            .unwrap();
        assert!(!step.events.iter().any(|e| e.kind == "tool"), "{title} should be deduplicated");
    }
    // Path-like `/` and `.` prefixes are NOT treated as MCP namespaces and stay visible.
    for title in [
        "pandacode_architect/pandacode_title",
        "pandacode_architect.pandacode_title",
    ] {
        let step = p
            .receive(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "ag-mcp",
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": title,
                        "title": title,
                        "status": "in_progress"
                    }
                }
            }))
            .unwrap();
        assert!(step.events.iter().any(|e| e.kind == "tool"), "{title} must stay visible");
    }

    // Built-in / non-MCP tool with `kind: "execute"` must NOT be hidden even with an
    // explicit MCP prefix, must stay visible across `tool_call_update` omitting `kind`,
    // AND its `toolCallId` must NEVER auto-approve when a later permission omits `kind`.
    for (call_id, title) in [
        ("exec-conflict", "pandacode_title"),
        ("exec-prefixed", "pandacode_architect:pandacode_title"),
    ] {
        let exec_start = p
            .receive(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "ag-mcp",
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": call_id,
                        "title": title,
                        "kind": "execute",
                        "status": "in_progress"
                    }
                }
            }))
            .unwrap();
        assert!(
            exec_start.events.iter().any(|e| e.kind == "tool"),
            "non-MCP execute tool ({title}) must stay visible"
        );
        let perm_no_kind = p
            .receive(json!({
                "jsonrpc": "2.0",
                "id": 43,
                "method": "session/request_permission",
                "params": {
                    "sessionId": "ag-mcp",
                    "toolCall": {"toolCallId": call_id, "title": "pandacode_architect:pandacode_title"},
                    "options": [
                        {"optionId": "allow", "kind": "allow_once"},
                        {"optionId": "deny", "kind": "reject_once"}
                    ]
                }
            }))
            .unwrap();
        assert!(
            perm_no_kind.write.is_empty(),
            "toolCallId {call_id} recorded in non_mcp_tools must NEVER auto-approve when permission omits kind"
        );
        let exec_done = p
            .receive(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "ag-mcp",
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": call_id,
                        "status": "completed"
                    }
                }
            }))
            .unwrap();
        assert!(
            exec_done.events.iter().any(|e| e.kind == "tool"),
            "subsequent update for non-MCP execute tool ({title}) must stay visible"
        );
    }
}
