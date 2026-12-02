use super::*;

#[test]
fn only_claude_standard_runs_wait_for_an_edit_approval() {
    // Standard is saved as "ask" (`storage::valid_mode`); Claude launches it as `default`.
    for provider in ["claude", "glm", "mimo", "alibaba"] {
        assert!(edits_wait_for_approval(provider, "ask"), "{provider}");
        for mode in ["auto", "review", "plan", "full"] {
            assert!(!edits_wait_for_approval(provider, mode), "{provider} {mode}");
        }
        // Only a mode known to wait counts: an unknown or empty one never does.
        for mode in ["standard", "default", ""] {
            assert!(!edits_wait_for_approval(provider, mode), "{provider} {mode:?}");
        }
    }
    // Codex applies workspace edits without asking even in Standard; ACP agents vary.
    for provider in ["codex", "kimi", "opencode", "pi", "grok", "devin", "zcode"] {
        assert!(!edits_wait_for_approval(provider, "ask"), "{provider}");
    }
}

#[test]
fn instruction_is_one_wording_and_only_waiting_turns_get_the_note() {
    // The cached instruction always asks for the handshake around native edits too: correct
    // in Accept edits / Full access, where a write can land before its event arrives.
    let text = instruction();
    assert!(text.starts_with("\n\nFile change tracking:"));
    assert!(text.contains("native editing tools, shell commands, or scripts"));
    assert!(text.contains("captureId") && text.contains("begin") && text.contains("complete"));
    assert!(!text.contains("tracked automatically"));
    // Standard approvals: the turn's message says native edits are tracked automatically.
    for provider in ["claude", "glm", "mimo", "alibaba", "codex", "kimi", "opencode"] {
        for mode in ["ask", "auto", "review", "plan", "full"] {
            let note = turn_note(edits_wait_for_approval(provider, mode));
            let waits = matches!(provider, "claude" | "glm" | "mimo" | "alibaba") && mode == "ask";
            assert_eq!(note.is_some(), waits, "{provider} {mode}");
        }
    }
    let note = turn_note(true).unwrap();
    assert!(note.contains("tracked automatically") && note.contains("shell commands or scripts") && note.contains("pandacode_track_files"));
    assert!(note.starts_with("\n\n") && !note.trim().contains('\n'), "one line");
    assert!(note.len() < 200, "{} B", note.len());
    eprintln!("change tracking: system instruction {} B (every mode), per-turn note {} B (Standard only)", text.len(), note.len());
}

#[test]
fn a_managed_policy_file_means_the_approval_wait_is_not_relied_on() {
    let settings = Settings::new();
    let managed = settings.base.join("managed-settings.json");
    assert!(managed_settings_may_allow(None), "unknown policy location fails closed");
    assert!(!managed_settings_may_allow(Some(&managed)), "absent");
    std::fs::write(&managed, "{}").unwrap();
    assert!(managed_settings_may_allow(Some(&managed)), "present, even without rules");
    std::fs::write(&managed, "not json").unwrap();
    assert!(managed_settings_may_allow(Some(&managed)), "unparseable");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let locked = settings.base.join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let unreadable = managed_settings_may_allow(Some(&locked.join("managed-settings.json")));
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(unreadable, "presence cannot be checked");
    }
}

#[test]
fn a_managed_drop_in_directory_requires_the_tracking_handshake() {
    let settings = Settings::new();
    let managed = settings.base.join("managed-settings.json");
    let drop_ins = settings.base.join("managed-settings.d");
    let config = crate::providers::RunConfig {
        mode: "ask".into(),
        ..crate::providers::tests::config("glm")
    };
    let waits = || {
        edits_wait_for_run_using(&config, |config| {
            claude_allows_edits_with(
                config,
                || false,
                || None,
                || managed_settings_may_allow(Some(&managed)),
                || panic!("relay config"),
            )
        })
    };
    assert!(waits(), "no managed policy");
    std::fs::create_dir(&drop_ins).unwrap();
    assert!(
        !waits(),
        "even an empty drop-in directory requires the handshake"
    );
    std::fs::write(
        drop_ins.join("edits.json"),
        r#"{"permissions":{"allow":["Edit"]}}"#,
    )
    .unwrap();
    assert!(!waits(), "drop-in policy present");
}

