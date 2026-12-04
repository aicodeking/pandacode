//! A user's `deny` or `ask` for OpenCode's own `read`, `grep`, `glob` or `list` permission
//! denies explore (the explorer reads without those permissions) and leaves the
//! other bound-tool grants alone, wherever the rule comes from.
use super::*;

const EXPLORE: &str = "pandacode_explore";
const SERVED: [&str; 2] = [EXPLORE, "pandacode_tool_list"];

fn mode_policy(mode: &str) -> serde_json::Value {
    match mode {
        "full" => serde_json::json!({"*":"allow"}),
        "plan" => {
            serde_json::json!({"*":"deny","read":"allow","glob":"allow","grep":"allow","list":"allow","external_directory":"ask"})
        }
        _ => serde_json::json!({"*":"ask","read":"allow","glob":"allow","grep":"allow"}),
    }
}

fn agents_with(tool_rules: OpenCodeToolRules, has_v2_permissions: bool) -> OpenCodeAgents {
    OpenCodeAgents {
        names: BTreeSet::from(["reviewer".into()]),
        complete: true,
        has_v2_permissions,
        tool_rules,
        ..Default::default()
    }
}

/// Mode first, then grants, as a launch does; returns the inline config and permission env.
fn launch_with(
    mode: &str,
    inline: &str,
    permission: Option<&str>,
    agents: &OpenCodeAgents,
) -> (String, Option<String>) {
    let configured =
        opencode_enforcement_with(inline, &BTreeSet::new(), agents, Some(&mode_policy(mode)));
    opencode_tool_grants_with(&configured, permission, &SERVED, agents).unwrap()
}

fn launch(mode: &str, inline: &str) -> String {
    launch_with(
        mode,
        inline,
        None,
        &agents_with(OpenCodeToolRules::default(), false),
    )
    .0
}

fn object_at<'a>(scope: &'a Object, key: &str) -> Option<&'a Object> {
    match scope.get(key) {
        Some(Json::Object(object)) => Some(object),
        _ => None,
    }
}

/// Replay the launch permission precedence for a tool call with resource `*`.
/// V1 merges environment values into the global config, keeping existing key positions.
/// Native V2 uses ordered arrays. In either schema, the agent follows the global rules.
fn effective_tool(config: &str, env: Option<&str>, agent: &str, tool: &str) -> String {
    let (mut config, _) = parse_opencode_config(config).unwrap();
    let action = format!("{TOOL_PERMISSION_PREFIX}{tool}");
    let matches = |pattern: &str| opencode_wildcard_matches(pattern, &action);
    if let Some(Json::Other(serde_json::Value::Array(global))) = config.get("permissions") {
        assert!(env.is_none(), "native V2 fixture uses config permissions");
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
            Json::Object(rules) => {
                rules
                    .0
                    .iter()
                    .rev()
                    .find_map(|(pattern, effect)| match effect {
                        Json::Other(effect) if opencode_wildcard_matches(pattern, "*") => {
                            effect.as_str()
                        }
                        _ => None,
                    })
            }
        })
        .unwrap_or("allow")
        .to_owned()
}

fn effective_explore(config: &str, env: Option<&str>, agent: &str) -> String {
    effective_tool(config, env, agent, EXPLORE)
}

#[test]
fn top_level_read_restrictions_deny_explore_after_mode_wildcards() {
    for mode in ["standard", "full", "plan"] {
        for rule in [
            r#"{"permission":{"read":"deny"}}"#,
            r#"{"permission":{"grep":"deny"}}"#,
            r#"{"permission":{"read":"ask"}}"#,
            r#"{"permission":{"glob":{"*":"allow","**/.env":"deny"}}}"#,
            r#"{"permission":{"list *":"deny"}}"#,
            r#"{"permission":{"Gr*":"deny"}}"#,
        ] {
            let config = launch(mode, rule);
            for agent in ["unconfigured", "build", "plan", "reviewer"] {
                assert_eq!(
                    effective_explore(&config, None, agent),
                    "deny",
                    "{mode} {agent} {rule}: {config}"
                );
                assert_eq!(
                    effective_tool(&config, None, agent, "pandacode_tool_list"),
                    "allow",
                    "{mode} {agent} {rule}"
                );
            }
            // The mode, not the kept rule, still decides OpenCode's own read tool.
            if mode == "plan" {
                let config: serde_json::Value = serde_json::from_str(&config).unwrap();
                assert_eq!(config["permission"]["read"], "allow", "{rule}");
            }
        }
    }
}

#[test]
fn unrestricted_reads_keep_the_effective_explore_allow() {
    for mode in ["standard", "full", "plan"] {
        for rule in [
            "{}",
            r#"{"permission":{"read":"allow","grep":"allow","glob":{"*":"allow"},"list":"allow"}}"#,
            r#"{"permission":{"edit":"deny","bash":"ask"}}"#,
            r#"{"agent":{"build":{"permission":{"read":"allow"}}}}"#,
        ] {
            let config = launch(mode, rule);
            for agent in ["unconfigured", "build", "reviewer"] {
                assert_eq!(
                    effective_explore(&config, None, agent),
                    "allow",
                    "{mode} {agent} {rule}"
                );
            }
        }
    }
}

