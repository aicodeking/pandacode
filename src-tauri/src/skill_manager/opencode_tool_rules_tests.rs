//! Regression tests: withholding an unreadable or sentinel OpenCode config layer can only
//! make bound-tool permissions more restrictive — it must never erase earlier whole-tool
//! denies or read restrictions, including across Full-access launches (`"*": "allow"`).
use super::*;
use crate::providers::EXPLORE_TOOL;
use crate::skill_manager::tests::Fixture;

const EXPLORE_ACTION: &str = "pandacode_architect_pandacode_explore";
const TOOL_RUN: &str = "pandacode_tool_run";
const TOOL_RUN_ACTION: &str = "pandacode_architect_pandacode_tool_run";
const OTHER_TOOL: &str = "pandacode_tool_list";
const SERVED: [&str; 3] = [EXPLORE_TOOL, TOOL_RUN, OTHER_TOOL];

fn mode_policy(mode: &str) -> serde_json::Value {
    match mode {
        "full" => serde_json::json!({"*": "allow"}),
        _ => serde_json::json!({"*": "ask", "read": "allow", "glob": "allow", "grep": "allow"}),
    }
}

/// Runs the launch sequence (`acp::configuration(mode, ...)` followed by
/// `acp::allow_tools_with_agents`) against discovered `agents`.
fn mode_launch(
    mode: &str,
    inline: &str,
    permission: Option<&str>,
    agents: &OpenCodeAgents,
) -> (String, Option<String>) {
    let configured = opencode_enforcement_with(
        inline,
        &BTreeSet::new(),
        agents,
        Some(&mode_policy(mode)),
    );
    opencode_tool_grants_with(&configured, permission, &SERVED, agents).unwrap()
}

fn standard_access_launch(
    inline: &str,
    permission: Option<&str>,
    agents: &OpenCodeAgents,
) -> (String, Option<String>) {
    mode_launch("standard", inline, permission, agents)
}

fn full_access_launch(
    inline: &str,
    permission: Option<&str>,
    agents: &OpenCodeAgents,
) -> (String, Option<String>) {
    mode_launch("full", inline, permission, agents)
}

fn object_at<'a>(scope: &'a Object, key: &str) -> Option<&'a Object> {
    match scope.get(key) {
        Some(Json::Object(object)) => Some(object),
        _ => None,
    }
}

fn merge_v1_objects(dst: &mut Object, src: Object) {
    for (key, value) in src.0 {
        match (dst.get_mut(&key), value) {
            (Some(Json::Object(dst_sub)), Json::Object(src_sub)) => merge_v1_objects(dst_sub, src_sub),
            (Some(slot), value) => *slot = value,
            (None, value) => dst.put(key, value),
        }
    }
}

fn v1_rules_from_object(scope: &Object) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    for (action, value) in &scope.0 {
        match value {
            Json::Other(effect) => {
                if let Some(effect) = effect.as_str() {
                    out.push((action.clone(), "*".to_owned(), effect.to_owned()));
                }
            }
            Json::Object(resources) => {
                for (pattern, effect) in &resources.0 {
                    if let Json::Other(effect) = effect {
                        if let Some(effect) = effect.as_str() {
                            out.push((action.clone(), pattern.clone(), effect.to_owned()));
                        }
                    }
                }
            }
        }
    }
    out
}

