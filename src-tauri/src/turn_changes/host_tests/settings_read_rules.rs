use super::*;

#[test]
fn claude_read_and_explore_denials_and_ask_rules_withhold_explore() {
    for kind in ["deny", "ask"] {
        for rule in ["Read(restricted/customer.csv)", "Grep(restricted/**)", "Glob(src/**)",
            "Read", "*", "mcp__pandacode_architect__pandacode_explore",
            "mcp__pandacode_architect__pandacode_explore(src/**)", "mcp__pandacode_architect__*", "  Read (file)  ",
            "Read*", "R*", "*Read*", "Gr*", "Gl*", "mcp__*", "mcp__pandacode_architect",
            "mcp__pandacode_architect*", "mcp__pandacode_architect__pandacode_*"] {
            for file in SETTINGS_FILES {
                for user in [true, false] {
                    let settings = Settings::new();
                    let text = json!({"permissions":{kind:[rule]}}).to_string();
                    if user { settings.user(file, text); } else { settings.project(file, text); }
                    assert!(restricts_reads(&settings, "claude", None), "{kind} {rule} {file} user={user}");
                }
            }
        }
    }
}

#[test]
fn unrelated_permissions_and_absent_settings_leave_explore_available() {
    let settings = Settings::new();
    assert!(!restricts_reads(&settings, "claude", None));
    for value in [json!({}), json!({"permissions":{}}), json!({"permissions":{"deny":[],"ask":[]}}),
        json!({"permissions":{"deny":["Bash(rm *)","Write(.env)","Edit(src/**)","WebFetch"],
            "ask":["Bash","mcp__other__*"],"allow":["Read"],"defaultMode":"bypassPermissions"}})] {
        settings.user("settings.json", value.to_string());
        assert!(!restricts_reads(&settings, "claude", None), "{value}");
    }
}

#[test]
fn tool_name_globs_are_anchored_and_handle_empty_and_repeated_stars() {
    for (pattern, text, expected) in [
        ("", "", true), ("", "Read", false), ("*", "", true), ("**", "Read", true),
        ("Read", "Read", true), ("Read", "ReadMore", false), ("Read*", "ReadMore", true),
        ("*Read*", "BeforeReadAfter", true), ("R**d", "Read", true), ("*e*ad", "Read", true),
        ("*ead", "ReadMore", false), ("Re*ad", "ReXadYad", true), ("*Read", "ReadRead", true),
        ("*ReadX", "ReadRead", false), ("Read?", "Read", false), ("read*", "Read", false),
    ] {
        assert_eq!(wildcard_matches(pattern, text), expected, "{pattern:?} {text:?}");
    }
}

#[test]
fn unrelated_tool_name_wildcards_leave_explore_available() {
    for kind in ["deny", "ask"] {
        for rule in ["Bash*", "Edit*", "Write*", "WebFetch", "mcp__other", "mcp__other__*", "NotebookEdit"] {
            assert!(!settings_restrict_reads(&json!({"permissions":{kind:[rule]}})), "{kind} {rule}");
        }
    }
}

#[test]
fn malformed_read_permissions_fail_closed() {
    let settings = Settings::new();
    for value in [json!(null), json!([]), json!({"permissions":null}), json!({"permissions":[]}),
        json!({"permissions":{"deny":"Read"}}), json!({"permissions":{"ask":{}}}),
        json!({"permissions":{"deny":[false]}}), json!({"permissions":{"ask":[null]}})] {
        settings.user("settings.json", value.to_string());
        assert!(restricts_reads(&settings, "claude", None), "{value}");
    }
    settings.user("settings.json", "not JSON");
    assert!(restricts_reads(&settings, "claude", None));
    settings.user("settings.json", vec![b' '; SETTINGS_LIMIT as usize + 1]);
    assert!(restricts_reads(&settings, "claude", None));
    std::fs::remove_file(settings.base.join("config/settings.json")).unwrap();
    std::fs::create_dir(settings.base.join("config/settings.json")).unwrap();
    assert!(restricts_reads(&settings, "claude", None), "not a regular file");
}

