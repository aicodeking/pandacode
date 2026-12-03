//! Regression tests: withholding an unreadable or sentinel OpenCode config layer can only
//! make bound-tool permissions more restrictive — it must never erase earlier whole-tool
//! denies or read restrictions, including across Full-access launches (`"*": "allow"`).
use super::*;
use crate::providers::EXPLORE_TOOL;
use crate::skill_manager::tests::Fixture;

const EXPLORE_ACTION: &str = "pandacode_architect_pandacode_explore";
const OTHER_TOOL: &str = "pandacode_tool_list";
const SERVED: [&str; 2] = [EXPLORE_TOOL, OTHER_TOOL];

fn full_mode_policy() -> serde_json::Value {
    serde_json::json!({"*": "allow"})
}

/// Runs the Full-access launch sequence (`acp::configuration("full", ...)` followed by
/// `acp::allow_tools_with_agents`) against discovered `agents`.
fn full_access_launch(
    inline: &str,
    permission: Option<&str>,
    agents: &OpenCodeAgents,
) -> (String, Option<String>) {
    let configured = opencode_enforcement_with(
        inline,
        &BTreeSet::new(),
        agents,
        Some(&full_mode_policy()),
    );
    opencode_tool_grants_with(&configured, permission, &SERVED, agents).unwrap()
}

fn object_at<'a>(scope: &'a Object, key: &str) -> Option<&'a Object> {
    match scope.get(key) {
        Some(Json::Object(object)) => Some(object),
        _ => None,
    }
}

/// Evaluates the effective OpenCode decision for `(agent, tool)` with resource `*`
/// across global config, optional `OPENCODE_PERMISSION`, and per-agent rules.
fn effective_tool(config: &str, env: Option<&str>, agent: &str, tool: &str) -> String {
    let (mut config, _) = parse_opencode_config(config).unwrap();
    let action = format!("{TOOL_PERMISSION_PREFIX}{tool}");
    let matches = |pattern: &str| opencode_wildcard_matches(pattern, &action);
    if let Some(Json::Other(serde_json::Value::Array(global))) = config.get("permissions") {
        let native_agent = object_at(&config, "agents").and_then(|agents| object_at(agents, agent));
        let local = match native_agent.and_then(|scope| scope.get("permissions")) {
            Some(Json::Other(serde_json::Value::Array(rules))) => rules.as_slice(),
            _ => &[],
        };
        return global
            .iter()
            .chain(local)
            .rev()
            .find(|rule| matches(rule["action"].as_str().unwrap()) && rule["resource"] == "*")
            .map_or("ask", |rule| rule["effect"].as_str().unwrap())
            .to_owned();
    }
    let mut global = match config.take("permission") {
        Some(Json::Object(rules)) => rules,
        _ => Object::default(),
    };
    if let Some(env) = env {
        for (key, value) in serde_json::from_str::<Object>(env).unwrap().0 {
            if let Some(slot) = global.get_mut(&key) {
                *slot = value;
            } else {
                global.put(key, value);
            }
        }
    }
    let local = object_at(&config, "agent")
        .and_then(|agents| object_at(agents, agent))
        .and_then(|scope| object_at(scope, "permission"));
    global
        .0
        .iter()
        .chain(local.into_iter().flat_map(|scope| &scope.0))
        .rev()
        .filter(|(key, _)| matches(key))
        .find_map(|(_, value)| match value {
            Json::Other(effect) => effect.as_str(),
            Json::Object(rules) => rules.0.iter().rev().find_map(|(pattern, effect)| match effect {
                Json::Other(effect) if opencode_wildcard_matches(pattern, "*") => effect.as_str(),
                _ => None,
            }),
        })
        .unwrap_or("allow")
        .to_owned()
}

fn discover_layers(layers: &[&str]) -> OpenCodeToolRules {
    let mut rules = OpenCodeToolRules::default();
    let (mut has_v2, mut v2_agents) = (false, BTreeSet::new());
    for layer in layers {
        discover_opencode_config(layer, &mut |_| {}, &mut rules, &mut has_v2, &mut v2_agents);
    }
    rules
}