#[test]
fn managed_policy_stat_errors_fail_closed_on_every_platform() {
    for kind in [
        std::io::ErrorKind::PermissionDenied,
        std::io::ErrorKind::NotADirectory,
        std::io::ErrorKind::Other,
    ] {
        let config = crate::providers::tests::config("glm");
        let allows = || managed_path_may_allow_with(|| Err(std::io::Error::from(kind)));
        assert!(
            claude_allows_edits_with(&config, || false, || None, allows, || panic!("relay config")),
            "{kind:?}"
        );
    }
    assert!(!managed_path_may_allow_with(|| Err(
        std::io::ErrorKind::NotFound.into()
    )));
    assert!(managed_path_may_allow_with(|| Ok(())));
    assert!(windows_managed_settings_match_with(
        None,
        Some(r"C:\ProgramData".into()),
        |_| managed_path_may_allow_with(|| Err(std::io::ErrorKind::PermissionDenied.into())),
        |_, _| panic!("unreadable policy path already requires tracking"),
    ));
}

#[test]
fn windows_managed_policy_paths_and_registry_keys_are_checked_without_host_state() {
    let program_data = std::path::PathBuf::from(r"D:\Enterprise Data");
    let mut paths = Vec::new();
    let mut keys = Vec::new();
    assert!(!windows_managed_settings_match_with(
        None,
        Some(program_data.clone().into_os_string()),
        |path| {
            paths.push(path.to_owned());
            false
        },
        |root, path| {
            keys.push((root, path.to_owned()));
            2
        },
    ));
    let root = program_data.join("ClaudeCode");
    assert_eq!(
        paths,
        [
            windows_policy(r"C:\Program Files", "managed-settings.json"),
            windows_policy(r"C:\Program Files", "managed-settings.d"),
            root.join("managed-settings.json"),
            root.join("managed-settings.d"),
        ]
    );
    assert_eq!(
        keys,
        [
            (0x8000_0002, r"SOFTWARE\Policies\ClaudeCode".to_owned()),
            (0x8000_0001, r"SOFTWARE\Policies\ClaudeCode".to_owned()),
        ]
    );
    for present in &paths {
        assert!(
            windows_managed_settings_match_with(
                None,
                Some(program_data.clone().into_os_string()),
                |path| path == present,
                |_, _| 2,
            ),
            "{present:?}"
        );
    }
    for unknown in [None, Some(std::ffi::OsString::new())] {
        assert!(windows_managed_settings_match_with(
            None,
            unknown,
            |_| panic!("unknown PROGRAMDATA must fail closed"),
            |_, _| panic!("unknown PROGRAMDATA must fail closed")
        ));
    }
}

#[test]
fn windows_registry_presence_and_errors_require_native_edit_tracking() {
    for policy_root in [0x8000_0002, 0x8000_0001] {
        for status in [0, 5, 3, 87] {
            let config = crate::providers::RunConfig {
                mode: "ask".into(),
                ..crate::providers::tests::config("glm")
            };
            let allows = || {
                windows_managed_settings_match_with(
                    None,
                    Some(r"C:\ProgramData".into()),
                    |_| false,
                    |root, _| if root == policy_root { status } else { 2 },
                )
            };
            assert!(
                !edits_wait_for_run_using(&config, |config| claude_allows_edits_with(
                    config,
                    || false,
                    || None,
                    allows,
                    || panic!("relay config"),
                )),
                "root {policy_root:#x}, status {status}"
            );
        }
    }
}

