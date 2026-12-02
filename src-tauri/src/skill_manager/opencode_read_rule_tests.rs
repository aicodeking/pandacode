//! A user's `deny` or `ask` for OpenCode's own `read`, `grep`, `glob` or `list` permission
//! withholds the explore grant (the explorer reads without those permissions) and leaves the
//! other bound-tool grants alone, wherever the rule comes from.
use super::*;

const EXPLORE: &str = "pandacode_explore";
const SERVED: [&str; 2] = [EXPLORE, "pandacode_tool_list"];

fn mode_policy(mode: &str) -> serde_json::Value {
    match mode {
        "full" => serde_json::json!({"*":"allow"}),
        "plan" => serde_json::json!({"*":"deny","read":"allow","glob":"allow","grep":"allow","list":"allow","external_directory":"ask"}),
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
fn launch_with(mode: &str, inline: &str, permission: Option<&str>, agents: &OpenCodeAgents) -> (serde_json::Value, Option<String>) {
    let configured = opencode_enforcement_with(inline, &BTreeSet::new(), agents, Some(&mode_policy(mode)));
    let (out, permission) = opencode_tool_grants_with(&configured, permission, &SERVED, agents).unwrap();
    (serde_json::from_str(&out).unwrap(), permission)
}

fn launch(mode: &str, inline: &str) -> serde_json::Value {
    launch_with(mode, inline, None, &agents_with(OpenCodeToolRules::default(), false)).0
}

/// Whether `scope` (a v1 `permission` object or a v2 `permissions` array holder) grants `tool`.
fn grants(scope: &serde_json::Value, tool: &str) -> bool {
    let action = format!("{TOOL_PERMISSION_PREFIX}{tool}");
    let v1 = scope["permission"][&action] == "allow";
    let v2 = scope["permissions"].as_array().is_some_and(|rules| {
        rules.iter().any(|rule| rule["action"] == action.as_str() && rule["effect"] == "allow")
    });
    v1 || v2
}

fn agent<'a>(config: &'a serde_json::Value, name: &str) -> &'a serde_json::Value {
    if config["agents"][name].is_object() { &config["agents"][name] } else { &config["agent"][name] }
}

#[test]
fn a_top_level_read_deny_or_ask_withholds_only_the_explore_grant() {
    for mode in ["standard", "full", "plan"] {
        for rule in [
            r#"{"permission":{"read":"deny"}}"#,
            r#"{"permission":{"grep":"ask"}}"#,
            r#"{"permission":{"glob":{"*":"allow","**/.env":"deny"}}}"#,
            r#"{"permission":{"list *":"deny"}}"#,
            r#"{"permission":{"Gr*":"deny"}}"#,
        ] {
            let config = launch(mode, rule);
            for scope in [&config, agent(&config, "build"), agent(&config, "plan"), agent(&config, "reviewer")] {
                assert!(!grants(scope, EXPLORE), "{mode} {rule}: {scope}");
                assert!(grants(scope, "pandacode_tool_list"), "{mode} {rule}: other grants stay");
            }
            // The mode, not the kept rule, still decides OpenCode's own read tool.
            if mode == "plan" {
                assert_eq!(config["permission"]["read"], "allow", "{rule}");
            }
        }
    }
}

#[test]
fn an_allow_or_no_read_rule_keeps_the_explore_grant() {
    for rule in [
        "{}",
        r#"{"permission":{"read":"allow","grep":"allow","glob":{"*":"allow"},"list":"allow"}}"#,
        r#"{"permission":{"edit":"deny","bash":"ask"}}"#,
        r#"{"agent":{"build":{"permission":{"read":"allow"}}}}"#,
    ] {
        let config = launch("standard", rule);
        assert!(grants(&config, EXPLORE), "{rule}");
        assert!(grants(agent(&config, "build"), EXPLORE), "{rule}");
    }
}

#[test]
fn an_agent_read_rule_withholds_explore_for_that_agent_only() {
    for agent_name in ["build", "plan"] {
        let inline = format!(r#"{{"agent":{{"{agent_name}":{{"permission":{{"list":"ask"}}}}}}}}"#);
        let config = launch("standard", &inline);
        assert!(!grants(agent(&config, agent_name), EXPLORE), "{agent_name}");
        assert!(grants(agent(&config, agent_name), "pandacode_tool_list"), "{agent_name}");
        assert!(grants(&config, EXPLORE), "{agent_name}: the top level keeps it");
        assert!(grants(agent(&config, "reviewer"), EXPLORE), "{agent_name}: other agents keep it");
    }
}

#[test]
fn disk_and_environment_read_rules_withhold_explore() {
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
        "{ not json",
    ] {
        let (config, _) = launch_with("full", "{}", None, &disk(text));
        assert!(!grants(agent(&config, "build"), EXPLORE), "{text}");
    }
    let (config, _) = launch_with("full", "{}", None, &disk(r#"{"permission":{"read":"deny"}}"#));
    assert!(grants(agent(&config, "build"), "pandacode_tool_list"), "other grants stay");
    let (config, _) = launch_with("full", "{}", None, &disk(r#"{"permission":{"read":"allow"}}"#));
    assert!(grants(agent(&config, "build"), EXPLORE), "a disk allow keeps the grant");

    let none = agents_with(OpenCodeToolRules::default(), false);
    let (config, permission) = launch_with("standard", "{}", Some(r#"{"read":"ask"}"#), &none);
    let permission: serde_json::Value = serde_json::from_str(&permission.unwrap()).unwrap();
    let explore = format!("{TOOL_PERMISSION_PREFIX}{EXPLORE}");
    assert!(permission.get(&explore).is_none(), "{permission}");
    assert_eq!(permission[format!("{TOOL_PERMISSION_PREFIX}pandacode_tool_list")], "allow");
    assert!(!grants(&config, EXPLORE));
    let (_, permission) = launch_with("standard", "{}", Some(r#"{"read":"allow"}"#), &none);
    assert!(permission.unwrap().contains(&explore), "an environment allow keeps the grant");
}

#[test]
fn native_v2_read_rules_withhold_explore() {
    let config = launch("standard", r#"{"permissions":[{"action":"read","resource":"*.pem","effect":"deny"}]}"#);
    assert!(!grants(&config, EXPLORE), "{config}");
    assert!(grants(&config, "pandacode_tool_list"), "{config}");
    let config = launch("standard", r#"{"permissions":[{"action":"read","effect":"allow"}]}"#);
    assert!(grants(&config, EXPLORE), "{config}");
}

#[test]
fn read_rules_are_kept_through_the_mode_rewrite_under_their_alias() {
    assert_eq!(served_tool_withhold("read", true).as_deref(), Some("read *"));
    assert_eq!(served_tool_withhold("list *", true).as_deref(), Some("list *"));
    assert_eq!(served_tool_withhold("Gr*", true).as_deref(), Some("Gr*"));
    assert_eq!(served_tool_withhold("read", false), None);
    assert_eq!(served_tool_withhold("edit", true), None);
    assert_eq!(served_tool_withhold("*", true).as_deref(), Some("pandacode_architect_*"));
    assert!(read_permission_rule("GLOB") && read_permission_rule("l?st") && !read_permission_rule("lsp"));
}
