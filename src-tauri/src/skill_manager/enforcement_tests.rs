use super::*;
#[test]
fn skill_manager_opencode_unreadable_connection_config_is_kept_and_denied_through_permission() {
    let disabled = BTreeSet::from(["review".into()]);
    let agents = OpenCodeAgents {
        names: BTreeSet::from(["build".into()]),
        complete: true,
        ..Default::default()
    };
    // Genuinely broken JSON (or a substitution token standing in for a whole permission
    // container) stays untouched and falls back to OPENCODE_PERMISSION + reminder.
    for text in [
        r#"{"provider":{"work": broken"#,
        r#"{"permission":{env:PERM},"mcp":{"x":{}}}"#,
        r#"{"agents":{file:./agents.json}}"#,
    ] {
        let launch = opencode_launch_with(text, None, &disabled, &agents);
        assert_eq!(
            launch.content, text,
            "the user's unreadable inline text reaches OpenCode verbatim"
        );
        assert!(!launch.enforced, "the launch asks as well: {text}");
        let permission: serde_json::Value =
            serde_json::from_str(launch.permission.as_deref().unwrap()).unwrap();
        assert_eq!(permission["skill"]["review"], "deny");
    }
    let broken = r#"{"provider":{"work": broken"#;
    // An existing OPENCODE_PERMISSION keeps its rules; the deny is added after them.
    let launch = opencode_launch_with(
        broken,
        Some(r#"{"bash":"ask","skill":{"other":"deny"}}"#),
        &disabled,
        &agents,
    );
    let permission = launch.permission.unwrap();
    assert_eq!(
        permission,
        r#"{"bash":"ask","skill":{"other":"deny","review":"deny","review *":"deny"},"skill *":{"review":"deny","review *":"deny"}}"#
    );
    // Unquoted `{env:...}` and `{file:...}` value tokens now parse cleanly via sentinels,
    // merge skill denies directly into OPENCODE_CONFIG_CONTENT, and preserve tokens verbatim.
    let with_tokens = r#"{"provider":{"work":{"options":{"timeout":{env:TIMEOUT},"cert":{file:./cert.pem}}}},"mcp":{"x":{}}}"#;
    let launch = opencode_launch_with(with_tokens, None, &disabled, &agents);
    assert!(launch.enforced, "valid config with env/file tokens is enforced inline");
    assert!(launch.content.contains(r#""timeout":{env:TIMEOUT}"#), "{}", launch.content);
    assert!(launch.content.contains(r#""cert":{file:./cert.pem}"#), "{}", launch.content);
    let (scrubbed, _) = scrub_opencode_tokens(&launch.content);
    let config: serde_json::Value = serde_json::from_str(&scrubbed).unwrap();
    assert!(config["mcp"]["x"].is_object());
    assert_eq!(config["permission"]["skill"]["review"], "deny");
    assert_eq!(
        config["agent"]["build"]["permission"]["skill"]["review"],
        "deny"
    );
    // JSONC still merges into the inline text, as before.
    let launch =
        opencode_launch_with("// mine\n{\"mcp\":{\"x\":{}}}", None, &disabled, &agents);
    assert!(launch.enforced);
    assert_eq!(
        launch.permission.as_deref(),
        Some(
            r#"{"skill":{"review":"deny","review *":"deny"},"skill *":{"review":"deny","review *":"deny"}}"#
        ),
        "denies always go through OPENCODE_PERMISSION too"
    );
    let config: serde_json::Value = serde_json::from_str(&launch.content).unwrap();
    assert!(config["mcp"]["x"].is_object());
    assert_eq!(
        config["agent"]["build"]["permission"]["skill"]["review"],
        "deny"
    );
    // Nothing deniable: nothing changes.
    let launch = opencode_launch_with(with_tokens, None, &BTreeSet::new(), &agents);
    assert!(launch.enforced && launch.permission.is_none() && launch.content == with_tokens);
}
#[test]
fn skill_manager_codex_uses_exact_toml_names_without_user_config_writes() {
    let names = BTreeSet::from(["review".into(), "Friendly 技能 \"quoted\"".into()]);
    let args = codex_arguments(&names);
    assert_eq!(args[0], "-c");
    let config = args[1].parse::<toml::Table>().unwrap();
    let rules = config["skills"]["config"].as_array().unwrap();
    assert_eq!(rules.len(), 2);
    for rule in rules {
        assert!(names.contains(rule["name"].as_str().unwrap()));
        assert_eq!(rule["enabled"].as_bool(), Some(false));
    }
    assert!(codex_arguments(&BTreeSet::new()).is_empty());
}
#[test]
fn skill_manager_opencode_denies_skills_in_every_mode_and_retains_other_settings() {
    let invalid: serde_json::Value = serde_json::from_str(&opencode_configuration(
        "invalid",
        &BTreeSet::from(["*".into()]),
    ))
    .unwrap();
    assert_eq!(invalid["permission"]["skill"]["*"], "deny");
    let missing: serde_json::Value = serde_json::from_str(&opencode_configuration(
        "{}",
        &BTreeSet::from(["review".into()]),
    ))
    .unwrap();
    assert_eq!(missing["permission"]["skill"]["review"], "deny");
    let input = r#"{"keep":true,"permission":{"read":"allow","skill":{"existing":"deny"}},"agent":{"build":{"permission":{"*":"allow"}},"plan":{"permission":{"*":"deny"}}}}"#;
    let output = opencode_configuration(
        input,
        &BTreeSet::from(["review".into(), "Friendly skill".into()]),
    );
    let config: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert_eq!(config["keep"], true);
    assert_eq!(config["permission"]["read"], "allow");
    assert_eq!(config["permission"]["skill"]["existing"], "deny");
    for pointer in [
        "/permission",
        "/agent/build/permission",
        "/agent/plan/permission",
        "/agent/general/permission",
        "/agent/explore/permission",
    ] {
        assert_eq!(config.pointer(pointer).unwrap()["skill"]["review"], "deny");
        assert!(config.pointer(pointer).unwrap()["skill"]
            .get("Friendly skill")
            .is_none());
    }
}
#[test]
fn skill_manager_unrecoverable_settings_never_refuse_a_launch_and_deny_or_ask_everywhere() {
    let all = BTreeSet::from(["*".to_string()]);
    let installed = || BTreeSet::from(["review".to_string(), "Friendly 技能".to_string()]);
    for (id, _) in crate::providers::PROVIDERS {
        let disabled = crate::skill_manager::launch_disabled_with(id, all.clone(), installed);
        let asked = crate::skill_manager::advisory_names(id, &disabled);
        match id {
            // An all-skills deny: nothing to ask.
            "claude" | "glm" | "mimo" | "alibaba" | "opencode" => {
                assert_eq!(disabled, all, "{id}");
                assert!(asked.is_empty(), "{id}");
            }
            // Codex denies every installed skill by name and is told skills are off.
            "codex" => {
                assert_eq!(disabled.len(), 3, "{id}");
                let args = codex_arguments(&disabled);
                assert!(
                    args[1].contains("review") && args[1].contains("Friendly"),
                    "{args:?}"
                );
                assert_eq!(asked, all, "{id}");
            }
            _ => {
                assert_eq!(disabled, all, "{id}");
                assert_eq!(asked, all, "{id}");
            }
        }
        if !asked.is_empty() {
            assert!(console_advisory(&asked).starts_with("Skills are temporarily off"));
        }
    }
    // Claude-family and OpenCode deny every skill outright.
    assert_eq!(claude_disallowed("", &all), "Skill");
    let config: serde_json::Value =
        serde_json::from_str(&opencode_configuration("{}", &all)).unwrap();
    assert_eq!(config["permission"]["skill"]["*"], "deny");
}
#[test]
fn skill_manager_opencode_launch_reuses_one_agent_scan_for_every_configuration() {
    let disabled = BTreeSet::from(["review".to_string()]);
    let agents = OpenCodeAgents {
        names: BTreeSet::from(["listed-once".to_string()]),
        complete: false,
        ..Default::default()
    };
    let enforced = opencode_enforcement_with("{}", &disabled, &agents, None);
    let config: serde_json::Value = serde_json::from_str(&enforced).unwrap();
    assert_eq!(
        config["agent"]["listed-once"]["permission"]["skill"]["review"],
        "deny"
    );
    // Schema discovery still runs when no skill is deniable.
    let fixture = crate::skill_manager::tests::Fixture::new();
    fs::create_dir(fixture.0.join(".git")).unwrap();
    fs::write(fixture.0.join("opencode.json"), r#"{"agents":{"already-configured":{}}}"#).unwrap();
    let scanned = opencode_agents_at(&BTreeSet::new(), &fixture.0);
    assert!(scanned.has_v2_permissions);
    assert!(scanned.names.contains("already-configured"));
}

#[path = "enforcement_tests/jsonc_tests.rs"]
mod jsonc_tests;

#[path = "enforcement_tests/behavior_tests.rs"]
mod behavior_tests;

#[path = "enforcement_tests/agent_tests.rs"]
mod agent_tests;

#[path = "enforcement_tests/tool_grant_tests.rs"]
mod tool_grant_tests;

#[path = "enforcement_tests/tool_grant_withhold_tests.rs"]
mod tool_grant_withhold_tests;