/// Evaluates the effective OpenCode decision for `(agent, tool, resource)` across merged
/// config layers (skipping unparseable layers as OpenCode does) plus `OPENCODE_PERMISSION`.
fn effective_tool_layers(
    layers: &[&str],
    env: Option<&str>,
    agent: &str,
    tool: &str,
    resource: &str,
) -> String {
    let action = format!("{TOOL_PERMISSION_PREFIX}{tool}");
    let mut v1_global = Object::default();
    let mut v1_agents = Object::default();
    let mut v2_global: Vec<serde_json::Value> = Vec::new();
    let mut v2_agent: Vec<serde_json::Value> = Vec::new();
    let mut has_v2 = false;
    for layer in layers {
        let Some((mut parsed, _)) = parse_opencode_config(layer) else {
            continue;
        };
        if let Some(Json::Object(perm)) = parsed.take("permission") {
            merge_v1_objects(&mut v1_global, perm);
        }
        if let Some(Json::Object(agents)) = parsed.take("agent") {
            merge_v1_objects(&mut v1_agents, agents);
        }
        if let Some(Json::Other(serde_json::Value::Array(rules))) = parsed.take("permissions") {
            has_v2 = true;
            v2_global.extend(rules);
        }
        if let Some(Json::Object(mut agents)) = parsed.take("agents") {
            has_v2 = true;
            if let Some(Json::Object(mut scope)) = agents.take(agent) {
                if let Some(Json::Other(serde_json::Value::Array(rules))) = scope.take("permissions") {
                    v2_agent.extend(rules);
                }
            }
        }
    }
    if let Some(env) = env {
        let env_obj = serde_json::from_str::<Object>(env).unwrap();
        merge_v1_objects(&mut v1_global, env_obj);
    }
    if has_v2 && env.is_none() {
        return v2_global
            .iter()
            .chain(&v2_agent)
            .rev()
            .find(|rule| {
                opencode_wildcard_matches(rule["action"].as_str().unwrap(), &action)
                    && opencode_wildcard_matches(
                        rule.get("resource")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("*"),
                        resource,
                    )
            })
            .map_or("ask", |rule| rule["effect"].as_str().unwrap())
            .to_owned();
    }
    let mut all_rules = v1_rules_from_object(&v1_global);
    for rule in &v2_global {
        if let (Some(a), Some(e)) = (rule["action"].as_str(), rule["effect"].as_str()) {
            let r = rule.get("resource").and_then(|v| v.as_str()).unwrap_or("*");
            all_rules.push((a.to_owned(), r.to_owned(), e.to_owned()));
        }
    }
    if !v2_agent.is_empty() {
        for rule in &v2_agent {
            if let (Some(a), Some(e)) = (rule["action"].as_str(), rule["effect"].as_str()) {
                let r = rule.get("resource").and_then(|v| v.as_str()).unwrap_or("*");
                all_rules.push((a.to_owned(), r.to_owned(), e.to_owned()));
            }
        }
    } else if let Some(local) = object_at(&v1_agents, agent).and_then(|s| object_at(s, "permission"))
    {
        all_rules.extend(v1_rules_from_object(local));
    }
    all_rules
        .into_iter()
        .rev()
        .find(|(pat, res_pat, _)| {
            opencode_wildcard_matches(pat, &action) && opencode_wildcard_matches(res_pat, resource)
        })
        .map(|(_, _, effect)| effect)
        .unwrap_or_else(|| "allow".to_owned())
}

