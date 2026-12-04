use super::*;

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
    let discovered = super::super::opencode_agents::agents(&repo, &home, &Homes::default());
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