#[cfg(unix)]
#[test]
fn unreadable_read_settings_and_managed_drop_ins_fail_closed() {
    use std::os::unix::fs::PermissionsExt;
    let settings = Settings::new();
    let file = settings.base.join("config/settings.json");
    settings.user("settings.json", "{}");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
    let restricted = restricts_reads(&settings, "claude", None);
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(restricted);
    let drop_ins = settings.base.join("managed-settings.d");
    std::fs::create_dir(&drop_ins).unwrap();
    std::fs::set_permissions(&drop_ins, std::fs::Permissions::from_mode(0o000)).unwrap();
    let restricted = managed_settings_restrict_reads(Some(&settings.base.join("managed-settings.json")));
    std::fs::set_permissions(&drop_ins, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(restricted);
}

#[test]
fn managed_read_rules_and_json_drop_ins_are_checked() {
    let settings = Settings::new();
    let managed = settings.base.join("managed-settings.json");
    assert!(managed_settings_restrict_reads(None), "unknown path");
    assert!(!managed_settings_restrict_reads(Some(&managed)), "absent policy");
    std::fs::write(&managed, r#"{"permissions":{"deny":["Write"]}}"#).unwrap();
    assert!(!managed_settings_restrict_reads(Some(&managed)), "unrelated policy");
    std::fs::write(&managed, r#"{"permissions":{"deny":["Read(secret)"]}}"#).unwrap();
    assert!(managed_settings_restrict_reads(Some(&managed)));
    std::fs::write(&managed, "{}").unwrap();
    let drop_ins = managed.with_extension("d");
    std::fs::create_dir(&drop_ins).unwrap();
    std::fs::write(drop_ins.join("ignored.txt"), "not json").unwrap();
    assert!(!managed_settings_restrict_reads(Some(&managed)));
    std::fs::write(drop_ins.join("reads.json"), r#"{"permissions":{"ask":["Read(file)"]}}"#).unwrap();
    assert!(managed_settings_restrict_reads(Some(&managed)));
    std::fs::write(drop_ins.join("reads.json"), "invalid JSON").unwrap();
    assert!(managed_settings_restrict_reads(Some(&managed)));
    std::fs::remove_file(drop_ins.join("reads.json")).unwrap();
    std::fs::create_dir(drop_ins.join("directory.json")).unwrap();
    assert!(managed_settings_restrict_reads(Some(&managed)), "JSON entry must be a file");
    std::fs::remove_dir_all(&drop_ins).unwrap();
    std::fs::write(&drop_ins, "not a directory").unwrap();
    assert!(managed_settings_restrict_reads(Some(&managed)));
}

#[cfg(unix)]
#[test]
fn dangling_claude_settings_and_managed_directory_links_fail_closed() {
    use std::os::unix::fs::symlink;
    let settings = Settings::new();
    symlink(settings.base.join("absent"), settings.base.join("config/settings.json")).unwrap();
    assert!(restricts_reads(&settings, "claude", None));
    symlink(settings.base.join("absent"), settings.base.join("managed-settings.d")).unwrap();
    assert!(managed_settings_restrict_reads(Some(&settings.base.join("managed-settings.json"))));
}

#[test]
fn windows_managed_read_paths_and_registry_errors_fail_closed() {
    let settings = Settings::new();
    let program_data = settings.base.as_os_str().to_owned();
    let mut paths = Vec::new();
    let mut keys = Vec::new();
    assert!(!windows_managed_settings_match_with(
        None,
        Some(program_data.clone()),
        |path| {
            paths.push(path.to_owned());
            false
        },
        |root, path| {
            keys.push((root, path.to_owned()));
            2
        }
    ));
    assert_eq!(
        paths,
        [
            windows_policy(r"C:\Program Files", "managed-settings.json"),
            windows_policy(r"C:\Program Files", "managed-settings.d"),
            settings.base.join("ClaudeCode/managed-settings.json"),
            settings.base.join("ClaudeCode/managed-settings.d"),
        ]
    );
    assert_eq!(
        keys,
        vec![
            (0x8000_0002, r"SOFTWARE\Policies\ClaudeCode".into()),
            (0x8000_0001, r"SOFTWARE\Policies\ClaudeCode".into())
        ]
    );
    for key in [0x8000_0002, 0x8000_0001] {
        for status in [0, 5, 3, -1] {
            assert!(windows_managed_settings_match_with(None, Some(program_data.clone()), |_| false,
                |root, _| if root == key { status } else { 2 }));
        }
    }
    for program_data in [None, Some(std::ffi::OsString::new())] {
        assert!(windows_managed_settings_match_with(None, program_data, |_| panic!("no policy root"), |_, _| panic!("no policy root")));
    }
    let managed_dir = settings.base.join("ClaudeCode");
    std::fs::create_dir(&managed_dir).unwrap();
    let probe = |path: &Path| {
        // The Program Files fallback is outside this fixture; never inspect host policy.
        if !path.starts_with(&settings.base) { return false; }
        managed_entry_restricts_reads(path)
    };
    std::fs::write(managed_dir.join("managed-settings.json"), "{}").unwrap();
    assert!(!windows_managed_settings_match_with(None, Some(program_data.clone()), probe, |_, _| 2));
    std::fs::create_dir(managed_dir.join("managed-settings.d")).unwrap();
    std::fs::write(managed_dir.join("managed-settings.d/read.json"), r#"{"permissions":{"deny":["Read"]}}"#).unwrap();
    assert!(windows_managed_settings_match_with(None, Some(program_data), probe, |_, _| 2));
}

#[test]
fn windows_program_files_drop_ins_affect_edit_approval_and_read_restrictions() {
    let settings = Settings::new();
    let program_data = settings.base.as_os_str().to_owned();
    let program_files_drop_ins = windows_policy(r"C:\Program Files", "managed-settings.d");
    let fixture = settings.base.join("managed-settings.d");
    let probe = |check: fn(&Path) -> bool| {
        windows_managed_settings_match_with(
            None,
            Some(program_data.clone()),
            |path| path == program_files_drop_ins.as_path() && check(&fixture),
            |_, _| 2,
        )
    };
    assert!(!probe(managed_path_may_allow));
    assert!(!probe(managed_entry_restricts_reads));
    std::fs::create_dir(&fixture).unwrap();
    std::fs::write(fixture.join("policy.json"), "{}").unwrap();
    assert!(probe(managed_path_may_allow));
    assert!(!probe(managed_entry_restricts_reads));
    std::fs::write(
        fixture.join("policy.json"),
        r#"{"permissions":{"deny":["Read"]}}"#,
    )
    .unwrap();
    assert!(probe(managed_entry_restricts_reads));
}

#[test]
fn relay_reads_ignore_user_and_project_rules_but_honor_managed_policy() {
    let settings = Settings::new();
    settings.user("settings.json", r#"{"permissions":{"deny":["Read"]}}"#)
        .project("settings.local.json", r#"{"permissions":{"ask":["Grep"]}}"#);
    for provider in ["glm", "mimo", "alibaba"] {
        assert!(!restricts_reads(&settings, provider, None), "{provider}");
        assert!(claude_restricts_reads_with::<[_; 1]>(provider, &settings.base, || panic!("managed restriction"),
            || true, |_| panic!("relay config")));
        assert!(restricts_reads(&settings, provider, Some(read_launch(&["--settings=custom.json"], &[]))));
    }
}

#[test]
fn claude_connections_resolve_config_and_reject_unfollowed_flags() {
    let settings = Settings::new();
    assert!(!restricts_reads(&settings, "claude", Some(read_launch(&[], &[("ANTHROPIC_BASE_URL", "https://example.invalid")]))));
    for provider in ["claude", "glm", "mimo", "alibaba"] {
        for flag in ["--settings", "--setting-sources", "--disallowedTools", "--disallowed-tools"] {
            for arg in [flag.to_owned(), format!("{flag}=value")] {
                assert!(restricts_reads(&settings, provider, Some(read_launch(&[&arg], &[]))), "{provider} {arg}");
            }
        }
        assert!(restricts_reads(&settings, provider, Some(read_launch(&[], &[("CLAUDE_CONFIG_DIR", "")]))));
        assert!(claude_restricts_reads_with(provider, &settings.base, || [Err("missing saved key".into())],
            || false, |_| panic!("bad connection")));
    }
    let custom = settings.base.join("custom");
    std::fs::create_dir(&custom).unwrap();
    std::fs::write(custom.join("settings.local.json"), r#"{"permissions":{"deny":["Read"]}}"#).unwrap();
    let connection = || Some(read_launch(&[], &[("CLAUDE_CONFIG_DIR", custom.to_str().unwrap())]));
    assert!(restricts_reads(&settings, "claude", connection()));
    std::fs::create_dir(settings.base.join("project/relative-config")).unwrap();
    std::fs::write(settings.base.join("project/relative-config/settings.json"), r#"{"permissions":{"deny":["Read"]}}"#).unwrap();
    assert!(restricts_reads(&settings, "claude", Some(read_launch(&[], &[("CLAUDE_CONFIG_DIR", "relative-config")]))));
    let literal_tilde = settings.base.join("project/~/x");
    std::fs::create_dir_all(&literal_tilde).unwrap();
    std::fs::write(
        literal_tilde.join("settings.json"),
        r#"{"permissions":{"deny":["Read"]}}"#,
    )
    .unwrap();
    assert!(restricts_reads(
        &settings,
        "claude",
        Some(read_launch(&[], &[("CLAUDE_CONFIG_DIR", "~/x")]))
    ));
    #[cfg(windows)]
    assert!(restricts_reads(&settings, "claude", Some(read_launch(&[], &[("claude_config_dir", custom.to_str().unwrap())]))));
    assert!(!restricts_reads(&settings, "glm", connection()));
    settings.user("settings.json", r#"{"permissions":{"deny":["Read"]}}"#);
    std::fs::write(custom.join("settings.local.json"), "{}").unwrap();
    assert!(!restricts_reads(&settings, "claude", connection()), "the connection's folder wins");
    assert!(claude_restricts_reads_with("claude", &settings.base, || [Ok(None)], || false, |_| None));
}

// A named connection's HOME (USERPROFILE on Windows) picks `<home>/.claude` when no
// CLAUDE_CONFIG_DIR is set, over the saved provider environment's home. PandaCode's own
// CLAUDE_CONFIG_DIR is injected, so the test runs the same inside an agent session.
#[test]
fn a_connection_home_selects_its_own_claude_config() {
    use std::ffi::OsStr;
    let settings = Settings::new();
    let (host_home, conn_home) = (settings.base.join("host-home"), settings.base.join("conn-home"));
    for home in [&host_home, &conn_home] {
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        std::fs::write(home.join(".claude/settings.json"), "{}").unwrap();
    }
    let home_var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let provider_env = || vec![(home_var.to_owned(), host_home.display().to_string())];
    let connection = || Some(read_launch(&[], &[(home_var, conn_home.to_str().unwrap())]));
    let cwd = settings.base.join("project");
    let conn_env = connection().unwrap().env;
    assert_eq!(launch_config_dir_with(provider_env(), &conn_env, None, &cwd), Some(conn_home.join(".claude")));
    // PandaCode's own CLAUDE_CONFIG_DIR outranks any home; an empty one is unknown.
    let inherited = settings.base.join("inherited");
    assert_eq!(launch_config_dir_with(provider_env(), &conn_env, Some(inherited.as_os_str()), &cwd), Some(inherited.clone()));
    assert_eq!(launch_config_dir_with(provider_env(), &[], Some(inherited.as_os_str()), &cwd), Some(inherited.clone()));
    assert_eq!(launch_config_dir_with(provider_env(), &conn_env, Some(OsStr::new("")), &cwd), None, "fails closed");
    assert_eq!(launch_config_dir_with(provider_env(), &[], Some(OsStr::new("relative")), &cwd), Some(cwd.join("relative")));
    let named = settings.base.join("named");
    let named_env = [("CLAUDE_CONFIG_DIR".to_owned(), named.display().to_string())];
    assert_eq!(launch_config_dir_with(provider_env(), &named_env, Some(OsStr::new("")), &cwd), Some(named),
        "a launch's own CLAUDE_CONFIG_DIR outranks the inherited one");
    assert!(!restricts_reads_over(&settings, "claude", provider_env(), connection()));
    std::fs::write(conn_home.join(".claude/settings.json"), r#"{"permissions":{"deny":["Read(secrets/**)"]}}"#).unwrap();
    assert!(restricts_reads_over(&settings, "claude", provider_env(), connection()), "the connection's home denies");
    assert!(!restricts_reads_over(&settings, "claude", provider_env(), None), "the host home allows");
    std::fs::write(conn_home.join(".claude/settings.json"), "{}").unwrap();
    std::fs::write(host_home.join(".claude/settings.json"), r#"{"permissions":{"deny":["Read(secrets/**)"]}}"#).unwrap();
    assert!(!restricts_reads_over(&settings, "claude", provider_env(), connection()), "the host home is not read");
    assert!(restricts_reads_over(&settings, "claude", provider_env(), None));
    let empty = || Some(read_launch(&[], &[(home_var, conn_home.to_str().unwrap()), ("CLAUDE_CONFIG_DIR", "")]));
    assert!(restricts_reads_over(&settings, "claude", provider_env(), empty()), "empty folder fails closed");
    assert!(restricts_reads_over(&settings, "glm", provider_env(), empty()), "relays too");
    assert!(!restricts_reads_over(&settings, "glm", provider_env(), connection()));
}

#[test]
fn project_read_rules_stop_at_nearest_git_root_and_skip_overridden_home() {
    let settings = Settings::new();
    let project = settings.base.join("project");
    let nested = project.join("src/nested");
    std::fs::create_dir_all(&nested).unwrap();
    // Worktrees use a .git file, ordinary repositories use a directory.
    std::fs::create_dir(project.join("elsewhere")).unwrap();
    std::fs::write(project.join(".git"), "gitdir: elsewhere").unwrap();
    settings.project("settings.local.json", r#"{"permissions":{"deny":["Read"]}}"#);
    assert!(read_deny_rules(&settings.base.join("config"), &nested));
    std::fs::create_dir(nested.join(".git")).unwrap();
    assert!(!read_deny_rules(&settings.base.join("config"), &nested), "nearest root");
    std::fs::remove_dir(nested.join(".git")).unwrap();
    // CLAUDE_CONFIG_DIR elsewhere: a repository rooted at $HOME still loads $HOME/.claude as
    // project settings, so it is checked (fail closed) rather than skipped.
    assert!(read_deny_rules(&settings.base.join("config"), &nested), "home .claude as project settings");
    assert!(read_deny_rules(&project.join(".claude"), &nested), "active home config");
    std::fs::remove_file(project.join(".git")).unwrap();
    assert!(!read_deny_rules(&settings.base.join("config"), &nested), "no repo: only cwd");
}

#[test]
fn non_claude_harnesses_never_probe_claude_read_settings() {
    for provider in ["codex", "opencode", "kimi"] {
        assert!(!claude_restricts_reads_with::<[_; 1]>(provider, Path::new("unused"),
            || panic!("non-Claude connection"), || panic!("non-Claude policy"),
            |_| panic!("non-Claude config")));
    }
}