/// Evaluates the effective OpenCode decision for `(agent, tool)` with resource `*`
/// across global config, optional `OPENCODE_PERMISSION`, and per-agent rules.
fn effective_tool(config: &str, env: Option<&str>, agent: &str, tool: &str) -> String {
    effective_tool_layers(&[config], env, agent, tool, "*")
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
    let xdg_doc = format!(
        r#"{{"permission":{{"{EXPLORE_ACTION}":"deny"}},"agent":{{"build":{{"permission":{{"edit":"deny"}}}},"reviewer":{{"permission":{{"edit":"deny"}}}}}}}}"#
    );
    for (label, project_layer, expect_v2) in [
        ("unparseable-project", r#"{"provider": broken"#, false),
        ("sentinel-agents", r#"{"agents":{file:./agents.json}}"#, true),
        ("sentinel-permission", r#"{"permission":{env:PERM}}"#, false),
    ] {
        let agents = fixture_agents(Some(&xdg_doc), None, Some(project_layer));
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
    let disk_deny = format!(r#"{{"permission":{{"{EXPLORE_ACTION}":"deny"}}}}"#);
    let agents = fixture_agents(Some(&disk_deny), None, None);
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

fn fixture_agents(
    xdg_json: Option<&str>,
    reviewer_md: Option<&str>,
    repo_json: Option<&str>,
) -> OpenCodeAgents {
    let fixture = Fixture::new();
    let xdg = fixture.0.join("xdg");
    let repo = fixture.0.join("repo");
    fs::create_dir_all(xdg.join("opencode/agents")).unwrap();
    fs::create_dir_all(repo.join(".git")).unwrap();
    if let Some(json) = xdg_json {
        fs::write(xdg.join("opencode/opencode.json"), json).unwrap();
    }
    if let Some(md) = reviewer_md {
        fs::write(xdg.join("opencode/agents/reviewer.md"), md).unwrap();
    }
    if let Some(json) = repo_json {
        fs::write(repo.join("opencode.json"), json).unwrap();
    }
    let env = OpenCodeEnv {
        xdg_config: Some(xdg),
        ..Default::default()
    };
    opencode_all_agents_with_env(Some(&repo), &env)
}

#[test]
fn launch_path_mixed_and_scoped_resource_denies_fail_closed_in_standard_and_full_access() {
    let other_action = format!("{TOOL_PERMISSION_PREFIX}{OTHER_TOOL}");
    let resource_denies = [
        format!(r#"{{"permission":{{"{TOOL_RUN_ACTION}":{{"*":"deny","hello":"allow"}}}}}}"#),
        format!(r#"{{"permission":{{"{TOOL_RUN_ACTION}":{{"hello":"allow","deploy":"deny"}}}}}}"#),
        format!(r#"{{"permission":{{"{TOOL_RUN_ACTION}":{{"*":"allow","deploy":"deny"}}}}}}"#),
        format!(r#"{{"permission":{{"{TOOL_RUN_ACTION}":{{"*":"ask","deploy":"deny"}}}}}}"#),
        format!(r#"{{"permission":{{"{TOOL_RUN_ACTION}":{{"deploy":"deny","hello":"ask"}}}}}}"#),
        format!(r#"{{"permission":{{"{TOOL_RUN_ACTION}":{{"deploy":"deny"}}}}}}"#),
        format!(
            r#"{{"permissions":[{{"action":"{TOOL_RUN_ACTION}","resource":"hello","effect":"allow"}},{{"action":"{TOOL_RUN_ACTION}","resource":"deploy","effect":"deny"}}]}}"#
        ),
    ];

    for mode in ["standard", "full"] {
        for rule_doc in &resource_denies {
            // 1. Mixed/scoped resource deny on disk + clean inline launch.
            let agents = fixture_agents(Some(rule_doc), None, None);
            let (config, perm) = mode_launch(mode, "{}", None, &agents);
            assert!(perm.is_none(), "{mode} disk {rule_doc}: {config}");
            for agent in ["unconfigured", "build", "plan", "general", "explore"] {
                for res in ["*", "hello", "deploy"] {
                    assert_eq!(
                        effective_tool_layers(&[rule_doc, &config], None, agent, TOOL_RUN, res),
                        "deny",
                        "{mode} disk {agent}/{res} must fail closed for {rule_doc}: {config}"
                    );
                }
                assert_eq!(
                    effective_tool_layers(&[rule_doc, &config], None, agent, OTHER_TOOL, "*"),
                    "allow",
                    "{mode} disk unrelated tool should stay granted: {config}"
                );
            }

            // 2. Mixed/scoped resource deny directly in inline OPENCODE_CONFIG_CONTENT.
            let (inline_cfg, inline_perm) =
                mode_launch(mode, rule_doc, None, &OpenCodeAgents::default());
            assert!(inline_perm.is_none(), "{mode} inline {rule_doc}: {inline_cfg}");
            for agent in ["unconfigured", "build", "plan", "general", "explore"] {
                for res in ["*", "hello", "deploy"] {
                    assert_eq!(
                        effective_tool_layers(&[&inline_cfg], None, agent, TOOL_RUN, res),
                        "deny",
                        "{mode} inline {agent}/{res} must fail closed for {rule_doc}: {inline_cfg}"
                    );
                }
            }
        }

        // 3. Sentinel alongside literal deny inside a V1 resource map, cross-layer V1 object
        // merge (`{"*":"allow","deploy":"deny"}` + `{"*":"allow"}`), and later broken layer.
        for (xdg_doc, repo_doc, expect_other_withheld) in [
            (
                format!(r#"{{"permission":{{"{TOOL_RUN_ACTION}":{{"deploy":"deny","hello":{{env:EFF}}}}}}}}"#),
                "{}".to_owned(),
                false,
            ),
            (
                format!(r#"{{"permission":{{"{TOOL_RUN_ACTION}":{{{{env:KEY}}:"allow","deploy":"deny"}}}}}}"#),
                "{}".to_owned(),
                false,
            ),
            (
                format!(r#"{{"permission":{{"{TOOL_RUN_ACTION}":{{"*":"allow","deploy":"deny"}}}}}}"#),
                format!(r#"{{"permission":{{"{TOOL_RUN_ACTION}":{{"*":"allow"}}}}}}"#),
                false,
            ),
            (
                format!(r#"{{"permission":{{"{TOOL_RUN_ACTION}":{{"hello":"allow","deploy":"deny"}}}}}}"#),
                r#"{"broken": "#.to_owned(),
                true,
            ),
        ] {
            let agents = fixture_agents(Some(&xdg_doc), None, Some(&repo_doc));
            let (config, _) = mode_launch(mode, "{}", None, &agents);
            for res in ["*", "hello", "deploy"] {
                assert_eq!(
                    effective_tool_layers(&[&config], None, "build", TOOL_RUN, res),
                    "deny",
                    "{mode} {xdg_doc} -> {repo_doc}: {config}"
                );
            }
            assert_eq!(
                !config.contains(&other_action),
                expect_other_withheld,
                "{mode} {xdg_doc} -> {repo_doc}: {config}"
            );
        }

        // Clearing one literal deny does not drop a sibling sentinel resource or opaque layer.
        for layers in [
            vec![
                format!(r#"{{"permission":{{"{TOOL_RUN_ACTION}":{{"deploy":"deny","other":{{env:EFF}}}}}}}}"#),
                format!(r#"{{"permission":{{"{TOOL_RUN_ACTION}":{{"deploy":"allow"}}}}}}"#),
            ],
            vec![
                format!(r#"{{"permission":{{"{TOOL_RUN_ACTION}":{{"*":"allow","secret":{{env:EFF}}}}}}}}"#),
                format!(r#"{{"permission":{{"{TOOL_RUN_ACTION}":{{"*":"allow"}}}}}}"#),
            ],
            vec![
                format!(r#"{{"permission":{{"{TOOL_RUN_ACTION}":{{"*":"allow","deploy":"deny"}}}}}}"#),
                r#"{"permission":{env:PERM}}"#.to_owned(),
                format!(r#"{{"permission":{{"{TOOL_RUN_ACTION}":{{"deploy":"allow"}}}}}}"#),
            ],
        ] {
            let refs: Vec<&str> = layers.iter().map(String::as_str).collect();
            let rules = discover_layers(&refs);
            assert_eq!(rules.effect(TOOL_RUN, None), None, "{layers:?}");
            assert_eq!(rules.effect(TOOL_RUN, Some("build")), None, "{layers:?}");
        }

        // 4. Preserved: later whole-tool `*`: allow overrides earlier resource deny, per-agent
        // mixed resource deny fails closed on that agent, and explicit agent overrides win.
        let reallowed =
            format!(r#"{{"permission":{{"{TOOL_RUN_ACTION}":{{"deploy":"deny","*":"allow"}}}}}}"#);
        let (reallowed_cfg, _) = mode_launch(mode, &reallowed, None, &OpenCodeAgents::default());
        assert_eq!(effective_tool_layers(&[&reallowed_cfg], None, "build", TOOL_RUN, "deploy"), "allow");

        let agent_mixed = format!(
            r#"{{"agent":{{"reviewer":{{"permission":{{"{TOOL_RUN_ACTION}":{{"hello":"allow","deploy":"deny"}}}}}}}}}}"#
        );
        let (agent_cfg, _) = mode_launch(mode, &agent_mixed, None, &OpenCodeAgents::default());
        assert_eq!(effective_tool_layers(&[&agent_cfg], None, "reviewer", TOOL_RUN, "hello"), "deny");
        assert_eq!(effective_tool_layers(&[&agent_cfg], None, "build", TOOL_RUN, "hello"), "allow");

        let override_xdg = format!(
            r#"{{"permission":{{"{TOOL_RUN_ACTION}":{{"hello":"allow","deploy":"deny"}}}},"agent":{{"reviewer":{{"permission":{{"{TOOL_RUN_ACTION}":"allow"}}}}}}}}"#
        );
        let agents = fixture_agents(Some(&override_xdg), None, None);
        let inline_ask =
            format!(r#"{{"agent":{{"plan":{{"permission":{{"{TOOL_RUN_ACTION}":"ask"}}}}}}}}"#);
        let (override_cfg, _) = mode_launch(mode, &inline_ask, None, &agents);
        assert_eq!(effective_tool(&override_cfg, None, "build", TOOL_RUN), "deny");
        assert_eq!(effective_tool(&override_cfg, None, "reviewer", TOOL_RUN), "allow");
        assert_eq!(effective_tool(&override_cfg, None, "plan", TOOL_RUN), "ask");
    }
}

#[test]
fn launch_path_unusable_inline_folds_agent_read_and_tool_denies_into_permission_env() {
    let tool_run_trailing = trailing_key(TOOL_RUN_ACTION);
    let explore_trailing = trailing_key(EXPLORE_ACTION);
    let other_action = format!("{TOOL_PERMISSION_PREFIX}{OTHER_TOOL}");

    for (mode, launch_fn) in [
        (
            "standard",
            standard_access_launch
                as fn(&str, Option<&str>, &OpenCodeAgents) -> (String, Option<String>),
        ),
        ("full", full_access_launch),
    ] {
        for (inline_sentinel, expect_other_granted) in [
            (r#"{"permission":{"*":"allow"},"agents":{file:./agents.json}}"#, false),
            (r#"{"agents":{"build":{"permissions":{file:./p.json}}}}"#, true),
        ] {
            // 1. Disk JSON and Markdown per-agent read restrictions fold into OPENCODE_PERMISSION.
            for use_markdown in [false, true] {
                let agents = if use_markdown {
                    fixture_agents(None, Some("---\npermission:\n  read: deny\n---\nNo reads"), None)
                } else {
                    fixture_agents(
                        Some(r#"{"agent":{"reviewer":{"permission":{"read":"deny"}}}}"#),
                        None,
                        None,
                    )
                };
                let (out_inline, perm) = launch_fn(inline_sentinel, None, &agents);
                assert_eq!(out_inline, inline_sentinel, "{mode}/{use_markdown}");
                let perm_str = perm.expect("OPENCODE_PERMISSION must be created");
                let perm_val: serde_json::Value = serde_json::from_str(&perm_str).unwrap();
                assert_eq!(perm_val[EXPLORE_ACTION], "deny", "{mode}: {perm_val}");
                assert_eq!(perm_val[&explore_trailing], "deny", "{mode}: {perm_val}");
                assert_eq!(
                    perm_val.get(&other_action).and_then(|v| v.as_str()) == Some("allow"),
                    expect_other_granted,
                    "{mode}: {perm_val}"
                );
                assert_eq!(
                    effective_tool(&out_inline, Some(&perm_str), "reviewer", EXPLORE_TOOL),
                    "deny"
                );
            }

            // 2. Disk JSON (exact + mixed resource + v2) and Markdown per-agent explicit tool
            // denies fold into OPENCODE_PERMISSION even when existing OPENCODE_PERMISSION allows.
            for disk_agent_deny in [
                Some(format!(
                    r#"{{"agent":{{"reviewer":{{"permission":{{"{TOOL_RUN_ACTION}":"deny"}}}}}}}}"#
                )),
                Some(format!(
                    r#"{{"agent":{{"reviewer":{{"permission":{{"{TOOL_RUN_ACTION}":{{"hello":"allow","deploy":"deny"}}}}}}}}}}"#
                )),
                Some(format!(
                    r#"{{"agents":{{"reviewer":{{"permissions":[{{"action":"{TOOL_RUN_ACTION}","resource":"*","effect":"deny"}}]}}}}}}"#
                )),
                None,
            ] {
                let md = format!("---\npermission:\n  {TOOL_RUN_ACTION}: deny\n---\nDeny tool");
                let agents = match &disk_agent_deny {
                    Some(json) => fixture_agents(Some(json), None, None),
                    None => fixture_agents(None, Some(&md), None),
                };
                let env_tool_allow = format!(r#"{{"{TOOL_RUN_ACTION}":"allow"}}"#);
                for existing_perm in [None, Some(r#"{"*":"allow"}"#), Some(env_tool_allow.as_str())]
                {
                    let (out_inline, perm) = launch_fn(inline_sentinel, existing_perm, &agents);
                    let perm_str = perm.expect("OPENCODE_PERMISSION must carry folded deny");
                    let perm_val: serde_json::Value = serde_json::from_str(&perm_str).unwrap();
                    assert_eq!(perm_val[TOOL_RUN_ACTION], "deny", "{mode}: {perm_val}");
                    assert_eq!(perm_val[&tool_run_trailing], "deny", "{mode}: {perm_val}");
                    assert_eq!(
                        effective_tool(&out_inline, Some(&perm_str), "build", TOOL_RUN),
                        "deny"
                    );
                }
            }
        }

        // 3. Inline-only per-agent read restriction and tool deny alongside structural sentinel.
        let inline_agent_rules = format!(
            r#"{{"permission":{{"*":"allow"}},"agent":{{"reviewer":{{"permission":{{"read":"deny","{TOOL_RUN_ACTION}":"deny"}}}}}},"agents":{{file:./agents.json}}}}"#
        );
        let (_, perm) = launch_fn(&inline_agent_rules, None, &OpenCodeAgents::default());
        let perm_val: serde_json::Value = serde_json::from_str(&perm.unwrap()).unwrap();
        assert_eq!(perm_val[EXPLORE_ACTION], "deny", "{mode}: {perm_val}");
        assert_eq!(perm_val[TOOL_RUN_ACTION], "deny", "{mode}: {perm_val}");
        assert!(perm_val.get(&other_action).is_none(), "{mode}: {perm_val}");
    }
}

#[test]
fn launch_path_unparseable_inline_creates_permission_env_for_denies_in_standard_and_full_access() {
    let broken_inline = r#"{"broken": "#;
    let project_allow = r#"{"permission":{"*":"allow"}}"#;
    let explore_trailing = trailing_key(EXPLORE_ACTION);
    let tool_run_trailing = trailing_key(TOOL_RUN_ACTION);
    let other_action = format!("{TOOL_PERMISSION_PREFIX}{OTHER_TOOL}");

    for (mode, launch_fn) in [
        ("standard", standard_access_launch as fn(&str, Option<&str>, &OpenCodeAgents) -> (String, Option<String>)),
        ("full", full_access_launch),
    ] {
        // 1. Disk global `read: deny` + project `"*": "allow"` + unparseable inline config.
        let disk_read_deny = r#"{"permission":{"read":"deny"}}"#;
        let agents = fixture_agents(Some(disk_read_deny), None, Some(project_allow));

        for existing_perm in [None, Some("not-json"), Some(r#""allow""#), Some(r#"{"*":"allow"}"#)] {
            let (out_inline, perm) = launch_fn(broken_inline, existing_perm, &agents);
            assert_eq!(out_inline, broken_inline, "{mode}");
            let perm_str = perm.expect("OPENCODE_PERMISSION must be created for disk read deny");
            let perm_val: serde_json::Value = serde_json::from_str(&perm_str).unwrap();
            assert_eq!(perm_val[EXPLORE_ACTION], "deny", "{mode}/{existing_perm:?}: {perm_val}");
            assert_eq!(perm_val[&explore_trailing], "deny", "{mode}/{existing_perm:?}: {perm_val}");
            assert!(perm_val.get(TOOL_RUN_ACTION).is_none(), "{perm_val}");
            assert!(perm_val.get(&other_action).is_none(), "{perm_val}");
            let layers = [disk_read_deny, project_allow, &out_inline];
            for agent in ["unconfigured", "build", "plan", "general", "explore", "reviewer"] {
                assert_eq!(
                    effective_tool_layers(&layers, Some(&perm_str), agent, EXPLORE_TOOL, "*"),
                    "deny",
                    "{mode}/{agent} must keep explore deny over project `*`: allow"
                );
            }
        }

        // 2. Disk per-agent read deny + disk mixed-resource tool deny + project `"*": "allow"` +
        // unparseable inline config also creates OPENCODE_PERMISSION with both denies.
        let disk_mixed_deny =
            format!(r#"{{"permission":{{"{TOOL_RUN_ACTION}":{{"hello":"allow","deploy":"deny"}}}}}}"#);
        let agents = fixture_agents(
            Some(&disk_mixed_deny),
            Some("---\npermission:\n  read: deny\n---\nNo reads"),
            Some(project_allow),
        );
        let (out_inline, perm) = launch_fn(broken_inline, None, &agents);
        assert_eq!(out_inline, broken_inline);
        let perm_str = perm.expect("OPENCODE_PERMISSION must be created");
        let perm_val: serde_json::Value = serde_json::from_str(&perm_str).unwrap();
        assert_eq!(perm_val[EXPLORE_ACTION], "deny", "{mode}: {perm_val}");
        assert_eq!(perm_val[&explore_trailing], "deny", "{mode}: {perm_val}");
        assert_eq!(perm_val[TOOL_RUN_ACTION], "deny", "{mode}: {perm_val}");
        assert_eq!(perm_val[&tool_run_trailing], "deny", "{mode}: {perm_val}");
        assert!(perm_val.get(&other_action).is_none(), "{mode}: {perm_val}");
        let layers = [disk_mixed_deny.as_str(), project_allow, &out_inline];
        for res in ["*", "hello", "deploy"] {
            assert_eq!(effective_tool_layers(&layers, Some(&perm_str), "build", TOOL_RUN, res), "deny");
        }
    }
}
