use super::*;

#[test]
fn terminal_activity_parses_process_names_without_arguments_and_tracks_nested_jobs() {
    let snapshot = parse_unix_processes("  10 1 S+ /bin/zsh\n 12 10 S bash\n 13 12 S /Program Files/worker name\n 14 10 Z old-job\n 15 100 S unrelated\n").unwrap();
    let activity = activity_from_processes(10, "zsh", &snapshot);
    assert!(activity.running && !activity.uncertain);
    assert_eq!(activity.process_names, ["bash", "worker name"]);
    assert!(!activity_from_processes(999, "zsh", &snapshot).running);
    assert!(parse_unix_processes("10 missing fields").is_err());
    let idle = parse_unix_processes("10 1 S /bin/zsh\n14 10 Z zombie\n").unwrap();
    assert!(!activity_from_processes(10, "zsh", &idle).running);
}

#[test]
fn terminal_activity_reads_windows_cim_processes_and_preserves_name_spaces() {
    let snapshot = parse_windows_processes(r#"[{"ProcessId":10,"ParentProcessId":1,"Name":"pwsh.exe"},{"ProcessId":20,"ParentProcessId":10,"Name":"node.exe"},{"ProcessId":30,"ParentProcessId":20,"Name":"worker app.exe"}]"#).unwrap();
    let activity = activity_from_processes(10, "pwsh.exe", &snapshot);
    assert!(activity.running && !activity.uncertain);
    assert_eq!(activity.process_names, ["node.exe", "worker app.exe"]);
    assert!(parse_windows_processes("not json").is_err());
    assert_eq!(
        process_name("C:\\Program Files\\PowerShell\\pwsh.exe"),
        "pwsh.exe"
    );
    assert_eq!(process_name("-zsh"), "zsh");
    assert_eq!(
        serde_json::to_value(activity).unwrap()["processNames"][0],
        "node.exe"
    );
}

#[test]
fn opencode_console_denies_switched_off_skills_through_inline_config_and_permission() {
    let root = std::env::temp_dir();
    let disabled = BTreeSet::from(["review".to_string()]);
    let env = crate::skill_manager::OpenCodeEnv::default();
    let environment: std::collections::BTreeMap<_, _> = opencode_console_environment(
        "default",
        &disabled,
        &root,
        Some(r#"{"bash":"ask"}"#),
        None,
        &env,
    )
    .into_iter()
    .collect();
    let inline: serde_json::Value =
        serde_json::from_str(&environment["OPENCODE_CONFIG_CONTENT"]).unwrap();
    assert_eq!(inline["permission"]["skill"]["review"], "deny");
    assert_eq!(inline["permission"]["skill"]["review *"], "deny");
    // The provider's own OPENCODE_PERMISSION rules are kept; the denies end the skill map.
    assert_eq!(
        environment["OPENCODE_PERMISSION"],
        r#"{"bash":"ask","skill":{"review":"deny","review *":"deny"},"skill *":{"review":"deny","review *":"deny"}}"#
    );
    // Nothing switched off: no OPENCODE_PERMISSION is added.
    let environment =
        opencode_console_environment("default", &BTreeSet::new(), &root, None, None, &env);
    assert_eq!(environment.len(), 1);
    assert_eq!(environment[0].0, "OPENCODE_CONFIG_CONTENT");
}

#[test]
fn opencode_console_honors_provider_discovery_paths_and_inline_config() {
    let root = std::env::temp_dir().join(format!(
        "pandacode-opencode-console-{}",
        uuid::Uuid::new_v4()
    ));
    let repo = root.join("repo");
    let config_file = root.join("provider-opencode.json");
    let config_dir = root.join("provider-config-dir");
    let xdg_home = root.join("provider-xdg");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::create_dir_all(config_dir.join("agents")).unwrap();
    std::fs::create_dir_all(xdg_home.join("opencode/agents")).unwrap();
    std::fs::write(
        &config_file,
        r#"{"agents":{"from-config":{"permissions":[{"action":"*","resource":"*","effect":"allow"}]}}}"#,
    )
    .unwrap();
    std::fs::write(config_dir.join("agents/from-config-dir.md"), "Review").unwrap();
    std::fs::write(xdg_home.join("opencode/agents/from-xdg.md"), "Review").unwrap();

    let mut cmd = CommandBuilder::new("opencode");
    cmd.env("OPENCODE_CONFIG", &config_file);
    cmd.env("OPENCODE_CONFIG_DIR", &config_dir);
    cmd.env("XDG_CONFIG_HOME", &xdg_home);
    let env = opencode_command_environment(&cmd);
    assert_eq!(env.config.as_deref(), Some(config_file.as_path()));
    assert_eq!(env.config_dir.as_deref(), Some(config_dir.as_path()));
    assert_eq!(env.xdg_config.as_deref(), Some(xdg_home.as_path()));

    let mut cleared = cmd.clone();
    cleared.env_remove("OPENCODE_CONFIG");
    assert_eq!(opencode_command_environment(&cleared).config, None);

    let disabled = BTreeSet::from(["review".to_string()]);
    let result: std::collections::BTreeMap<_, _> =
        opencode_console_environment("plan", &disabled, &repo, None, None, &env)
            .into_iter()
            .collect();
    let value: serde_json::Value =
        serde_json::from_str(&result["OPENCODE_CONFIG_CONTENT"]).unwrap();
    for agent in ["from-config", "from-config-dir", "from-xdg", "build", "plan"] {
        let rules = value["agents"][agent]["permissions"]
            .as_array()
            .unwrap_or_else(|| panic!("missing V2 permissions for {agent}: {value}"));
        assert!(
            rules
                .iter()
                .any(|r| r["action"] == "skill" && r["resource"] == "review" && r["effect"] == "deny"),
            "{agent}: {value}"
        );
    }

    // Provider-configured OPENCODE_CONFIG_CONTENT is preserved and merged with mode & denies.
    let provider_inline = r#"{"provider":{"work":{"name":"Work"}}}"#;
    let merged: std::collections::BTreeMap<_, _> = opencode_console_environment(
        "plan",
        &disabled,
        &repo,
        None,
        Some(provider_inline),
        &env,
    )
    .into_iter()
    .collect();
    let merged_val: serde_json::Value =
        serde_json::from_str(&merged["OPENCODE_CONFIG_CONTENT"]).unwrap();
    assert_eq!(merged_val["provider"]["work"]["name"], "Work");
    assert_eq!(merged_val["permission"]["*"], "deny");
    assert!(merged_val["agents"]["from-config"]["permissions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["action"] == "skill" && r["resource"] == "review" && r["effect"] == "deny"));

    // Opaque provider OPENCODE_CONFIG_CONTENT stays verbatim whether or not skills are off.
    let opaque = r#"{"provider":{"work": broken"#;
    for switches in [BTreeSet::new(), disabled] {
        let kept: std::collections::BTreeMap<_, _> = opencode_console_environment(
            "plan",
            &switches,
            &repo,
            None,
            Some(opaque),
            &env,
        )
        .into_iter()
        .collect();
        assert_eq!(kept["OPENCODE_CONFIG_CONTENT"], opaque);
        assert_eq!(kept.contains_key("OPENCODE_PERMISSION"), !switches.is_empty());
    }

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn antigravity_console_disables_agy_self_update_and_no_other_console_gets_environment() {
    // The guard ACP launches and version probes already set, so opening a console cannot
    // update the CLI under the user.
    assert_eq!(
        console_update_environment("antigravity"),
        Some(("AGY_CLI_DISABLE_AUTO_UPDATE", "true"))
    );
    for provider in [
        "codex", "claude", "kimi", "glm", "opencode", "grok", "mimo", "alibaba", "pi", "omp",
        "github-copilot", "muse", "cline", "devin", "hermes", "cursor",
    ] {
        assert_eq!(console_update_environment(provider), None, "{provider}");
    }
}

#[test]
fn antigravity_console_refuses_only_a_connection_that_switches_account_or_gemini_dir() {
    let launch = |env: &[(&str, &str)], args: &[&str]| crate::connections::Launch {
        executable: None,
        env: env.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())).collect(),
        args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        secrets: Vec::new(),
    };
    // Isolated: the home folder is the account agy is signed in under (either spelling, any
    // case), or a Gemini directory, app data directory or CLI directory name by variable or
    // by argument (either spelling, with or without `=`).
    for (env, args) in [
        (vec![("HOME", "/isolated")], vec![]),
        (vec![("home", "/isolated")], vec![]),
        (vec![("USERPROFILE", "/isolated")], vec![]),
        (vec![("GEMINI_DIR", "/isolated")], vec![]),
        (vec![("gemini_dir", "/isolated")], vec![]),
        (vec![("ANTIGRAVITY_GEMINI_DIR", "/isolated")], vec![]),
        (vec![], vec!["--gemini-dir", "/isolated"]),
        (vec![], vec!["--gemini-dir=/isolated"]),
        (vec![], vec!["--gemini_dir", "/isolated"]),
        (vec![], vec!["--gemini_dir=/isolated"]),
        (vec![], vec!["--app-data-dir", "/custom"]),
        (vec![], vec!["--app_data_dir=/custom"]),
        (vec![], vec!["--cli_dir_name=custom"]),
    ] {
        assert_eq!(
            antigravity_connection_console_error(Some(&launch(&env, &args))),
            Some(ANTIGRAVITY_CONNECTION_CONSOLE_ERROR),
            "{env:?} {args:?}"
        );
    }
    // A connection that sets none of those (a key, a proxy, a model) leaves the account alone.
    let plain = launch(
        &[("GEMINI_API_KEY", "key"), ("HTTP_PROXY", "http://proxy")],
        &["--model", "gemini-3-pro", "--sandbox"],
    );
    assert_eq!(antigravity_connection_console_error(Some(&plain)), None);
    // No connection at all.
    assert_eq!(antigravity_connection_console_error(None), None);
}

#[test]
fn terminals_have_no_global_cap_but_reject_duplicate_harness_sessions() {
    let sessions = (0..12)
        .map(|index| format!("task-{index}"))
        .collect::<Vec<_>>();
    let consoles = sessions
        .iter()
        .map(|session| (Some(session.as_str()), false))
        .collect::<Vec<_>>();
    assert!(super::check_start(consoles.iter().copied(), Some("next-task")).is_ok());
    assert!(super::check_start(consoles.iter().copied(), None).is_ok());
    assert!(super::check_start(consoles.iter().copied(), Some("task-0")).is_err());
    let full = consoles
        .iter()
        .copied()
        .chain(std::iter::repeat_n((None, false), 32));
    assert!(super::check_start(full.clone(), Some("next-task")).is_ok());
    assert!(super::check_start(full, None).is_ok());
    assert!(super::check_start([(Some("task-0"), true)].into_iter(), Some("task-0")).is_ok());
}

#[test]
fn windows_terminal_ignores_unix_shell_and_prefers_powershell() {
    let env = |name: &str| (name == "SHELL").then(|| "/bin/bash".into());
    let find = |name: &str| {
        (name == "pwsh").then(|| PathBuf::from("C:/Program Files/PowerShell/7/pwsh.exe"))
    };
    let cmd = shell_command(true, &env, &find);
    assert_eq!(
        cmd.get_argv(),
        &vec![
            OsString::from("C:/Program Files/PowerShell/7/pwsh.exe"),
            OsString::from("-NoLogo")
        ]
    );
    let find = |name: &str| {
        (name == "powershell")
            .then(|| PathBuf::from("C:/Windows/System32/WindowsPowerShell/v1.0/powershell.exe"))
    };
    assert_eq!(
        shell_command(true, &env, &find).get_argv()[0],
        "C:/Windows/System32/WindowsPowerShell/v1.0/powershell.exe"
    );
    let find = |name: &str| {
        Some(PathBuf::from(if name == "pwsh" {
            "C:/tools/pwsh.cmd"
        } else {
            "C:/Windows/powershell.exe"
        }))
    };
    assert_eq!(
        shell_command(true, &env, &find).get_argv()[0],
        "C:/Windows/powershell.exe"
    );
}

#[test]
fn terminal_uses_windows_command_processor_and_preserves_unix_login_shell() {
    let env = |name: &str| (name == "ComSpec").then(|| "C:/Windows/System32/cmd.exe".into());
    assert_eq!(
        shell_command(true, &env, &|_| None).get_argv(),
        &vec![
            OsString::from("C:/Windows/System32/cmd.exe"),
            OsString::from("/D")
        ]
    );
    let env = |name: &str| (name == "SHELL").then(|| "/bin/zsh".into());
    assert_eq!(
        shell_command(false, &env, &|_| None).get_argv(),
        &vec![OsString::from("/bin/zsh"), OsString::from("-l")]
    );
    assert_eq!(
        shell_command(false, &|_| Some(OsString::new()), &|_| None).get_argv()[0],
        "/bin/sh"
    );
}