#[test]
fn global_explicit_explore_deny_survives_later_unparseable_and_sentinel_layers() {
    let deny_layers = [
        format!(r#"{{"permission":{{"{EXPLORE_ACTION}":"deny"}}}}"#),
        format!(r#"{{"permission":{{"{EXPLORE_ACTION} *":"deny"}}}}"#),
        format!(r#"{{"permission":{{"{EXPLORE_ACTION}":{{"*":"deny"}}}}}}"#),
        format!(
            r#"{{"permissions":[{{"action":"{EXPLORE_ACTION}","resource":"*","effect":"deny"}}]}}"#
        ),
        // Also cover an existing agent entry whose own rules are withheld by the later layer.
        format!(
            r#"{{"permission":{{"{EXPLORE_ACTION}":"deny"}},"agent":{{"build":{{"permission":{{"edit":"deny"}}}}}}}}"#
        ),
    ];
    let withhold_layers = [
        r#"{"broken": "#,
        r#"{"permission":{env:PERM}}"#,
        r#"{"permissions":{file:./perms.json}}"#,
        r#"{"agents":{file:./agents.json}}"#,
        r#"{"agent":{file:./agent.json}}"#,
        r#"{"mode":{file:./mode.json}}"#,
        r#"{{env:TOP_KEY}:1}"#,
        r#"{"agent":{{env:AGENT_NAME}:{}}}"#,
        r#"{"permission":{"pandacode_architect_pandacode_explore":{env:EFFECT}}}"#,
        r#"{"agent":{"build":{"permission":{"pandacode_architect_pandacode_explore":{env:EFFECT}}}}}"#,
        r#"{"agent":{"build":{"permission":{env:BUILD_PERM}}}}"#,
    ];

    for first in &deny_layers {
        for second in &withhold_layers {
            let rules = discover_layers(&[first, second]);
            assert_eq!(
                rules.effect(EXPLORE_TOOL, None),
                Some("deny"),
                "global deny erased by {second} after {first}"
            );
            for agent in ["build", "plan", "general", "explore", "reviewer"] {
                assert_eq!(
                    rules.effect(EXPLORE_TOOL, Some(agent)),
                    Some("deny"),
                    "{agent} lost global deny after {first} -> {second}"
                );
            }
            // Non-denied tools stay withheld when a broad withhold fired.
            if !second.contains(EXPLORE_ACTION) && !second.contains(r#""build""#) {
                assert_eq!(
                    rules.effect(OTHER_TOOL, None),
                    None,
                    "unrelated tool must stay withheld: {first} -> {second}"
                );
                assert_eq!(
                    rules.effect(OTHER_TOOL, Some("build")),
                    None,
                    "unrelated tool on build must stay withheld: {first} -> {second}"
                );
            }
        }
    }

    // Earlier global deny + per-agent allow: a later withhold that touches the agent drops the
    // agent's earlier allow and falls back to the retained global deny; a global-only withhold
    // leaves the explicit per-agent allow intact.
    let global_deny_build_allow = format!(
        r#"{{"permission":{{"{EXPLORE_ACTION}":"deny"}},"agent":{{"build":{{"permission":{{"{EXPLORE_ACTION}":"allow"}}}}}}}}"#
    );
    for agent_withhold in [
        r#"{"broken": "#,
        r#"{"agents":{file:./agents.json}}"#,
        r#"{"agent":{"build":{"permission":{env:BUILD_PERM}}}}"#,
        r#"{"agent":{"build":{"permission":{"pandacode_architect_pandacode_explore":{env:EFFECT}}}}}"#,
    ] {
        let rules = discover_layers(&[&global_deny_build_allow, agent_withhold]);
        assert_eq!(
            rules.effect(EXPLORE_TOOL, Some("build")),
            Some("deny"),
            "build allow must fall back to retained global deny after {agent_withhold}"
        );
    }
    let global_only_withhold = discover_layers(&[&global_deny_build_allow, r#"{"permission":{env:PERM}}"#]);
    assert_eq!(global_only_withhold.effect(EXPLORE_TOOL, None), Some("deny"));
    assert_eq!(global_only_withhold.effect(EXPLORE_TOOL, Some("build")), Some("allow"));
    assert_eq!(global_only_withhold.effect(EXPLORE_TOOL, Some("plan")), Some("deny"));

    // Same-document sentinel alongside a global explore deny also retains the deny.
    for same_doc in [
        format!(r#"{{"permission":{{"{EXPLORE_ACTION}":"deny"}},"agents":{{file:./agents.json}}}}"#),
        format!(r#"{{"permission":{{"{EXPLORE_ACTION}":"deny"}},{{env:EXTRA}}:1}}"#),
        format!(r#"{{"permission":{{"{EXPLORE_ACTION}":"deny",{{env:KEY}}:"allow"}}}}"#),
    ] {
        let rules = discover_layers(&[&same_doc]);
        assert_eq!(rules.effect(EXPLORE_TOOL, None), Some("deny"), "{same_doc}");
        assert_eq!(
            rules.effect(EXPLORE_TOOL, Some("build")),
            Some("deny"),
            "{same_doc}"
        );
        assert_eq!(rules.effect(OTHER_TOOL, None), None, "{same_doc}");
    }

    // Conversely, an earlier global allow followed by withhold MUST still be cleared to None.
    let allow_then_broken = discover_layers(&[
        &format!(r#"{{"permission":{{"{EXPLORE_ACTION}":"allow"}}}}"#),
        r#"{"broken": "#,
    ]);
    assert_eq!(allow_then_broken.effect(EXPLORE_TOOL, None), None);
    assert_eq!(allow_then_broken.effect(EXPLORE_TOOL, Some("build")), None);
}

#[test]
fn agent_read_deny_and_agent_explore_deny_survive_later_withhold_config() {
    // 1. Agent read restriction from JSON config + later withhold_config.
    for read_rule in [
        r#"{"agent":{"build":{"permission":{"read":"deny"}}}}"#,
        r#"{"agent":{"build":{"permission":{"grep":"ask"}}}}"#,
        r#"{"agent":{"build":{"permission":{"glob":{"**/.env":"deny"}}}}}"#,
        r#"{"agents":{"build":{"permissions":[{"action":"list","resource":"*","effect":"deny"}]}}}"#,
    ] {
        for later in [
            r#"{"broken": "#,
            r#"{"agents":{file:./agents.json}}"#,
            r#"{"agent":{{env:NAME}:{}}}"#,
        ] {
            let rules = discover_layers(&[read_rule, later]);
            assert_eq!(
                rules.effect(EXPLORE_TOOL, Some("build")),
                Some("deny"),
                "build read restriction lost: {read_rule} -> {later}"
            );
            // Other agents and other tools stay withheld, never silently allowed.
            assert_eq!(rules.effect(EXPLORE_TOOL, Some("plan")), None);
            assert_eq!(rules.effect(OTHER_TOOL, Some("build")), None);
        }
    }

    // 2. Agent read restriction from Markdown frontmatter + later withhold_config.
    let mut rules = OpenCodeToolRules::default();
    rules.collect_markdown(
        "build",
        Some(vec![("read".into(), "*".into(), "deny".into())]),
    );
    rules.collect_markdown(
        "reviewer",
        Some(vec![("grep".into(), "*.secret".into(), "ask".into())]),
    );
    rules.withhold_config();
    assert_eq!(rules.effect(EXPLORE_TOOL, Some("build")), Some("deny"));
    assert_eq!(rules.effect(EXPLORE_TOOL, Some("reviewer")), Some("deny"));
    assert_eq!(rules.effect(EXPLORE_TOOL, Some("plan")), None);
    assert_eq!(rules.effect(OTHER_TOOL, Some("build")), None);

    // 3. Agent explicit explore deny + later withhold_config (and per-agent withhold).
    for (later_withhold, other_tool_expected) in [
        (r#"{"broken": "#, None),
        (r#"{"agents":{file:./agents.json}}"#, None),
        (r#"{"agent":{"build":{"permission":{env:BUILD_PERM}}}}"#, None),
        (
            r#"{"agent":{"build":{"permission":{"pandacode_architect_pandacode_explore":{env:EFFECT}}}}}"#,
            Some("allow"),
        ),
    ] {
        let first = format!(r#"{{"agent":{{"build":{{"permission":{{"{EXPLORE_ACTION}":"deny"}}}}}}}}"#);
        let rules = discover_layers(&[&first, later_withhold]);
        assert_eq!(
            rules.effect(EXPLORE_TOOL, Some("build")),
            Some("deny"),
            "build explore deny lost after {later_withhold}"
        );
        assert_eq!(
            rules.effect(OTHER_TOOL, Some("build")),
            other_tool_expected,
            "unexpected other_tool effect after {later_withhold}"
        );
    }

    // 4. Same-document agent read deny alongside a sentinel agent name or container.
    for same_doc in [
        r#"{"agent":{"build":{"permission":{"read":"deny"}},"agents_extra":{}},"agents":{file:./agents.json}}"#,
        r#"{"agent":{"build":{"permission":{"read":"deny"}},{env:OTHER}:{}}}"#,
    ] {
        let rules = discover_layers(&[same_doc]);
        assert_eq!(
            rules.effect(EXPLORE_TOOL, Some("build")),
            Some("deny"),
            "{same_doc}"
        );
        assert_eq!(rules.effect(OTHER_TOOL, Some("build")), None, "{same_doc}");
    }
}

#[test]
fn full_access_launch_path_keeps_global_explore_deny_after_unparseable_and_sentinel_layers() {
    for (label, project_layer, expect_v2) in [
        ("unparseable-project", r#"{"provider": broken"#, false),
        ("sentinel-agents", r#"{"agents":{file:./agents.json}}"#, true),
        ("sentinel-permission", r#"{"permission":{env:PERM}}"#, false),
    ] {
        let fixture = Fixture::new();
        let xdg = fixture.0.join("xdg");
        let repo = fixture.0.join("repo");
        fs::create_dir_all(xdg.join("opencode")).unwrap();
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::write(
            xdg.join("opencode/opencode.json"),
            format!(
                r#"{{"permission":{{"{EXPLORE_ACTION}":"deny"}},"agent":{{"build":{{"permission":{{"edit":"deny"}}}},"reviewer":{{"permission":{{"edit":"deny"}}}}}}}}"#
            ),
        )
        .unwrap();
        fs::write(repo.join("opencode.json"), project_layer).unwrap();

        let env = OpenCodeEnv {
            xdg_config: Some(xdg),
            ..Default::default()
        };
        let agents = opencode_all_agents_with_env(Some(&repo), &env);
        assert_eq!(agents.has_v2_permissions, expect_v2, "{label}");

        let (config, perm) = full_access_launch("{}", None, &agents);
        assert!(perm.is_none(), "{label}: {config}");
        for agent in ["unconfigured", "build", "plan", "general", "explore", "reviewer"] {
            assert_eq!(
                effective_tool(&config, None, agent, EXPLORE_TOOL),
                "deny",
                "{label}/{agent} must keep deny over Full-access `*`: allow: {config}"
            );
        }
        // Unrelated tools must not receive explicit allow grants after a withhold.
        assert!(
            !config.contains(&format!("{TOOL_PERMISSION_PREFIX}{OTHER_TOOL}")),
            "{label}: unrelated tool should be withheld, not granted: {config}"
        );
    }

    // Inline structural sentinel in Full access with an earlier disk global explore deny
    // still re-asserts deny via OPENCODE_PERMISSION instead of allowing or dropping it.
    let fixture = Fixture::new();
    let xdg = fixture.0.join("xdg");
    let repo = fixture.0.join("repo");
    fs::create_dir_all(xdg.join("opencode")).unwrap();
    fs::create_dir_all(repo.join(".git")).unwrap();
    fs::write(
        xdg.join("opencode/opencode.json"),
        format!(r#"{{"permission":{{"{EXPLORE_ACTION}":"deny"}}}}"#),
    )
    .unwrap();
    let env = OpenCodeEnv {
        xdg_config: Some(xdg),
        ..Default::default()
    };
    let agents = opencode_all_agents_with_env(Some(&repo), &env);
    let inline_sentinel = r#"{"permission":{"*":"allow"},"agents":{file:./agents.json}}"#;
    let (_, perm) = full_access_launch(inline_sentinel, None, &agents);
    let perm: serde_json::Value = serde_json::from_str(&perm.expect("OPENCODE_PERMISSION")).unwrap();
    assert_eq!(perm[EXPLORE_ACTION], "deny", "{perm}");
    assert_eq!(perm[trailing_key(EXPLORE_ACTION)], "deny", "{perm}");
    assert!(perm.get(format!("{TOOL_PERMISSION_PREFIX}{OTHER_TOOL}")).is_none());
}

#[test]
fn full_access_launch_path_keeps_agent_read_deny_after_later_withhold_config() {
    for (label, project_layer) in [
        ("unparseable-project", r#"{"provider": broken"#),
        ("sentinel-agents", r#"{"agents":{file:./agents.json}}"#),
        ("sentinel-agent-name", r#"{"agent":{{env:DYNAMIC}:{}}}"#),
    ] {
        let fixture = Fixture::new();
        let xdg = fixture.0.join("xdg");
        let repo = fixture.0.join("repo");
        fs::create_dir_all(xdg.join("opencode/agents")).unwrap();
        fs::create_dir_all(repo.join(".git")).unwrap();
        // Earlier layer sets read: deny on `build` via Markdown and on `reviewer` via JSON.
        fs::write(
            xdg.join("opencode/agents/build.md"),
            "---\npermission:\n  read: deny\n---\nNo reads",
        )
        .unwrap();
        fs::write(
            xdg.join("opencode/opencode.json"),
            r#"{"agent":{"reviewer":{"permission":{"read":"deny"}}}}"#,
        )
        .unwrap();
        // Later project layer triggers withhold_config().
        fs::write(repo.join("opencode.json"), project_layer).unwrap();

        let env = OpenCodeEnv {
            xdg_config: Some(xdg),
            ..Default::default()
        };
        let agents = opencode_all_agents_with_env(Some(&repo), &env);

        let (config, perm) = full_access_launch("{}", None, &agents);
        assert!(perm.is_none(), "{label}: {config}");
        for restricted in ["build", "reviewer"] {
            assert_eq!(
                effective_tool(&config, None, restricted, EXPLORE_TOOL),
                "deny",
                "{label}/{restricted} must keep deny over Full-access `*`: allow: {config}"
            );
        }
        assert!(
            !config.contains(&format!("{TOOL_PERMISSION_PREFIX}{OTHER_TOOL}")),
            "{label}: unrelated tool should remain withheld: {config}"
        );
    }
}