#[test]
fn agent_read_deny_beats_inherited_explore_allow() {
    for agent in ["build", "plan", "reviewer"] {
        let inline =
            format!(r#"{{"agent":{{"{agent}":{{"permission":{{"*":"allow","read":"deny"}}}}}}}}"#);
        let config = launch("standard", &inline);
        assert_eq!(
            effective_explore(&config, None, agent),
            "deny",
            "{agent}: {config}"
        );
        assert_eq!(
            effective_tool(&config, None, agent, "pandacode_tool_list"),
            "allow",
            "{agent}"
        );
        assert_eq!(
            effective_explore(&config, None, "unconfigured"),
            "allow",
            "{agent}"
        );
        assert_eq!(
            effective_explore(&config, None, "general"),
            "allow",
            "{agent}"
        );
    }
}

#[test]
fn global_read_deny_beats_explicit_agent_explore_allow() {
    let inline = r#"{"permission":{"read":"deny"},"agent":{"reviewer":{"permission":{"pandacode_architect_pandacode_explore":"allow"}}}}"#;
    let config = launch("full", inline);
    assert_eq!(
        effective_explore(&config, None, "reviewer"),
        "deny",
        "{config}"
    );
}

#[test]
fn disk_and_environment_read_rules_deny_explore() {
    let disk = |text: &str| {
        let mut rules = OpenCodeToolRules::default();
        let (mut v2, mut v2_agents) = (false, BTreeSet::new());
        discover_opencode_config(text, &mut |_| {}, &mut rules, &mut v2, &mut v2_agents);
        agents_with(rules, v2)
    };
    for text in [
        r#"{"permission":{"read":"deny"}}"#,
        r#"{"permission":{"grep":{"*.secret":"ask"}}}"#,
        r#"{"permissions":[{"action":"glob","resource":"private/**","effect":"deny"}]}"#,
        r#"{"agent":{"build":{"permission":{"read":"deny"}}}}"#,
    ] {
        let (config, _) = launch_with("full", "{}", None, &disk(text));
        assert_eq!(
            effective_explore(&config, None, "build"),
            "deny",
            "{text}: {config}"
        );
    }
    let (config, _) = launch_with(
        "full",
        "{}",
        None,
        &disk(r#"{"permission":{"read":"deny"}}"#),
    );
    assert_eq!(
        effective_tool(&config, None, "build", "pandacode_tool_list"),
        "allow"
    );
    let (config, _) = launch_with(
        "full",
        "{}",
        None,
        &disk(r#"{"permission":{"read":"allow"}}"#),
    );
    assert_eq!(effective_explore(&config, None, "build"), "allow");

    let none = agents_with(OpenCodeToolRules::default(), false);
    let (config, permission) =
        launch_with("full", "{}", Some(r#"{"*":"allow","read":"ask"}"#), &none);
    for agent in ["unconfigured", "build"] {
        assert_eq!(
            effective_explore(&config, permission.as_deref(), agent),
            "deny"
        );
        assert_eq!(
            effective_tool(&config, permission.as_deref(), agent, "pandacode_tool_list"),
            "allow"
        );
    }
    let (config, permission) = launch_with("standard", "{}", Some(r#"{"read":"allow"}"#), &none);
    assert_eq!(
        effective_explore(&config, permission.as_deref(), "unconfigured"),
        "allow"
    );
}

#[test]
fn native_v2_read_rules_deny_explore_after_mode_wildcards() {
    let config = launch(
        "standard",
        r#"{"permissions":[{"action":"read","resource":"*.pem","effect":"deny"}]}"#,
    );
    assert_eq!(
        effective_explore(&config, None, "build"),
        "deny",
        "{config}"
    );
    assert_eq!(
        effective_tool(&config, None, "build", "pandacode_tool_list"),
        "allow",
        "{config}"
    );
    let config = launch(
        "standard",
        r#"{"permissions":[{"action":"read","effect":"allow"}]}"#,
    );
    assert_eq!(
        effective_explore(&config, None, "build"),
        "allow",
        "{config}"
    );

    let config = launch(
        "full",
        r#"{"agents":{"reviewer":{"permissions":[{"action":"*","resource":"*","effect":"allow"},{"action":"list","resource":"*","effect":"deny"}]}}}"#,
    );
    assert_eq!(
        effective_explore(&config, None, "reviewer"),
        "deny",
        "{config}"
    );
    assert_eq!(
        effective_explore(&config, None, "build"),
        "allow",
        "{config}"
    );
}

#[test]
fn read_rules_are_kept_through_the_mode_rewrite_under_their_alias() {
    assert_eq!(
        served_tool_withhold("read", true).as_deref(),
        Some("read *")
    );
    assert_eq!(
        served_tool_withhold("list *", true).as_deref(),
        Some("list *")
    );
    assert_eq!(served_tool_withhold("Gr*", true).as_deref(), Some("Gr*"));
    assert_eq!(served_tool_withhold("read", false), None);
    assert_eq!(served_tool_withhold("edit", true), None);
    assert_eq!(
        served_tool_withhold("*", true).as_deref(),
        Some("pandacode_architect_*")
    );
    assert!(
        read_permission_rule("GLOB")
            && read_permission_rule("l?st")
            && !read_permission_rule("lsp")
    );
}