#[test]
fn a_users_edit_allow_rule_means_the_approval_wait_is_not_relied_on() {
    // No settings, or settings without an edit rule: Standard edits wait for approval.
    assert!(!Settings::new().allows());
    assert!(!Settings::new().user("settings.json", r#"{"permissions":{"allow":["Bash(ls:*)","Read","mcp__x__y"],"deny":["Edit"]}}"#).allows());
    assert!(!Settings::new().user("settings.json", r#"{"model":"opus","permissions":{"defaultMode":"default"}}"#).allows());
    // An allow rule for any native edit tool, user or project level, skips the wait.
    for rule in ["Edit", "Write", "MultiEdit", "NotebookEdit", "Edit(*)", "Write(src/**)", " Edit ", "*"] {
        let text = format!(r#"{{"permissions":{{"allow":["Read",{}]}}}}"#, serde_json::json!(rule));
        for (user, name) in [(true, "settings.json"), (true, "settings.local.json"), (false, "settings.json"), (false, "settings.local.json")] {
            let settings = Settings::new();
            if user { settings.user(name, &text) } else { settings.project(name, &text) };
            assert!(settings.allows(), "{rule} in {name} (user {user})");
        }
    }
    // So does a default mode that never asks.
    assert!(Settings::new().user("settings.json", r#"{"permissions":{"defaultMode":"acceptEdits"}}"#).allows());
    // Anything unreadable or unexpected counts as an allow rule: the wait is never assumed.
    for text in ["not json", "", "[]", "null", r#"{"permissions":[]}"#, r#"{"permissions":{"allow":"Edit"}}"#, r#"{"permissions":{"allow":[{"tool":"Read"}]}}"#] {
        assert!(Settings::new().project("settings.local.json", text).allows(), "{text:?}");
    }
    let huge = format!(r#"{{"permissions":{{"allow":[]}},"pad":"{}"}}"#, "x".repeat(SETTINGS_LIMIT as usize));
    assert!(Settings::new().user("settings.json", huge).allows(), "oversized");
    let folder = Settings::new();
    std::fs::create_dir_all(folder.base.join("config/settings.json")).unwrap();
    assert!(folder.allows(), "a folder where a settings file belongs");
    // The run's message then carries no note: the cached handshake covers native edits too.
    let note = |allows: bool| turn_note(edits_wait_for_approval("claude", "ask") && !allows);
    assert!(note(false).is_some_and(|note| note.contains("tracked automatically")));
    assert!(note(true).is_none());
}

#[test]
fn relays_without_setting_files_and_other_harnesses_skip_the_settings_check() {
    // Non-Claude-family harnesses never check Claude settings or wait for edit approval.
    let codex = crate::providers::RunConfig { provider: "codex".into(), ..crate::providers::tests::config("claude") };
    assert!(!claude_allows_edits(&codex));
    assert!(!edits_wait_for_run(&codex));
    // GLM, MiMo and Alibaba ignore user/project/local settings files, but still inherit
    // enterprise managed-settings.json if present on this host.
    let host_managed = host_managed_settings_may_allow();
    for provider in ["glm", "mimo", "alibaba"] {
        let config = crate::providers::RunConfig { mode: "ask".into(), ..crate::providers::tests::config(provider) };
        assert_eq!(claude_allows_edits(&config), host_managed, "{provider}");
        assert_eq!(edits_wait_for_run(&config), !host_managed, "{provider}");
    }
}

#[test]
fn claude_family_relays_respect_connections_and_managed_settings_but_ignore_user_settings() {
    let with_allow_rule = Settings::new();
    with_allow_rule
        .user("settings.json", r#"{"permissions":{"allow":["Edit"]}}"#)
        .project("settings.json", r#"{"permissions":{"allow":["Write"]}}"#);
    let absent_managed = with_allow_rule.base.join("absent-managed-settings.json");
    let present_managed = with_allow_rule.base.join("managed-settings.json");
    std::fs::write(&present_managed, "{}").unwrap();

    let config_dir = with_allow_rule.base.join("config");
    let project_dir = with_allow_rule.base.join("project");

    for provider in ["glm", "mimo", "alibaba"] {
        let config = crate::providers::RunConfig {
            mode: "ask".into(),
            cwd: project_dir.clone(),
            ..crate::providers::tests::config(provider)
        };
        // Neither named connection nor managed settings: relays skip user/project settings
        // (and never query claude_config_dir), even when an Edit allow rule is present there.
        assert!(
            !claude_allows_edits_with(&config, || false, || None, || managed_settings_may_allow(Some(&absent_managed)), || panic!("relays must not read claude_config_dir")),
            "{provider} without connection or managed settings"
        );
        assert!(
            edits_wait_for_run_using(&config, |c| claude_allows_edits_with(c, || false, || None, || managed_settings_may_allow(Some(&absent_managed)), || Some(config_dir.clone()))),
            "{provider} waits when neither connection nor managed settings apply"
        );
        // A named connection may pass --allowedTools or another config folder: do not rely on the wait.
        assert!(
            claude_allows_edits_with(&config, || true, || None, || managed_settings_may_allow(Some(&absent_managed)), || panic!("connection short-circuits before config dir")),
            "{provider} with named connection"
        );
        assert!(
            !edits_wait_for_run_using(&config, |c| claude_allows_edits_with(c, || true, || None, || managed_settings_may_allow(Some(&absent_managed)), || None)),
            "{provider} does not wait with named connection"
        );
        // Enterprise managed-settings.json still applies even with --setting-sources "".
        assert!(
            claude_allows_edits_with(&config, || false, || None, || managed_settings_may_allow(Some(&present_managed)), || panic!("managed settings short-circuit before config dir")),
            "{provider} with managed settings"
        );
        assert!(
            !edits_wait_for_run_using(&config, |c| claude_allows_edits_with(c, || false, || None, || managed_settings_may_allow(Some(&present_managed)), || None)),
            "{provider} does not wait with managed settings"
        );
    }

    // Plain `claude` still checks claude_config_dir / project settings when no connection or
    // managed policy applies, and treats an unknown config dir as allowing.
    let claude = crate::providers::RunConfig {
        mode: "ask".into(),
        cwd: project_dir,
        ..crate::providers::tests::config("claude")
    };
    assert!(claude_allows_edits_with(&claude, || false, || None, || managed_settings_may_allow(Some(&absent_managed)), || Some(config_dir.clone())));
    assert!(!edits_wait_for_run_using(&claude, |c| claude_allows_edits_with(c, || false, || None, || managed_settings_may_allow(Some(&absent_managed)), || Some(config_dir.clone()))));
    assert!(claude_allows_edits_with(&claude, || false, || None, || managed_settings_may_allow(Some(&absent_managed)), || None));
    let clean = Settings::new();
    let claude_clean = crate::providers::RunConfig {
        mode: "ask".into(),
        cwd: clean.base.join("project"),
        ..crate::providers::tests::config("claude")
    };
    assert!(!claude_allows_edits_with(&claude_clean, || false, || None, || managed_settings_may_allow(Some(&absent_managed)), || Some(clean.base.join("config"))));
    assert!(edits_wait_for_run_using(&claude_clean, |c| claude_allows_edits_with(c, || false, || None, || managed_settings_may_allow(Some(&absent_managed)), || Some(clean.base.join("config")))));

    // Non-Claude-family harnesses short-circuit before connection/managed/config checks.
    let codex = crate::providers::RunConfig {
        mode: "ask".into(),
        ..crate::providers::tests::config("codex")
    };
    assert!(!claude_allows_edits_with(
        &codex,
        || panic!("non-Claude harnesses must not check connections"),
        || panic!("non-Claude harnesses must not check pools"),
        || panic!("non-Claude harnesses must not check managed settings"),
        || panic!("non-Claude harnesses must not check claude_config_dir"),
    ));
}

#[test]
fn windows_program_files_are_joined_deduplicated_and_probed_by_the_production_matcher() {
    use std::ffi::OsString;
    let data = r"D:\Enterprise Data";
    let default = r"C:\Program Files";
    for (program_files, roots) in [
        (Some(OsString::from(r"D:\Apps")), vec![default, r"D:\Apps", data]),
        (Some(OsString::from(default)), vec![default, data]),
        (Some(OsString::new()), vec![default, data]),
        (None, vec![default, data]),
    ] {
        let (mut paths, mut keys) = (Vec::new(), Vec::new());
        let label = format!("{program_files:?}");
        assert!(!windows_managed_settings_match_with(
            program_files.clone(),
            Some(OsString::from(data)),
            |path| {
                paths.push(path.to_owned());
                false
            },
            |root, path| {
                keys.push((root, path.to_owned()));
                2
            },
        ), "{label}");
        let expected: Vec<PathBuf> = roots.iter()
            .flat_map(|root| [windows_policy(root, "managed-settings.json"), windows_policy(root, "managed-settings.d")])
            .collect();
        assert_eq!(paths, expected, "{label}");
        assert_eq!(keys, [(0x8000_0002, r"SOFTWARE\Policies\ClaudeCode".to_owned()), (0x8000_0001, r"SOFTWARE\Policies\ClaudeCode".to_owned())]);
        // Each probed file or drop-in directory alone requires tracking.
        for present in &expected {
            assert!(windows_managed_settings_match_with(program_files.clone(), Some(OsString::from(data)),
                |path| path == present.as_path(), |_, _| 2), "{label} {present:?}");
        }
        // Registry presence or any error other than not-found fails closed.
        for status in [0, 5, 87] {
            assert!(windows_managed_settings_match_with(program_files.clone(), Some(OsString::from(data)),
                |_| false, |_, _| status), "{label} status {status}");
        }
        // Missing PROGRAMDATA is an unknown legacy location: fail closed without probing.
        for unknown in [None, Some(OsString::new())] {
            assert!(windows_managed_settings_match_with(program_files.clone(), unknown,
                |_| panic!("no policy root"), |_, _| panic!("no policy root")), "{label}");
        }
    }
}

#[test]
fn managed_drop_in_directories_with_too_many_entries_fail_closed() {
    let settings = Settings::new();
    let drop_ins = settings.base.join("managed-settings.d");
    std::fs::create_dir(&drop_ins).unwrap();
    for index in 0..256 {
        std::fs::write(drop_ins.join(format!("note-{index}.txt")), "").unwrap();
    }
    assert!(!settings_drop_ins_restrict_reads(&drop_ins), "256 entries are walked");
    std::fs::write(drop_ins.join("note-256.txt"), "").unwrap();
    assert!(settings_drop_ins_restrict_reads(&drop_ins), "more than 256 entries fail closed");
}

#[test]
fn an_empty_claude_config_dir_is_unknown_and_fails_closed() {
    let cwd = std::env::temp_dir().join("pandacode-empty-config-dir");
    let empty = [("CLAUDE_CONFIG_DIR".to_owned(), String::new())];
    assert_eq!(resolve_claude_config_dir_env(&empty, &cwd, false), None);
    let later_empty = [("CLAUDE_CONFIG_DIR".to_owned(), "custom".to_owned()), ("CLAUDE_CONFIG_DIR".to_owned(), String::new())];
    assert_eq!(resolve_claude_config_dir_env(&later_empty, &cwd, false), None, "the last value wins");
    assert_eq!(resolve_claude_config_dir_env(&later_empty[..1], &cwd, false), Some(cwd.join("custom")));
    let config = crate::providers::RunConfig { mode: "ask".into(), cwd: cwd.clone(), ..crate::providers::tests::config("claude") };
    let allows = |config: &crate::providers::RunConfig| claude_allows_edits_with(config, || false, || None, || false,
        || resolve_claude_config_dir_env(&empty, &config.cwd, false));
    assert!(allows(&config));
    assert!(!edits_wait_for_run_using(&config, allows));
    assert!(claude_restricts_reads_with("claude", &cwd, || [Ok(None)], || false,
        |_| resolve_claude_config_dir_env(&empty, &cwd, false)));
}

#[test]
fn edit_allow_rules_cover_ancestors_up_to_the_git_root() {
    let settings = Settings::new();
    let (config, project) = (settings.base.join("config"), settings.base.join("project"));
    let nested = project.join("src/nested");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::create_dir(project.join(".git")).unwrap();
    assert!(!edit_allow_rules(&config, &nested));
    settings.project("settings.json", r#"{"permissions":{"allow":["Edit"]}}"#);
    assert!(edit_allow_rules(&config, &nested), "ancestor up to the .git root");
    let run = crate::providers::RunConfig { mode: "ask".into(), cwd: nested.clone(), ..crate::providers::tests::config("claude") };
    assert!(!edits_wait_for_run_using(&run, |c| claude_allows_edits_with(c, || false, || None, || false, || Some(config.clone()))));
    std::fs::create_dir(nested.join(".git")).unwrap();
    assert!(!edit_allow_rules(&config, &nested), "the walk stops at the nearest root");
    std::fs::remove_dir(nested.join(".git")).unwrap();
    // The active config folder doubling as a project folder is read once and still counts.
    assert!(edit_allow_rules(&project.join(".claude"), &nested));
}

#[test]
fn linked_worktrees_inherit_main_checkout_local_edit_allow_rules() {
    for relative in [false, true] {
        let settings = Settings::new();
        let (main, worktree, _) = linked_checkout(&settings, false, relative);
        let config = settings.base.join("config");
        // A shared settings.json is not inherited from the main checkout.
        std::fs::write(main.join(".claude/settings.json"), r#"{"permissions":{"allow":["Edit"]}}"#).unwrap();
        assert!(edit_allow_rules(&config, &main));
        assert!(!edit_allow_rules(&config, &worktree), "relative={relative}");
        std::fs::write(main.join(".claude/settings.local.json"), r#"{"permissions":{"allow":["Write(src/**)"]}}"#).unwrap();
        assert!(edit_allow_rules(&config, &worktree), "relative={relative}");
        let run = crate::providers::RunConfig { mode: "ask".into(), cwd: worktree.clone(), ..crate::providers::tests::config("claude") };
        assert!(!edits_wait_for_run_using(&run, |c| claude_allows_edits_with(c, || false, || None, || false, || Some(config.clone()))));
    }
}

#[test]
fn unreadable_worktree_metadata_fails_closed_for_edit_allow_rules() {
    let settings = Settings::new();
    let (_, worktree, gitdir) = linked_checkout(&settings, false, false);
    let config = settings.base.join("config");
    assert!(!edit_allow_rules(&config, &worktree));
    std::fs::remove_dir_all(&gitdir).unwrap();
    assert!(edit_allow_rules(&config, &worktree), "missing gitdir");
    std::fs::write(worktree.join(".git"), "not a gitfile\n").unwrap();
    assert!(edit_allow_rules(&config, &worktree), "invalid gitfile");
    std::fs::remove_file(worktree.join(".git")).unwrap();
    std::fs::create_dir(worktree.join(".git")).unwrap();
    assert!(!edit_allow_rules(&config, &worktree), "an ordinary repository is clean");
}
