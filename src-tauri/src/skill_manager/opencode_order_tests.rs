//! OpenCode merges config layers keeping the first layer's key order and applies the last
//! matching permission rule; these tests replay that merge on what a launch sends.
use super::*;

/// OpenCode 1.19's config merge (`mergeDeep`): values from the later layer, key order from
/// the earlier one, new keys appended.
fn merge(target: &mut Object, source: Object) {
    for (key, value) in source.0 {
        match (target.0.iter_mut().find(|(k, _)| *k == key), value) {
            (Some((_, Json::Object(old))), Json::Object(new)) => merge(old, new),
            (Some((_, slot)), value) => *slot = value,
            (None, value) => target.0.push((key, value)),
        }
    }
}
fn object(text: &str) -> Object {
    serde_json::from_str(text).unwrap()
}
fn get<'a>(object: &'a Object, key: &str) -> Option<&'a Json> {
    object.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}
/// OpenCode's wildcard match: `*` is any text, `?` one character, and a trailing ` *` also
/// matches the bare word.
fn matches(pattern: &str, text: &str) -> bool {
    fn glob(p: &[u8], t: &[u8]) -> bool {
        match p.split_first() {
            None => t.is_empty(),
            Some((b'*', rest)) => (0..=t.len()).any(|i| glob(rest, &t[i..])),
            Some((b'?', rest)) => !t.is_empty() && glob(rest, &t[1..]),
            Some((c, rest)) => t.first() == Some(c) && glob(rest, &t[1..]),
        }
    }
    glob(pattern.as_bytes(), text.as_bytes())
        || pattern
            .strip_suffix(" *")
            .is_some_and(|base| glob(base.as_bytes(), text.as_bytes()))
}
/// Matching permission keys in OpenCode's order; a string action is a `*` resource pattern.
fn permission_rules(permission: Option<&Json>, tool: &str) -> Vec<(String, String)> {
    let Some(Json::Object(permission)) = permission else {
        return Vec::new();
    };
    let action = |value: &Json| match value {
        Json::Other(action) => action.as_str().unwrap().to_owned(),
        Json::Object(_) => panic!("nested rule"),
    };
    permission
        .0
        .iter()
        .filter(|(key, _)| matches(key, tool))
        .flat_map(|(_, value)| match value {
            Json::Object(rules) => rules
                .0
                .iter()
                .map(|(pattern, value)| (pattern.clone(), action(value)))
                .collect::<Vec<_>>(),
            other => vec![("*".into(), action(other))],
        })
        .collect()
}
/// The action OpenCode takes in `agent`: top-level rules, then the agent's, last
/// match wins.
fn permission_action(config: &Object, agent: &str, tool: &str, resource: &str) -> String {
    let agent_permission = match get(config, "agent") {
        Some(Json::Object(agents)) => match get(agents, agent) {
            Some(Json::Object(agent)) => get(agent, "permission"),
            _ => None,
        },
        _ => None,
    };
    permission_rules(get(config, "permission"), tool)
        .into_iter()
        .chain(permission_rules(agent_permission, tool))
        .rfind(|(pattern, _)| matches(pattern, resource))
        .map(|(_, action)| action)
        .unwrap_or_else(|| "allow".into())
}
fn action(config: &Object, agent: &str, skill: &str) -> String {
    permission_action(config, agent, "skill", skill)
}

#[test]
fn skill_manager_opencode_bound_tool_grants_respect_user_ask_and_wildcard_denies() {
    let tool = "pandacode_architect_pandacode_explore";
    let disabled = BTreeSet::from(["review".into()]);
    let agents = OpenCodeAgents {
        names: BTreeSet::from(["build".into(), "plan".into()]),
        complete: true,
        ..Default::default()
    };
    for (pattern, wildcard) in [
        ("*", "ask"),
        ("*", "deny"),
        ("pandacode_architect_*", "ask"),
        ("pandacode_architect_*", "deny"),
    ] {
        // An earlier config has the exact name before its wildcard; mergeDeep keeps that order.
        let rules = format!(
            r#"{{"{tool}":"ask","{pattern}":"{wildcard}","other_server_*":"ask","bash":{{"*":"ask","deploy *":"deny"}},"skill":{{"review":"allow","*":"allow"}}}}"#
        );
        let project = r#"{"permission":RULES,"agent":{"build":{"permission":RULES},"plan":{"permission":RULES}}}"#
            .replace("RULES", &rules);
        // The project file is read from disk, as a launch scan does.
        let mut discovered = agents.clone();
        discover_opencode_config(
            &project,
            &mut |_: Option<&str>| {},
            &mut discovered.tool_rules,
            &mut false,
            &mut BTreeSet::new(),
        );
        for existing in [None, Some(rules.as_str())] {
            let launch = opencode_launch_with("{}", existing, &disabled, &agents);
            let (inline, permission) = opencode_tool_grants_with(
                &launch.content,
                launch.permission.as_deref(),
                &["pandacode_explore"],
                &discovered,
            )
            .unwrap();
            let permission = permission.unwrap();
            // The user's ask or deny matches the tool, so no layer carries a PandaCode grant.
            for layer in [&inline, &permission] {
                assert!(!layer.contains(&format!(r#""{tool}":"allow""#)), "{pattern}: {layer}");
                assert!(!layer.contains(&format!("{tool} *")), "{pattern}={wildcard}: {layer}");
            }
            let permission_layer = format!(r#"{{"permission":{permission}}}"#);
            let mut env_config = object(&format!(r#"{{"permission":{rules}}}"#));
            merge(&mut env_config, object(&permission_layer));
            assert_eq!(
                permission_action(&env_config, "unconfigured", tool, "*"),
                wildcard
            );
            let mut config = object(&project);
            merge(&mut config, object(&inline));
            merge(&mut config, object(&permission_layer));
            let merged = serde_json::to_string(&config).unwrap();
            // Existing rule order and nested command limits remain intact.
            assert!(merged.contains(&format!(
                r#""{tool}":"ask","{pattern}":"{wildcard}","other_server_*":"ask","bash":{{"*":"ask","deploy *":"deny"}}"#
            )), "{merged}");
            for agent in ["build", "plan", "unconfigured"] {
                for name in [
                    tool.to_owned(),
                    format!("{tool} arguments"),
                    format!("{tool}2"),
                    format!("{tool}_other"),
                    "pandacode_architect_pandacode_tool_run".into(),
                ] {
                    assert_eq!(
                        permission_action(&config, agent, &name, "*"),
                        wildcard,
                        "{agent}: {name}: {merged}"
                    );
                }
                assert_eq!(
                    permission_action(&config, agent, "other_server_tool", "*"),
                    "ask"
                );
                assert_eq!(
                    permission_action(&config, agent, "bash", "deploy production"),
                    "deny"
                );
                assert_eq!(permission_action(&config, agent, "bash", "pwd"), "ask");
                assert_eq!(
                    action(&config, agent, "review"),
                    "deny",
                    "{agent}: {merged}"
                );
                assert_eq!(action(&config, agent, "other"), "allow");
            }
        }
    }
}

#[test]
fn skill_manager_opencode_bound_tool_grants_stay_last_after_wildcard_allows() {
    let tool = "pandacode_architect_pandacode_explore";
    let disabled = BTreeSet::from(["review".into()]);
    let agents = OpenCodeAgents {
        names: BTreeSet::from(["build".into(), "plan".into()]),
        complete: true,
        ..Default::default()
    };
    // A wildcard allow is not a withhold: the exact grants still end every layer.
    let rules = format!(
        r#"{{"{tool} *":"allow","pandacode_architect_*":"allow","other_server_*":"ask","skill":{{"review":"allow"}}}}"#
    );
    let project = r#"{"permission":RULES,"agent":{"build":{"permission":RULES}}}"#
        .replace("RULES", &rules);
    let mut discovered = agents.clone();
    discover_opencode_config(
        &project,
        &mut |_: Option<&str>| {},
        &mut discovered.tool_rules,
        &mut false,
        &mut BTreeSet::new(),
    );
    let launch = opencode_launch_with("{}", Some(&rules), &disabled, &agents);
    let (inline, permission) = opencode_tool_grants_with(
        &launch.content,
        launch.permission.as_deref(),
        &["pandacode_explore"],
        &discovered,
    )
    .unwrap();
    let mut config = object(&project);
    merge(&mut config, object(&inline));
    merge(&mut config, object(&format!(r#"{{"permission":{}}}"#, permission.unwrap())));
    for agent in ["build", "plan", "unconfigured"] {
        assert_eq!(permission_action(&config, agent, tool, "*"), "allow", "{agent}");
        assert_eq!(action(&config, agent, "review"), "deny", "{agent}");
    }
}

#[test]
fn skill_manager_opencode_denies_stay_last_after_opencode_merges_project_allows() {
    let disabled = BTreeSet::from(["review".into()]);
    let agents = OpenCodeAgents {
        names: BTreeSet::from(["build".into()]),
        complete: true,
        ..Default::default()
    };
    // A project's opencode.json, loaded before the inline layer.
    let project = r#"{"permission":{"skill":{"review":"allow","*":"allow"}},"agent":{"build":{"permission":{"skill":{"review":"allow","*":"allow"}}}}}"#;
    let existing = r#"{"bash":"ask","skill":{"review":"allow","*":"allow"}}"#;
    let launch = opencode_launch_with("{}", Some(existing), &disabled, &agents);
    assert!(launch.enforced);
    // The existing OPENCODE_PERMISSION keeps its rules; the denies end the skill map.
    let permission = launch.permission.unwrap();
    assert_eq!(
        permission,
        r#"{"bash":"ask","skill":{"*":"allow","review":"deny","review *":"deny"},"skill *":{"review":"deny","review *":"deny"}}"#
    );
    // OpenCode: project, then OPENCODE_CONFIG_CONTENT, then OPENCODE_PERMISSION (top level).
    let mut config = object(project);
    merge(&mut config, object(&launch.content));
    merge(
        &mut config,
        Object(vec![(
            "permission".into(),
            Json::Object(object(&permission)),
        )]),
    );
    let merged = serde_json::to_string(&config).unwrap();
    assert!(
        merged.contains(r#""permission":{"skill":{"review":"deny","*":"allow","review *":"deny"}"#),
        "the same-key deny stays before the wildcard; the trailing key comes last: {merged}"
    );
    for agent in ["build", "plan"] {
        assert_eq!(
            action(&config, agent, "review"),
            "deny",
            "{agent}: {merged}"
        );
        assert_eq!(action(&config, agent, "other"), "allow", "{agent}");
        assert_eq!(
            action(&config, agent, "reviewer"),
            "allow",
            "{agent}: exact name only"
        );
    }
    // Without the trailing key the project's wildcard allow would win.
    let mut naive = object(project);
    merge(
        &mut naive,
        object(
            r#"{"permission":{"skill":{"review":"deny"}},"agent":{"build":{"permission":{"skill":{"review":"deny"}}}}}"#,
        ),
    );
    assert_eq!(action(&naive, "build", "review"), "allow");
    // PandaCode's own launch configuration sets a wildcard `"*"` permission; merged after a
    // project that names `skill`, that rule lands after the skill rules. The denies still win.
    let launch = opencode_launch_with(
        &crate::providers::opencode_configuration("default"),
        None,
        &disabled,
        &agents,
    );
    let mut config = object(project);
    merge(&mut config, object(&launch.content));
    let merged = serde_json::to_string(&config).unwrap();
    assert!(
        merged.contains(r#""skill":{"review":"deny","*":"allow","review *":"deny"},"*":"ask""#),
        "{merged}"
    );
    for agent in ["build", "plan"] {
        assert_eq!(
            action(&config, agent, "review"),
            "deny",
            "{agent}: {merged}"
        );
        assert_eq!(action(&config, agent, "other"), "ask", "{agent}: {merged}");
    }
    // Every skill off: the wildcard deny ends the map as well.
    let all = BTreeSet::from(["*".into()]);
    let launch = opencode_launch_with("{}", None, &all, &agents);
    let mut config = object(project);
    merge(&mut config, object(&launch.content));
    assert_eq!(action(&config, "build", "review"), "deny");
    assert_eq!(action(&config, "build", "anything"), "deny");
}

#[test]
fn skill_manager_opencode_permission_keeps_a_bare_action_as_a_wildcard_before_the_denies() {
    let disabled = BTreeSet::from(["review".into()]);
    let denies = r#""skill":{"review":"deny","review *":"deny"},"skill *":{"review":"deny","review *":"deny"}"#;
    // `OPENCODE_PERMISSION='"allow"'`: OpenCode's shorthand for allowing every permission.
    assert_eq!(
        opencode_permission(Some(r#""allow""#), &disabled).unwrap(),
        format!(r#"{{"*":"allow",{denies}}}"#),
        "the user's allow still applies, and the denies come after it"
    );
    assert_eq!(
        opencode_permission(Some(r#""ask""#), &disabled).unwrap(),
        format!(r#"{{"*":"ask",{denies}}}"#)
    );
    // Values OpenCode itself skips (invalid JSON) or rejects (not an action) give denies only.
    for unusable in ["allow", r#""sometimes""#, "42", r#"["allow"]"#, "null"] {
        assert_eq!(
            opencode_permission(Some(unusable), &disabled).unwrap(),
            format!("{{{denies}}}"),
            "{unusable}"
        );
    }
}

#[test]
fn skill_manager_opencode_1x_alias_collisions_keep_user_ask_and_wildcards() {
    let tool = "pandacode_architect_pandacode_explore";
    let trailing = trailing_key(tool);
    for (pattern, wildcard) in [
        ("*", "ask"),
        ("*", "deny"),
        ("pandacode_architect_*", "ask"),
        ("pandacode_architect_*", "deny"),
    ] {
        let rules = format!(r#"{{"{tool}":"ask","{trailing}":"ask","{pattern}":"{wildcard}"}}"#);
        // Exact allows before a matching wildcard still end with the user's wildcard.
        let agent_rules =
            format!(r#"{{"{tool}":"allow","{trailing}":"allow","{pattern}":"{wildcard}"}}"#);
        let inline_in = format!(
            r#"{{"permission":{rules},"agent":{{"general":{{"permission":{agent_rules}}},"explore":{{"permission":{agent_rules}}}}}}}"#
        );

        // 1. Inline collision (`OPENCODE_CONFIG_CONTENT` and `OPENCODE_PERMISSION`): no grant is
        // re-appended after the wildcard, so the user's own last rule still decides.
        let (inline_out, permission_out) =
            opencode_tool_grants(&inline_in, Some(&rules), &["pandacode_explore"]).unwrap();
        let permission_out = permission_out.unwrap();
        // The user's own rules name the tool; no grant (an `allow`) is added after them.
        assert!(!permission_out.contains("allow"), "{permission_out}");
        let permission_layer = format!(r#"{{"permission":{permission_out}}}"#);
        let mut inline_only = object(&inline_out);
        merge(&mut inline_only, object(&permission_layer));
        let user_only = object(&inline_in);
        for agent in ["build", "plan", "general", "explore", "unconfigured"] {
            for name in [tool.to_owned(), format!("{tool}2")] {
                assert_eq!(
                    permission_action(&inline_only, agent, &name, "*"),
                    wildcard,
                    "{agent}/{name} after {pattern}: {inline_out}"
                );
                assert_eq!(permission_action(&user_only, agent, &name, "*"), wildcard);
            }
        }

        // 2. Cross-layer project `opencode.json` collision in OpenCode 1.x: the project keeps its
        // own key order and values, and no layer adds a grant after it.
        let (fresh_inline, fresh_perm) =
            opencode_tool_grants("{}", Some(&rules), &["pandacode_explore"]).unwrap();
        assert!(!fresh_inline.contains(tool), "{fresh_inline}");
        let mut cross_layer = object(&inline_in);
        merge(&mut cross_layer, object(&fresh_inline));
        merge(
            &mut cross_layer,
            object(&format!(r#"{{"permission":{}}}"#, fresh_perm.unwrap())),
        );
        let merged = serde_json::to_string(&cross_layer).unwrap();
        assert!(
            merged.contains(&format!(
                r#""{tool}":"ask","{trailing}":"ask","{pattern}":"{wildcard}""#
            )),
            "1.x mergeDeep preserves earlier project key order: {merged}"
        );
        for agent in ["build", "plan", "general", "explore", "unconfigured"] {
            for name in [tool.to_owned(), format!("{tool}2"), format!("{tool}_other")] {
                assert_eq!(
                    permission_action(&cross_layer, agent, &name, "*"),
                    wildcard,
                    "{agent}/{name}: {merged}"
                );
            }
        }
    }
}

#[test]
fn skill_manager_opencode_tool_grants_keep_user_wildcards_for_builtins_and_project_agents() {
    let tool = "pandacode_architect_pandacode_explore";
    let f = crate::skill_manager::tests::Fixture::new();
    let home = f.0.join("home");
    let repo = f.0.join("repo");
    fs::create_dir_all(repo.join(".git")).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::write(
        repo.join("opencode.json"),
        r#"{
            "agent": {"reviewer-v1": {"permission": {"*": "deny"}}},
            "agents": {"auditor-v2": {"permissions": [{"action": "*", "resource": "*", "effect": "deny"}]}}
        }"#,
    )
    .unwrap();
    let discovered = super::opencode_agents::agents(&repo, &home, &Homes::default());
    let agents = OpenCodeAgents {
        names: discovered.names,
        complete: discovered.complete,
        tool_rules: discovered.tool_rules,
        ..Default::default()
    };
    assert!(agents.names.contains("reviewer-v1"));
    assert!(agents.names.contains("auditor-v2"));

    for (pattern, wildcard) in [
        ("*", "ask"),
        ("*", "deny"),
        ("pandacode_architect_*", "ask"),
        ("pandacode_architect_*", "deny"),
    ] {
        let rules = format!(r#"{{"{tool}":"ask","{pattern}":"{wildcard}"}}"#);
        let project = r#"{
            "permission": RULES,
            "agent": {
                "build": {"permission": RULES},
                "plan": {"permission": RULES},
                "general": {"permission": RULES},
                "explore": {"permission": RULES},
                "reviewer-v1": {"permission": RULES},
                "auditor-v2": {"permission": RULES}
            }
        }"#
        .replace("RULES", &rules);

        let (inline, perm) = opencode_tool_grants_with(
            "{}",
            Some(&rules),
            &["pandacode_explore"],
            &agents,
        )
        .unwrap();
        let mut config = object(&project);
        merge(&mut config, object(&inline));
        merge(
            &mut config,
            object(&format!(r#"{{"permission":{}}}"#, perm.unwrap())),
        );
        let merged = serde_json::to_string(&config).unwrap();

        // A matching ask or deny withholds every grant, here and for the agents' own `*` deny.
        assert!(!merged.contains(&format!("{tool} *")), "{merged}");
        for agent in [
            "build",
            "plan",
            "general",
            "explore",
            "reviewer-v1",
            "auditor-v2",
        ] {
            assert_eq!(
                permission_action(&config, agent, tool, "*"),
                wildcard,
                "{agent}: {merged}"
            );
            for other in [
                format!("{tool}2"),
                format!("{tool}_other"),
                "pandacode_architect_pandacode_tool_run".into(),
            ] {
                assert_eq!(
                    permission_action(&config, agent, &other, "*"),
                    wildcard,
                    "{agent}/{other}: {merged}"
                );
            }
        }
    }
}

#[test]
fn skill_manager_opencode_opaque_inline_grants_through_permission_env_respect_user_rules() {
    let tool = "pandacode_architect_pandacode_explore";
    let opaque = r#"{"provider":{"work": broken"#;
    let project_rules = format!(
        r#"{{"{tool}":"ask","*":"deny","pandacode_architect_*":"ask","skill":{{"review":"deny"}}}}"#
    );
    let mut discovered = OpenCodeAgents::default();
    discover_opencode_config(
        &format!(r#"{{"permission":{project_rules}}}"#),
        &mut |_: Option<&str>| {},
        &mut discovered.tool_rules,
        &mut false,
        &mut BTreeSet::new(),
    );
    for existing in [None, Some(project_rules.as_str())] {
        let (inline, permission) =
            opencode_tool_grants_with(opaque, existing, &["pandacode_explore"], &discovered)
                .unwrap();
        assert_eq!(inline, opaque);
        // Unreadable inline text adds no OPENCODE_PERMISSION of its own.
        let Some(permission) = permission else {
            assert!(existing.is_none());
            continue;
        };
        assert!(!permission.contains(&format!("{tool} *")), "{permission}");
        let permission_layer = format!(r#"{{"permission":{permission}}}"#);
        let mut config = object(&format!(r#"{{"permission":{project_rules}}}"#));
        merge(&mut config, object(&permission_layer));
        assert_eq!(permission_action(&config, "unconfigured", tool, "*"), "ask");
        assert_eq!(
            permission_action(&config, "unconfigured", &format!("{tool}2"), "*"),
            "ask"
        );
        assert_eq!(action(&config, "unconfigured", "review"), "deny");
    }
    // Unreadable inline text may itself hold a deny, so even rules that do not match the tool
    // get no grant; the existing rules are kept.
    let rules = r#"{"other_server_*":"deny","skill":{"review":"deny"}}"#;
    let (_, permission) = opencode_tool_grants(opaque, Some(rules), &["pandacode_explore"]).unwrap();
    let permission = permission.unwrap();
    assert!(!permission.contains(tool), "{permission}");
    let mut config = object(&format!(r#"{{"permission":{rules}}}"#));
    merge(&mut config, object(&format!(r#"{{"permission":{permission}}}"#)));
    assert_eq!(action(&config, "unconfigured", "review"), "deny");
}

#[test]
fn skill_manager_opencode_env_file_tokens_grant_per_agent_inline_over_wildcards() {
    let tool = "pandacode_architect_pandacode_explore";
    let agents = OpenCodeAgents {
        names: BTreeSet::from([
            "build".into(),
            "plan".into(),
            "general".into(),
            "explore".into(),
            "reviewer".into(),
        ]),
        complete: true,
        ..Default::default()
    };
    let inline_in = r#"{"provider":{"work":{"options":{"timeout":{env:TIMEOUT},"cert":{file:./cert.pem}}}}}"#;
    let project_rules = format!(r#"{{"{tool}":"ask","*":"deny","pandacode_architect_*":"ask"}}"#);
    let project = r#"{
        "permission": RULES,
        "agent": {
            "build": {"permission": RULES},
            "plan": {"permission": RULES},
            "general": {"permission": RULES},
            "explore": {"permission": RULES},
            "reviewer": {"permission": RULES}
        }
    }"#
    .replace("RULES", &project_rules);

    let (inline_out, permission_out) =
        opencode_tool_grants_with(inline_in, None, &["pandacode_explore"], &agents).unwrap();
    assert!(permission_out.is_none());
    assert!(inline_out.contains(r#""timeout":{env:TIMEOUT}"#), "{inline_out}");
    assert!(inline_out.contains(r#""cert":{file:./cert.pem}"#), "{inline_out}");

    let (scrubbed, _) = scrub_opencode_tokens(&inline_out);
    let mut config = object(&project);
    merge(&mut config, object(&scrubbed));
    for agent in ["build", "plan", "general", "explore", "reviewer"] {
        assert_eq!(
            permission_action(&config, agent, tool, "*"),
            "allow",
            "{agent}: {inline_out}"
        );
        assert_eq!(
            permission_action(&config, agent, &format!("{tool}2"), "*"),
            "ask",
            "{agent}: {inline_out}"
        );
        assert_eq!(
            permission_action(&config, agent, "pandacode_architect_pandacode_tool_run", "*"),
            "ask",
            "{agent}: {inline_out}"
        );
    }
}

/// Evaluates OpenCode 2.x layered `permissions` arrays (`findLast` over top-level layers followed
/// by agent-level layers, matching OpenCode 2.2.7 `ConfigAgentPlugin` + `Permission.evaluate`).
fn eval_v2_action(
    layers: &[&serde_json::Value],
    agent: &str,
    action_name: &str,
    resource: &str,
) -> String {
    let mut rules = Vec::new();
    for layer in layers {
        if let Some(arr) = layer.get("permissions").and_then(|v| v.as_array()) {
            rules.extend(arr.iter());
        }
    }
    for layer in layers {
        if let Some(arr) = layer
            .get("agents")
            .and_then(|a| a.get(agent))
            .and_then(|a| a.get("permissions"))
            .and_then(|v| v.as_array())
        {
            rules.extend(arr.iter());
        }
    }
    rules
        .into_iter()
        .rfind(|rule| {
            let a = rule["action"].as_str().unwrap_or("");
            let r = rule["resource"].as_str().unwrap_or("");
            matches(a, action_name) && matches(r, resource)
        })
        .and_then(|rule| rule["effect"].as_str())
        .unwrap_or("ask")
        .to_owned()
}

#[test]
fn skill_manager_opencode_exact_rules_follow_disk_inline_and_environment_order() {
    let fixture = crate::skill_manager::tests::Fixture::new();
    let root = fixture.0.join("repo");
    let cwd = root.join("package");
    fs::create_dir_all(root.join(".git")).unwrap();
    fs::create_dir_all(&cwd).unwrap();
    let tool = "pandacode_architect_pandacode_explore";
    let alias = trailing_key(tool);
    for native in [false, true] {
        let config = |action: &str, effect: &str| {
            let rule = if native {
                serde_json::json!({"permissions": [{"action": action, "resource": "*", "effect": effect}]})
            } else {
                serde_json::json!({"permission": {(action): effect}})
            };
            let mut config = rule.clone();
            config[if native { "agents" } else { "agent" }] = serde_json::json!({"plan": rule});
            config.to_string()
        };
        fs::write(root.join("opencode.json"), config(&alias, "allow")).unwrap();
        fs::write(cwd.join("opencode.json"), config(tool, "deny")).unwrap();
        let agents = opencode_all_agents_with_env(Some(&cwd), &OpenCodeEnv::default());
        let env_allow = serde_json::json!({(&alias): "allow"}).to_string();
        for (inline, env, expected_top, expected_plan) in [
            (
                config("pandacode_architect_*", "allow"),
                Some(r#"{"*":"allow"}"#),
                "deny",
                "deny",
            ),
            (config(tool, "allow"), None, "allow", "allow"),
            (config(tool, "deny"), Some(env_allow.as_str()), "allow", "deny"),
        ] {
            let (inline, _) =
                opencode_tool_grants_with(&inline, env, &["pandacode_explore"], &agents).unwrap();
            let config: serde_json::Value = serde_json::from_str(&inline).unwrap();
            for (target, expected) in [
                (&config, expected_top),
                (
                    &config[if native { "agents" } else { "agent" }]["plan"],
                    expected_plan,
                ),
            ] {
                let effect = if native {
                    target["permissions"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .rfind(|rule| rule["action"] == alias)
                        .unwrap()["effect"]
                        .as_str()
                } else {
                    target["permission"][&alias].as_str()
                };
                assert_eq!(effect, Some(expected), "{native}: {inline}");
            }
        }
    }
}

#[test]
fn skill_manager_opencode_only_a_later_exact_rule_clears_markdown_withholding() {
    let fixture = crate::skill_manager::tests::Fixture::new();
    let root = &fixture.0;
    fs::create_dir_all(root.join(".git")).unwrap();
    fs::create_dir_all(root.join(".opencode/agents")).unwrap();
    fs::write(
        root.join(".opencode/agents/reviewer.md"),
        "---\npermission: *opaque\n---\nReview",
    )
    .unwrap();
    let agents = opencode_all_agents_with_env(Some(root), &OpenCodeEnv::default());
    let tool = "pandacode_architect_pandacode_explore";
    for (action, effect, expected) in [
        ("pandacode_architect_*", "allow", None),
        (tool, "allow", Some("allow")),
        (tool, "deny", Some("deny")),
    ] {
        let inline = serde_json::json!({"agent":{"reviewer":{"permission":{(action):effect}}}});
        let (inline, _) =
            opencode_tool_grants_with(&inline.to_string(), None, &["pandacode_explore"], &agents)
                .unwrap();
        let result: serde_json::Value = serde_json::from_str(&inline).unwrap();
        assert_eq!(
            result["agent"]["reviewer"]["permission"][tool].as_str(),
            expected
        );
        assert_eq!(
            result["agent"]["reviewer"]["permission"][trailing_key(tool)].as_str(),
            expected
        );
    }
}

#[test]
fn skill_manager_opencode_v2_disabled_skills_and_grants_evaluate_cleanly_across_layers() {
    let disabled = BTreeSet::from(["review".into()]);
    let agents = OpenCodeAgents {
        names: BTreeSet::from([
            "build".into(),
            "plan".into(),
            "general".into(),
            "explore".into(),
            "custom-v2".into(),
        ]),
        complete: true,
        ..Default::default()
    };
    let project_v2: serde_json::Value = serde_json::json!({
        "permissions": [
            {"action": "skill", "resource": "*", "effect": "allow"},
            {"action": "pandacode_architect_*", "resource": "*", "effect": "deny"}
        ],
        "agents": {
            "build": {
                "permissions": [
                    {"action": "*", "resource": "*", "effect": "deny"},
                    {"action": "skill", "resource": "*", "effect": "allow"},
                    {"action": "skill", "resource": "review", "effect": "allow"}
                ]
            },
            "explore": {
                "permissions": [
                    {"action": "*", "resource": "*", "effect": "deny"},
                    {"action": "skill", "resource": "*", "effect": "allow"},
                    {"action": "skill", "resource": "review", "effect": "allow"}
                ]
            },
            "custom-v2": {
                "permissions": [
                    {"action": "*", "resource": "*", "effect": "deny"},
                    {"action": "skill", "resource": "*", "effect": "allow"},
                    {"action": "skill", "resource": "review", "effect": "allow"}
                ]
            }
        }
    });
    let connection_v2 = r#"{
        "provider": {"work": {"options": {"timeout": {env:TIMEOUT}}}},
        "permissions": [{"action": "*", "resource": "*", "effect": "ask"}],
        "agents": {
            "build": {"permissions": [{"action": "skill", "resource": "*", "effect": "allow"}]}
        }
    }"#;

    let launch = opencode_launch_with(connection_v2, None, &disabled, &agents);
    assert!(launch.enforced);
    let (final_inline, _) = opencode_tool_grants_with(
        &launch.content,
        launch.permission.as_deref(),
        &["pandacode_explore", "pandacode_tool_list", "pandacode_tool_save"],
        &agents,
    )
    .unwrap();
    assert!(final_inline.contains(r#""timeout":{env:TIMEOUT}"#));
    let (scrubbed, _) = scrub_opencode_tokens(&final_inline);
    let inline_v2: serde_json::Value = serde_json::from_str(&scrubbed).unwrap();
    assert!(inline_v2.get("permission").is_none());
    assert!(inline_v2.get("agent").is_none());

    let layers = [&project_v2, &inline_v2];
    for agent in ["build", "plan", "general", "explore", "custom-v2"] {
        assert_eq!(eval_v2_action(&layers, agent, "skill", "review"), "deny", "{agent}");
        assert_ne!(eval_v2_action(&layers, agent, "skill", "other"), "deny", "{agent}");
        for granted in [
            "pandacode_architect_pandacode_explore",
            "pandacode_architect_pandacode_tool_list",
            "pandacode_architect_pandacode_tool_save",
        ] {
            assert_eq!(eval_v2_action(&layers, agent, granted, "*"), "allow", "{agent}/{granted}");
        }
        assert_ne!(
            eval_v2_action(&layers, agent, "pandacode_architect_pandacode_tool_run", "*"),
            "allow",
            "tool_run must stay ungranted on {agent}"
        );
    }
}

#[test]
fn skill_manager_opencode_per_agent_rules_take_precedence_over_later_top_level_rules() {
    let fixture = crate::skill_manager::tests::Fixture::new();
    let root = fixture.0.join("repo");
    let cwd = root.join("package");
    fs::create_dir_all(root.join(".git")).unwrap();
    fs::create_dir_all(root.join(".opencode/agents")).unwrap();
    fs::create_dir_all(&cwd).unwrap();
    let tool = "pandacode_architect_pandacode_explore";
    let alias = trailing_key(tool);
    let env_allow = serde_json::json!({(tool): "allow"}).to_string();
    let env_deny = serde_json::json!({(tool): "deny"}).to_string();

    // 1. Earlier per-agent deny (disk JSON, Markdown, inline) + later top-level allow
    // (deeper cwd/opencode.json, inline top-level, OPENCODE_PERMISSION) => agents stay deny.
    fs::write(
        root.join("opencode.json"),
        serde_json::json!({
            "agent": {"disk-denied": {"permission": {(tool): "deny"}}}
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        root.join(".opencode/agents/md-denied.md"),
        format!("---\npermission:\n  {tool}: deny\n---\nDeny explore"),
    )
    .unwrap();
    fs::write(
        cwd.join("opencode.json"),
        serde_json::json!({"permission": {(tool): "allow"}}).to_string(),
    )
    .unwrap();
    let agents = opencode_all_agents_with_env(Some(&cwd), &OpenCodeEnv::default());
    let inline_in = serde_json::json!({
        "permission": {(tool): "allow"},
        "agent": {"plan": {"permission": {(tool): "deny"}}}
    })
    .to_string();
    let (inline_out, perm_out) = opencode_tool_grants_with(
        &inline_in,
        Some(&env_allow),
        &["pandacode_explore"],
        &agents,
    )
    .unwrap();
    let cfg: serde_json::Value = serde_json::from_str(&inline_out).unwrap();
    let perm: serde_json::Value = serde_json::from_str(&perm_out.unwrap()).unwrap();
    assert_eq!(perm[tool], "allow");
    assert_eq!(cfg["permission"][tool], "allow");
    assert_eq!(cfg["agent"]["build"]["permission"][tool], "allow");
    for denied in ["disk-denied", "md-denied", "plan"] {
        assert_eq!(cfg["agent"][denied]["permission"][tool], "deny", "{denied}: {inline_out}");
        assert_eq!(cfg["agent"][denied]["permission"][&alias], "deny", "{denied}: {inline_out}");
    }

    // 2. Earlier per-agent allow (disk JSON & Markdown) + later top-level deny
    // (deeper cwd/opencode.json, inline top-level, OPENCODE_PERMISSION) => agents stay allow.
    fs::write(
        root.join("opencode.json"),
        serde_json::json!({
            "agent": {"disk-allowed": {"permission": {(tool): "allow"}}}
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        root.join(".opencode/agents/md-allowed.md"),
        format!("---\npermission:\n  {tool}: allow\n---\nAllow explore"),
    )
    .unwrap();
    fs::write(
        cwd.join("opencode.json"),
        serde_json::json!({"permission": {(tool): "deny"}}).to_string(),
    )
    .unwrap();
    let agents = opencode_all_agents_with_env(Some(&cwd), &OpenCodeEnv::default());
    let inline_in = serde_json::json!({"permission": {(tool): "deny"}}).to_string();
    let (inline_out, perm_out) = opencode_tool_grants_with(
        &inline_in,
        Some(&env_deny),
        &["pandacode_explore"],
        &agents,
    )
    .unwrap();
    let cfg: serde_json::Value = serde_json::from_str(&inline_out).unwrap();
    let perm: serde_json::Value = serde_json::from_str(&perm_out.unwrap()).unwrap();
    assert_eq!(perm[tool], "deny");
    assert_eq!(cfg["permission"][tool], "deny");
    assert_eq!(cfg["agent"]["build"]["permission"][tool], "deny");
    for allowed in ["disk-allowed", "md-allowed"] {
        assert_eq!(cfg["agent"][allowed]["permission"][tool], "allow", "{allowed}: {inline_out}");
        assert_eq!(cfg["agent"][allowed]["permission"][&alias], "allow", "{allowed}: {inline_out}");
    }
}

#[test]
fn skill_manager_opencode_withholding_is_not_cleared_by_later_top_level_allow() {
    let tool = "pandacode_architect_pandacode_explore";
    let alias = trailing_key(tool);
    let env_allow = serde_json::json!({(tool): "allow"}).to_string();

    // 1. Malformed Markdown agent stays withheld even when inline top-level and
    // OPENCODE_PERMISSION both set an explicit top-level allow.
    let f1 = crate::skill_manager::tests::Fixture::new();
    let root1 = f1.0.join("repo");
    fs::create_dir_all(root1.join(".git")).unwrap();
    fs::create_dir_all(root1.join(".opencode/agents")).unwrap();
    fs::write(
        root1.join(".opencode/agents/malformed.md"),
        "---\npermission: *opaque\n---\nReview",
    )
    .unwrap();
    let agents1 = opencode_all_agents_with_env(Some(&root1), &OpenCodeEnv::default());
    let top_allow = serde_json::json!({"permission": {(tool): "allow"}}).to_string();
    let (out1, _) = opencode_tool_grants_with(
        &top_allow,
        Some(&env_allow),
        &["pandacode_explore"],
        &agents1,
    )
    .unwrap();
    let cfg1: serde_json::Value = serde_json::from_str(&out1).unwrap();
    assert_eq!(cfg1["permission"][tool], "allow");
    assert_eq!(cfg1["agent"]["build"]["permission"][tool], "allow");
    assert!(cfg1["agent"]["malformed"]["permission"].get(tool).is_none(), "{out1}");
    assert!(cfg1["agent"]["malformed"]["permission"].get(&alias).is_none(), "{out1}");

    // 2. Unreadable earlier disk opencode.json stays sticky-withheld for agents even when a
    // later layer sets top-level allow, unless that specific agent has a later explicit exact rule.
    let f2 = crate::skill_manager::tests::Fixture::new();
    let root2 = f2.0.join("repo");
    let cwd2 = root2.join("package");
    fs::create_dir_all(root2.join(".git")).unwrap();
    fs::create_dir_all(&cwd2).unwrap();
    fs::write(root2.join("opencode.json"), r#"{"agent": broken"#).unwrap();
    fs::write(
        cwd2.join("opencode.json"),
        serde_json::json!({"permission": {(tool): "allow"}}).to_string(),
    )
    .unwrap();
    let agents2 = opencode_all_agents_with_env(Some(&cwd2), &OpenCodeEnv::default());

    // Later top-level allow only (cwd + inline + OPENCODE_PERMISSION): top-level gets allow,
    // but agents stay withheld because root/opencode.json may have denied them per-agent.
    let (out_top_only, _) = opencode_tool_grants_with(
        &top_allow,
        Some(&env_allow),
        &["pandacode_explore"],
        &agents2,
    )
    .unwrap();
    let cfg_top_only: serde_json::Value = serde_json::from_str(&out_top_only).unwrap();
    assert_eq!(cfg_top_only["permission"][tool], "allow");
    for agent in ["build", "plan"] {
        assert!(
            cfg_top_only["agent"][agent]["permission"].get(tool).is_none(),
            "{agent}: {out_top_only}"
        );
        assert!(
            cfg_top_only["agent"][agent]["permission"].get(&alias).is_none(),
            "{agent}: {out_top_only}"
        );
    }

    // A later explicit per-agent rule for `plan` clears withholding ONLY for `plan`, not `build`.
    let with_plan_explicit = serde_json::json!({
        "permission": {(tool): "allow"},
        "agent": {"plan": {"permission": {(tool): "allow"}}}
    })
    .to_string();
    let (out_with_plan, _) = opencode_tool_grants_with(
        &with_plan_explicit,
        Some(&env_allow),
        &["pandacode_explore"],
        &agents2,
    )
    .unwrap();
    let cfg_with_plan: serde_json::Value = serde_json::from_str(&out_with_plan).unwrap();
    assert_eq!(cfg_with_plan["agent"]["plan"]["permission"][tool], "allow");
    assert_eq!(cfg_with_plan["agent"]["plan"]["permission"][&alias], "allow");
    assert!(
        cfg_with_plan["agent"]["build"]["permission"].get(tool).is_none(),
        "{out_with_plan}"
    );
}

#[test]
fn skill_manager_opencode_disk_sentinel_agent_containers_fail_closed() {
    let tool = "pandacode_architect_pandacode_explore";
    let alias = trailing_key(tool);
    let env_allow = serde_json::json!({(tool): "allow"}).to_string();

    for (key, expected_v2) in [("agents", true), ("agent", false), ("mode", false)] {
        let fixture = crate::skill_manager::tests::Fixture::new();
        let root = fixture.0.join("repo");
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::write(
            root.join("opencode.json"),
            format!(r#"{{"{key}":{{file:./{key}.json}}}}"#),
        )
        .unwrap();

        let agents = opencode_all_agents_with_env(Some(&root), &OpenCodeEnv::default());
        assert!(!agents.complete, "{key}: sentinel container must mark scan incomplete");
        assert_eq!(agents.has_v2_permissions, expected_v2, "{key}");

        // Without any later rule, top-level and every agent are withheld.
        let (out, perm) =
            opencode_tool_grants_with("{}", None, &["pandacode_explore"], &agents).unwrap();
        assert!(perm.is_none(), "{key}: {out}");
        let cfg: serde_json::Value = serde_json::from_str(&out).unwrap();
        if expected_v2 {
            assert!(cfg.get("permissions").is_none(), "{key}: {out}");
            assert!(cfg.get("permission").is_none(), "{key}: {out}");
            for agent in ["build", "plan", "general", "explore"] {
                assert!(
                    cfg["agents"][agent].get("permissions").is_none(),
                    "{key}/{agent}: {out}"
                );
            }
        } else {
            assert!(cfg["permission"].get(tool).is_none(), "{key}: {out}");
            assert!(cfg["permission"].get(&alias).is_none(), "{key}: {out}");
            for agent in ["build", "plan", "general", "explore"] {
                assert!(
                    cfg["agent"][agent]["permission"].get(tool).is_none(),
                    "{key}/{agent}: {out}"
                );
                assert!(
                    cfg["agent"][agent]["permission"].get(&alias).is_none(),
                    "{key}/{agent}: {out}"
                );
            }
        }

        // Even after a later top-level allow, all agents stay withheld because the opaque
        // earlier agent container may have denied them per-agent.
        let top_allow = if expected_v2 {
            serde_json::json!({
                "permissions": [{"action": tool, "resource": "*", "effect": "allow"}]
            })
            .to_string()
        } else {
            serde_json::json!({"permission": {(tool): "allow"}}).to_string()
        };
        let (out_top, _) = opencode_tool_grants_with(
            &top_allow,
            Some(&env_allow),
            &["pandacode_explore"],
            &agents,
        )
        .unwrap();
        let cfg_top: serde_json::Value = serde_json::from_str(&out_top).unwrap();
        for agent in ["build", "plan", "general", "explore"] {
            if expected_v2 {
                assert!(
                    cfg_top["agents"][agent].get("permissions").is_none(),
                    "{key}/{agent} after top allow: {out_top}"
                );
            } else {
                assert!(
                    cfg_top["agent"][agent]["permission"].get(tool).is_none(),
                    "{key}/{agent} after top allow: {out_top}"
                );
                assert!(
                    cfg_top["agent"][agent]["permission"].get(&alias).is_none(),
                    "{key}/{agent} after top allow: {out_top}"
                );
            }
        }
    }
}

#[test]
fn skill_manager_opencode_disk_sentinel_permission_containers_withhold_global_and_agents() {
    let tool = "pandacode_architect_pandacode_explore";
    let alias = trailing_key(tool);

    for (key, file, expected_v2) in [
        ("permission", "./perm.json", false),
        ("permissions", "./perms.json", true),
    ] {
        let fixture = crate::skill_manager::tests::Fixture::new();
        let root = fixture.0.join("repo");
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::write(
            root.join("opencode.json"),
            format!(r#"{{"{key}":{{file:{file}}}}}"#),
        )
        .unwrap();

        let agents = opencode_all_agents_with_env(Some(&root), &OpenCodeEnv::default());
        assert!(agents.complete, "{key}");
        assert_eq!(agents.has_v2_permissions, expected_v2, "{key}");

        // Both global and agent grants are withheld when no later explicit rule overrides them.
        let (out, _) =
            opencode_tool_grants_with("{}", None, &["pandacode_explore"], &agents).unwrap();
        let cfg: serde_json::Value = serde_json::from_str(&out).unwrap();
        if expected_v2 {
            assert!(cfg.get("permissions").is_none(), "{key}: {out}");
            for agent in ["build", "plan"] {
                assert!(
                    cfg["agents"][agent].get("permissions").is_none(),
                    "{key}/{agent}: {out}"
                );
            }
        } else {
            assert!(cfg["permission"].get(tool).is_none(), "{key}: {out}");
            assert!(cfg["permission"].get(&alias).is_none(), "{key}: {out}");
            for agent in ["build", "plan"] {
                assert!(
                    cfg["agent"][agent]["permission"].get(tool).is_none(),
                    "{key}/{agent}: {out}"
                );
            }
        }

        // A later explicit per-agent allow still works for that agent, while global and build stay withheld.
        let plan_allow = if expected_v2 {
            serde_json::json!({
                "agents": {
                    "plan": {
                        "permissions": [{"action": tool, "resource": "*", "effect": "allow"}]
                    }
                }
            })
            .to_string()
        } else {
            serde_json::json!({
                "agent": {"plan": {"permission": {(tool): "allow"}}}
            })
            .to_string()
        };
        let (out_plan, _) =
            opencode_tool_grants_with(&plan_allow, None, &["pandacode_explore"], &agents).unwrap();
        let cfg_plan: serde_json::Value = serde_json::from_str(&out_plan).unwrap();
        if expected_v2 {
            assert!(cfg_plan.get("permissions").is_none(), "{key}: {out_plan}");
            assert!(
                cfg_plan["agents"]["build"].get("permissions").is_none(),
                "{key}: {out_plan}"
            );
            let rules = cfg_plan["agents"]["plan"]["permissions"]
                .as_array()
                .unwrap();
            assert!(
                rules.iter().any(|r| r["action"] == tool && r["effect"] == "allow"),
                "{key}: {out_plan}"
            );
            assert!(
                rules
                    .iter()
                    .any(|r| r["action"] == alias && r["effect"] == "allow"),
                "{key}: {out_plan}"
            );
        } else {
            assert!(cfg_plan["permission"].get(tool).is_none(), "{key}: {out_plan}");
            assert!(
                cfg_plan["agent"]["build"]["permission"].get(tool).is_none(),
                "{key}: {out_plan}"
            );
            assert_eq!(cfg_plan["agent"]["plan"]["permission"][tool], "allow");
            assert_eq!(cfg_plan["agent"]["plan"]["permission"][&alias], "allow");
        }
    }
}

#[test]
fn skill_manager_opencode_per_agent_sentinels_withhold_only_target_agent() {
    let tool = "pandacode_architect_pandacode_explore";
    let alias = trailing_key(tool);
    let other_tool = "pandacode_architect_pandacode_tool_list";

    // 1. Disk per-agent permission container sentinel: withholds plan, allows build.
    let f1 = crate::skill_manager::tests::Fixture::new();
    let root1 = f1.0.join("repo");
    fs::create_dir_all(root1.join(".git")).unwrap();
    fs::write(
        root1.join("opencode.json"),
        r#"{"agent":{"plan":{"permission":{env:PLAN_PERM}}}}"#,
    )
    .unwrap();
    let agents1 = opencode_all_agents_with_env(Some(&root1), &OpenCodeEnv::default());
    assert!(!agents1.has_v2_permissions);
    let (out1, _) =
        opencode_tool_grants_with("{}", None, &["pandacode_explore"], &agents1).unwrap();
    let cfg1: serde_json::Value = serde_json::from_str(&out1).unwrap();
    assert!(cfg1["agent"]["plan"]["permission"].get(tool).is_none(), "{out1}");
    assert!(cfg1["agent"]["plan"]["permission"].get(&alias).is_none(), "{out1}");
    assert_eq!(cfg1["agent"]["build"]["permission"][tool], "allow");
    assert_eq!(cfg1["agent"]["build"]["permission"][&alias], "allow");
    assert_eq!(cfg1["permission"][tool], "allow");

    // 2. Disk per-agent exact-tool effect sentinel: withholds only that tool on plan, allows
    // other tools on plan and all served tools on build.
    let f2 = crate::skill_manager::tests::Fixture::new();
    let root2 = f2.0.join("repo");
    fs::create_dir_all(root2.join(".git")).unwrap();
    fs::write(
        root2.join("opencode.json"),
        r#"{"agent":{"plan":{"permission":{"pandacode_architect_pandacode_explore":{env:EFFECT}}}}}"#,
    )
    .unwrap();
    let agents2 = opencode_all_agents_with_env(Some(&root2), &OpenCodeEnv::default());
    assert!(!agents2.has_v2_permissions);
    let (out2, _) = opencode_tool_grants_with(
        "{}",
        None,
        &["pandacode_explore", "pandacode_tool_list"],
        &agents2,
    )
    .unwrap();
    let cfg2: serde_json::Value = serde_json::from_str(&out2).unwrap();
    assert!(cfg2["agent"]["plan"]["permission"].get(tool).is_none(), "{out2}");
    assert!(cfg2["agent"]["plan"]["permission"].get(&alias).is_none(), "{out2}");
    assert_eq!(cfg2["agent"]["plan"]["permission"][other_tool], "allow");
    assert_eq!(cfg2["agent"]["build"]["permission"][tool], "allow");
    assert_eq!(cfg2["agent"]["build"]["permission"][other_tool], "allow");

    // 3. Disk per-agent V2 `permissions` sentinel (under both `agents` and legacy `agent`):
    // sets `has_v2_permissions`, withholds plan, allows build.
    for doc in [
        r#"{"agents":{"plan":{"permissions":{file:./plan-perms.json}}}}"#,
        r#"{"agent":{"plan":{"permissions":{file:./plan-perms.json}}}}"#,
    ] {
        let f3 = crate::skill_manager::tests::Fixture::new();
        let root3 = f3.0.join("repo");
        fs::create_dir_all(root3.join(".git")).unwrap();
        fs::write(root3.join("opencode.json"), doc).unwrap();
        let agents3 = opencode_all_agents_with_env(Some(&root3), &OpenCodeEnv::default());
        assert!(agents3.has_v2_permissions, "{doc}");
        let (out3, _) =
            opencode_tool_grants_with("{}", None, &["pandacode_explore"], &agents3).unwrap();
        let cfg3: serde_json::Value = serde_json::from_str(&out3).unwrap();
        assert!(
            cfg3["agents"]["plan"].get("permissions").is_none(),
            "{doc}: {out3}"
        );
        let build_rules = cfg3["agents"]["build"]["permissions"].as_array().unwrap();
        assert!(
            build_rules
                .iter()
                .any(|r| r["action"] == tool && r["effect"] == "allow"),
            "{doc}: {out3}"
        );
        assert!(
            build_rules
                .iter()
                .any(|r| r["action"] == alias && r["effect"] == "allow"),
            "{doc}: {out3}"
        );
    }

    // 4. Inline exact-tool effect sentinel also fails closed without overwriting `{env:EFFECT}`.
    let inline_in =
        r#"{"agent":{"plan":{"permission":{"pandacode_architect_pandacode_explore":{env:EFFECT}}}}}"#;
    let (inline_out, _) =
        opencode_tool_grants_with(inline_in, None, &["pandacode_explore"], &OpenCodeAgents::default())
            .unwrap();
    assert!(
        inline_out.contains(r#""pandacode_architect_pandacode_explore":{env:EFFECT}"#),
        "{inline_out}"
    );
    let (scrubbed, _) = scrub_opencode_tokens(&inline_out);
    let cfg4: serde_json::Value = serde_json::from_str(&scrubbed).unwrap();
    assert!(cfg4["agent"]["plan"]["permission"].get(&alias).is_none(), "{inline_out}");
    assert_eq!(cfg4["agent"]["build"]["permission"][tool], "allow");
}

#[test]
fn skill_manager_opencode_v2_json_omitted_resource_defaults_to_wildcard() {
    let tool = "pandacode_architect_pandacode_explore";
    let alias = trailing_key(tool);

    // Omitted `resource` defaults to `*`, matching Markdown frontmatter parity.
    let f1 = crate::skill_manager::tests::Fixture::new();
    let root1 = f1.0.join("repo");
    fs::create_dir_all(root1.join(".git")).unwrap();
    fs::write(
        root1.join("opencode.json"),
        serde_json::json!({
            "agents": {
                "plan": {
                    "permissions": [{"action": tool, "effect": "deny"}]
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    let agents1 = opencode_all_agents_with_env(Some(&root1), &OpenCodeEnv::default());
    assert!(agents1.has_v2_permissions);
    let (out1, _) =
        opencode_tool_grants_with("{}", None, &["pandacode_explore"], &agents1).unwrap();
    let cfg1: serde_json::Value = serde_json::from_str(&out1).unwrap();
    let plan_rules = cfg1["agents"]["plan"]["permissions"].as_array().unwrap();
    assert!(
        plan_rules
            .iter()
            .any(|r| r["action"] == tool && r["resource"] == "*" && r["effect"] == "deny"),
        "{out1}"
    );
    assert!(
        plan_rules
            .iter()
            .any(|r| r["action"] == alias && r["resource"] == "*" && r["effect"] == "deny"),
        "{out1}"
    );
    let build_rules = cfg1["agents"]["build"]["permissions"].as_array().unwrap();
    assert!(
        build_rules
            .iter()
            .any(|r| r["action"] == tool && r["effect"] == "allow"),
        "{out1}"
    );

    // Present non-string `resource` is ignored (does not silently turn into `*`), while a
    // sentinel `resource` withholds that exact tool.
    let f2 = crate::skill_manager::tests::Fixture::new();
    let root2 = f2.0.join("repo");
    fs::create_dir_all(root2.join(".git")).unwrap();
    fs::write(
        root2.join("opencode.json"),
        r#"{"agents":{"build":{"permissions":[{"action":"pandacode_architect_pandacode_explore","resource":42,"effect":"deny"}]},"plan":{"permissions":[{"action":"pandacode_architect_pandacode_explore","resource":{env:RES},"effect":"deny"}]}}}"#,
    )
    .unwrap();
    let agents2 = opencode_all_agents_with_env(Some(&root2), &OpenCodeEnv::default());
    let (out2, _) =
        opencode_tool_grants_with("{}", None, &["pandacode_explore"], &agents2).unwrap();
    let cfg2: serde_json::Value = serde_json::from_str(&out2).unwrap();
    let build_rules = cfg2["agents"]["build"]["permissions"].as_array().unwrap();
    assert!(
        build_rules
            .iter()
            .any(|r| r["action"] == tool && r["effect"] == "allow"),
        "{out2}"
    );
    assert!(
        cfg2["agents"]["plan"].get("permissions").is_none(),
        "{out2}"
    );
}
