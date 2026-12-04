use super::*;

#[test]
fn skill_manager_opencode_per_agent_ask_withholds_only_that_agent() {
    let tool = "pandacode_architect_pandacode_explore";
    let trailing = trailing_key(tool);
    let agents = OpenCodeAgents {
        names: BTreeSet::from(["reviewer".into()]),
        complete: true,
        ..Default::default()
    };
    let text = format!(
        r#"{{"permission":{{"{tool}":"deny"}},"agent":{{"reviewer":{{"permission":{{"{tool}":"ask"}}}}}}}}"#
    );
    let (out, _) =
        opencode_tool_grants_with(&text, None, &["pandacode_explore"], &agents).unwrap();
    let cfg: serde_json::Value = serde_json::from_str(&out).unwrap();
    let reviewer = &cfg["agent"]["reviewer"]["permission"];
    assert_eq!(reviewer[tool], "ask", "{cfg}");
    assert!(reviewer.get(&trailing).is_none(), "{cfg}");
    assert_eq!(cfg["agent"]["build"]["permission"][&trailing], "deny", "{cfg}");

    // A top-level ask is a user decision too: no grant anywhere, so the ask survives.
    let text = format!(r#"{{"permission":{{"{tool}":"ask"}}}}"#);
    let (out, _) =
        opencode_tool_grants_with(&text, None, &["pandacode_explore"], &agents).unwrap();
    let cfg: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(cfg["permission"][tool], "ask", "{cfg}");
    assert!(cfg["permission"].get(&trailing).is_none(), "{cfg}");
    for agent in ["build", "plan", "reviewer"] {
        assert!(cfg["agent"][agent]["permission"].get(tool).is_none(), "{cfg}");
        assert!(cfg["agent"][agent]["permission"].get(&trailing).is_none(), "{cfg}");
    }
    // A later exact allow in the same scope still grants.
    let text = format!(r#"{{"permission":{{"{tool}":"ask","{trailing}":"allow"}}}}"#);
    let (out, _) =
        opencode_tool_grants_with(&text, None, &["pandacode_explore"], &agents).unwrap();
    let cfg: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(cfg["agent"]["reviewer"]["permission"][&trailing], "allow", "{cfg}");
}

fn served_grants(scope: &serde_json::Value) -> Vec<String> {
    let tool = "pandacode_architect_pandacode_explore";
    let v1 = [tool.to_owned(), trailing_key(tool)]
        .into_iter()
        .filter_map(|key| scope["permission"][&key].as_str().map(|e| format!("{key}={e}")));
    let v2 = scope["permissions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|rule| rule["action"].as_str().is_some_and(|a| a.starts_with(tool)))
        .map(|rule| format!("{}={}", rule["action"].as_str().unwrap(), rule["effect"]));
    v1.chain(v2).collect()
}

#[test]
fn skill_manager_opencode_user_wildcard_deny_and_ask_withhold_grants() {
    let tool = "pandacode_architect_pandacode_explore";
    let agents = OpenCodeAgents {
        names: BTreeSet::from(["reviewer".into()]),
        complete: true,
        ..Default::default()
    };
    for effect in ["deny", "ask"] {
        for pattern in ["pandacode_architect_*", "pandacode_*", "pandacode_architect_pandacode_explor?", "pandacode_* *"] {
            // Top level (v1 and v2) withholds the top-level and every inheriting agent's grant.
            for text in [
                format!(r#"{{"permission":{{"{pattern}":"{effect}"}}}}"#),
                format!(r#"{{"permissions":[{{"action":"{pattern}","resource":"*","effect":"{effect}"}}]}}"#),
                format!(r#"{{"permission":{{"{pattern}":{{"*":"{effect}"}}}}}}"#),
            ] {
                let (out, perm) =
                    opencode_tool_grants_with(&text, None, &["pandacode_explore"], &agents).unwrap();
                assert!(perm.is_none());
                let cfg: serde_json::Value = serde_json::from_str(&out).unwrap();
                assert!(!out.contains(&format!(r#""{tool}""#)), "{pattern}: {out}");
                assert!(served_grants(&cfg).is_empty(), "{pattern}: {out}");
            }
            // A per-agent wildcard withholds only that agent.
            let text = format!(r#"{{"agent":{{"reviewer":{{"permission":{{"{pattern}":"{effect}"}}}}}}}}"#);
            let (out, _) =
                opencode_tool_grants_with(&text, None, &["pandacode_explore"], &agents).unwrap();
            let cfg: serde_json::Value = serde_json::from_str(&out).unwrap();
            assert!(served_grants(&cfg["agent"]["reviewer"]).is_empty(), "{out}");
            assert_eq!(cfg["permission"][tool], "allow", "{out}");
            assert_eq!(cfg["agent"]["build"]["permission"][tool], "allow", "{out}");
        }
        // OPENCODE_PERMISSION: a wildcard object, `*`, or a bare action withholds every grant.
        for env in [
            format!(r#"{{"pandacode_architect_*":"{effect}"}}"#),
            format!(r#"{{"*":"{effect}"}}"#),
            format!(r#""{effect}""#),
        ] {
            let (out, perm) =
                opencode_tool_grants_with("{}", Some(&env), &["pandacode_explore"], &agents)
                    .unwrap();
            assert!(!out.contains(tool), "{env}: {out}");
            assert!(!perm.unwrap().contains(tool), "{env}");
        }
    }
    // Wildcard and agent-wide allows keep the grant.
    let text = r#"{"permission":{"pandacode_*":"allow","*":"allow"},"agent":{"reviewer":{"permission":"allow"}}}"#;
    let (out, perm) =
        opencode_tool_grants_with(text, Some(r#""allow""#), &["pandacode_explore"], &agents).unwrap();
    let cfg: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(cfg["permission"][tool], "allow", "{out}");
    assert_eq!(cfg["agent"]["reviewer"]["permission"][tool], "allow", "{out}");
    assert!(perm.unwrap().contains(&format!(r#""{tool}":"allow""#)));
    // Unrelated wildcards (another server, a command action) keep the grant.
    let text = r#"{"permission":{"other_server_*":"deny","bash":{"*":"ask"},"pandacode_architect_pandacode_tool_*":"deny"}}"#;
    let (out, _) = opencode_tool_grants_with(text, None, &["pandacode_explore"], &agents).unwrap();
    let cfg: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(cfg["permission"][tool], "allow", "{out}");
}

#[test]
fn skill_manager_opencode_agent_wide_permission_withholds_that_agent() {
    let tool = "pandacode_architect_pandacode_explore";
    let agents = OpenCodeAgents {
        names: BTreeSet::from(["reviewer".into(), "writer".into()]),
        complete: true,
        ..Default::default()
    };
    for effect in ["deny", "ask"] {
        // Inline v1, inline v2 and a top-level string all withhold their scope.
        let text = format!(
            r#"{{"agent":{{"reviewer":{{"permission":"{effect}"}}}},"agents":{{"writer":{{"permissions":[{{"action":"*","effect":"{effect}"}}]}}}}}}"#
        );
        let (out, _) =
            opencode_tool_grants_with(&text, None, &["pandacode_explore"], &agents).unwrap();
        let cfg: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert!(served_grants(&cfg["agent"]["reviewer"]).is_empty(), "{out}");
        assert!(served_grants(&cfg["agents"]["writer"]).is_empty(), "{out}");
        assert!(!served_grants(&cfg["agents"]["build"]).is_empty(), "{out}");
        let text = format!(r#"{{"permission":"{effect}"}}"#);
        let (out, _) =
            opencode_tool_grants_with(&text, None, &["pandacode_explore"], &agents).unwrap();
        assert!(!out.contains(tool), "{out}");

        // The same rules on disk.
        let mut disk = OpenCodeAgents { names: agents.names.clone(), complete: true, ..Default::default() };
        discover_opencode_config(
            &format!(r#"{{"permission":{{"*":"{effect}"}},"agent":{{"reviewer":{{"permission":"allow"}}}}}}"#),
            &mut |_: Option<&str>| {},
            &mut disk.tool_rules,
            &mut false,
            &mut BTreeSet::new(),
        );
        let (out, perm) =
            opencode_tool_grants_with("{}", None, &["pandacode_explore"], &disk).unwrap();
        let cfg: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert!(perm.is_none());
        assert!(served_grants(&cfg).is_empty(), "{out}");
        assert!(served_grants(&cfg["agent"]["writer"]).is_empty(), "{out}");
        // An agent-wide allow is not an exact decision: the reviewer inherits the withhold,
        // and its own allow (after every top-level rule) still applies in OpenCode.
        assert!(served_grants(&cfg["agent"]["reviewer"]).is_empty(), "{out}");
    }
}

#[test]
fn skill_manager_opencode_mode_wildcards_are_not_user_withholds() {
    let tool = "pandacode_architect_pandacode_explore";
    let agents = OpenCodeAgents {
        names: BTreeSet::from(["reviewer".into()]),
        complete: true,
        ..Default::default()
    };
    // PandaCode's mode writes the bare `*` at the top level and in build/plan.
    let text = r#"{"permission":{"*":"ask","read":"allow"},"agent":{"build":{"permission":{"*":"deny"}},"plan":{"permission":{"*":"ask"}},"reviewer":{"permission":{"*":"deny"}}},"agents":{"plan":{"permissions":[{"action":"*","resource":"*","effect":"deny"}]}}}"#;
    let (out, _) =
        opencode_tool_grants_with(text, None, &["pandacode_explore"], &agents).unwrap();
    let cfg: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(cfg["permission"][tool], "allow", "{out}");
    assert_eq!(cfg["agent"]["build"]["permission"][tool], "allow", "{out}");
    assert_eq!(cfg["agent"]["plan"]["permission"][tool], "allow", "{out}");
    assert!(!served_grants(&cfg["agents"]["plan"]).is_empty(), "{out}");
    // The user's own agent wildcard is not the mode's.
    assert!(served_grants(&cfg["agent"]["reviewer"]).is_empty(), "{out}");

    // Text skill enforcement cannot rewrite (a sentinel skill slot) never had the mode
    // applied: its top-level `*` is the user's own.
    let text = r#"{"permission":{"skill":{env:SKILLS},"*":"deny"}}"#;
    let (out, perm) =
        opencode_tool_grants_with(text, None, &["pandacode_explore"], &agents).unwrap();
    assert!(!out.contains(tool), "{out}");
    assert!(perm.is_none_or(|perm| !perm.contains(tool)));
}

#[test]
fn skill_manager_opencode_wildcard_matching_follows_opencode() {
    let name = "pandacode_architect_pandacode_explore";
    for (pattern, expected) in [
        ("*", true),
        ("pandacode_*", true),
        ("pandacode_architect_*", true),
        ("*_explore", true),
        ("pandacode_architect_pandacode_explor?", true),
        ("pandacode_* *", true),
        ("PandaCode_Architect_*", true),
        ("pandacode_architect_pandacode_explore?", false),
        ("pandacode_architect_pandacode_tool_*", false),
        ("other_*", false),
        ("pandacode", false),
    ] {
        assert_eq!(opencode_wildcard_matches(pattern, name), expected, "{pattern}");
    }
}

#[test]
fn skill_manager_opencode_tool_grants_preserve_env_and_file_tokens_inline() {
    let tool = "pandacode_architect_pandacode_explore";
    let trailing = trailing_key(tool);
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

    // 1.x JSONC with unquoted {env:...} & {file:...}, comments containing {env:...},
    // quoted strings containing {env:...}, path characters `//` and `/*` inside {file:...},
    // and a literal string that collides with the initial sentinel prefix.
    let v1_text = r#"{
            // comment mentioning {env:IN_COMMENT}
            /* block comment mentioning {file:./ignored.txt} */
            "note": "literal {env:IN_STRING} and \u0001pc_oc_tok_0_0\u0001",
            "provider": {
                "work": {
                    "options": {
                        "timeout": {env:TIMEOUT},
                        "retries": {env:TIMEOUT},
                        "cert": {file:~/certs/my /*ca*/ cert.pem},
                        "unc": {file://server/share/token.txt},
                        "win": {file:C:\Users\me\secret.txt},
                    }
                }
            },
            "mcp": {"x": {}},
        }"#;
    let (v1_out, v1_perm) =
        opencode_tool_grants_with(v1_text, None, &["pandacode_explore"], &agents).unwrap();
    assert!(v1_perm.is_none(), "no OPENCODE_PERMISSION needed when inline parsed");
    for expected in [
        r#""timeout":{env:TIMEOUT}"#,
        r#""retries":{env:TIMEOUT}"#,
        r#""cert":{file:~/certs/my /*ca*/ cert.pem}"#,
        r#""unc":{file://server/share/token.txt}"#,
        r#""win":{file:C:\Users\me\secret.txt}"#,
        r#"literal {env:IN_STRING} and \u0001pc_oc_tok_0_0\u0001"#,
    ] {
        assert!(v1_out.contains(expected), "missing {expected} in {v1_out}");
    }
    assert!(!v1_out.contains("IN_COMMENT"), "{v1_out}");
    let (scrubbed, _) = scrub_opencode_tokens(&v1_out);
    let cfg: serde_json::Value = serde_json::from_str(&scrubbed).unwrap();
    assert_eq!(cfg["permission"][tool], "allow");
    assert_eq!(cfg["permission"][&trailing], "allow");
    for name in ["build", "plan", "general", "explore", "custom-v2"] {
        assert_eq!(cfg["agent"][name]["permission"][tool], "allow", "{name}");
        assert_eq!(
            cfg["agent"][name]["permission"][&trailing], "allow",
            "{name}"
        );
    }

    // 2.x inline config with {env:...} and {file:...} tokens gets native 2.x grants
    // directly in OPENCODE_CONFIG_CONTENT without falling back to OPENCODE_PERMISSION.
    let v2_text = r#"{
            "provider": {"work": {"options": {"timeout": {env:TIMEOUT}}}},
            "permissions": [{"action": "*", "resource": "*", "effect": "ask"}],
            "agents": {
                "build": {
                    "system": {file:./build.md},
                    "permissions": [{"action": "*", "resource": "*", "effect": "deny"}]
                },
                "custom-v2": {
                    "permissions": [{"action": "edit", "resource": "*", "effect": "deny"}]
                }
            }
        }"#;
    let (v2_out, v2_perm) =
        opencode_tool_grants_with(v2_text, None, &["pandacode_explore"], &agents).unwrap();
    assert!(v2_perm.is_none());
    assert!(v2_out.contains(r#""timeout":{env:TIMEOUT}"#), "{v2_out}");
    assert!(v2_out.contains(r#""system":{file:./build.md}"#), "{v2_out}");
    let (scrubbed_v2, _) = scrub_opencode_tokens(&v2_out);
    let cfg_v2: serde_json::Value = serde_json::from_str(&scrubbed_v2).unwrap();
    assert!(cfg_v2.get("permission").is_none(), "{v2_out}");
    assert!(cfg_v2.get("agent").is_none(), "{v2_out}");
    for name in ["build", "plan", "general", "explore", "custom-v2"] {
        let rules = cfg_v2["agents"][name]["permissions"].as_array().unwrap();
        let last_two = &rules[rules.len() - 2..];
        assert_eq!(
            last_two,
            &[
                serde_json::json!({"action": tool, "resource": "*", "effect": "allow"}),
                serde_json::json!({"action": trailing, "resource": "*", "effect": "allow"}),
            ],
            "{name}: {v2_out}"
        );
    }
}

#[test]
fn skill_manager_opencode_v2_deny_and_tool_grants_compose_without_v1_keys() {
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
    let v2_connection = r#"{
            "provider": {"work": {"options": {"timeout": {env:TIMEOUT}}}},
            "permissions": [{"action": "*", "resource": "*", "effect": "allow"}],
            "agents": {
                "build": {"permissions": [{"action": "*", "resource": "*", "effect": "allow"}]},
                "custom-v2": {"permissions": [{"action": "edit", "resource": "*", "effect": "deny"}]}
            }
        }"#;

    // Step 1: skill denies via `opencode_launch_with` stay in native 2.x schema.
    let launch = opencode_launch_with(v2_connection, None, &disabled, &agents);
    assert!(launch.enforced);
    assert!(launch.content.contains(r#""timeout":{env:TIMEOUT}"#));
    let (scrubbed_deny, _) = scrub_opencode_tokens(&launch.content);
    let after_deny: serde_json::Value = serde_json::from_str(&scrubbed_deny).unwrap();
    assert!(
        after_deny.get("permission").is_none(),
        "2.x config must not receive 1.x permission: {}",
        launch.content
    );
    assert!(
        after_deny.get("agent").is_none(),
        "2.x config must not receive 1.x agent: {}",
        launch.content
    );
    let expected_denies = [
        serde_json::json!({"action": "skill", "resource": "review", "effect": "deny"}),
        serde_json::json!({"action": "skill", "resource": "review *", "effect": "deny"}),
    ];
    let top = after_deny["permissions"].as_array().unwrap();
    assert_eq!(&top[top.len() - 2..], &expected_denies);
    for name in ["build", "plan", "general", "explore", "custom-v2"] {
        let rules = after_deny["agents"][name]["permissions"].as_array().unwrap();
        assert_eq!(&rules[rules.len() - 2..], &expected_denies, "{name}");
    }

    // Step 2: bound-tool grants compose on top of the denied 2.x config without suppression.
    let (final_inline, _) = opencode_tool_grants_with(
        &launch.content,
        launch.permission.as_deref(),
        &["pandacode_explore", "pandacode_tool_list", "pandacode_tool_save"],
        &agents,
    )
    .unwrap();
    assert!(final_inline.contains(r#""timeout":{env:TIMEOUT}"#));
    let (scrubbed_final, _) = scrub_opencode_tokens(&final_inline);
    let final_cfg: serde_json::Value = serde_json::from_str(&scrubbed_final).unwrap();
    assert!(final_cfg.get("permission").is_none(), "{final_inline}");
    assert!(final_cfg.get("agent").is_none(), "{final_inline}");
    for name in ["build", "plan", "general", "explore", "custom-v2"] {
        let rules = final_cfg["agents"][name]["permissions"].as_array().unwrap();
        assert!(
            rules.contains(&expected_denies[0]) && rules.contains(&expected_denies[1]),
            "missing skill deny on {name}: {final_inline}"
        );
        for tool in [
            "pandacode_architect_pandacode_explore",
            "pandacode_architect_pandacode_tool_list",
            "pandacode_architect_pandacode_tool_save",
        ] {
            assert!(
                rules.contains(&serde_json::json!({
                    "action": tool,
                    "resource": "*",
                    "effect": "allow"
                })),
                "missing {tool} grant on {name}: {final_inline}"
            );
        }
    }

    // Step 3: 2.x agents-only config (no top-level permissions) creates top-level permissions
    // without injecting 1.x keys.
    let agents_only = r#"{"agents":{"build":{"model":"work/m"}}}"#;
    let launch_ao = opencode_launch_with(agents_only, None, &disabled, &agents);
    let cfg_ao: serde_json::Value = serde_json::from_str(&launch_ao.content).unwrap();
    assert!(cfg_ao.get("permission").is_none());
    assert!(cfg_ao.get("agent").is_none());
    assert_eq!(cfg_ao["permissions"].as_array().unwrap(), &expected_denies);
    assert_eq!(cfg_ao["agents"]["build"]["model"], "work/m");
    assert_eq!(
        cfg_ao["agents"]["build"]["permissions"].as_array().unwrap(),
        &expected_denies
    );

    // Step 4: mixed 1.x + 2.x config denies each agent in the schema OpenCode reads for it,
    // without creating `agents.plan` over an existing `agent.plan`.
    let mixed = serde_json::json!({
        "permission": {"*": "allow"},
        "permissions": [{"action": "*", "resource": "*", "effect": "allow"}],
        "agents": {
            "build": {"permissions": [{"action": "*", "resource": "*", "effect": "allow"}]}
        },
        "agent": {
            "plan": {"model": "work/plan", "permission": {"*": "allow"}}
        }
    })
    .to_string();
    let launch_mixed = opencode_launch_with(&mixed, None, &disabled, &agents);
    let cfg_mixed: serde_json::Value = serde_json::from_str(&launch_mixed.content).unwrap();
    assert_eq!(cfg_mixed["permission"]["skill"]["review"], "deny");
    assert_eq!(
        &cfg_mixed["permissions"].as_array().unwrap()[1..],
        &expected_denies
    );
    assert!(
        cfg_mixed["agents"].get("plan").is_none(),
        "must not shadow legacy agent.plan: {}",
        launch_mixed.content
    );
    assert_eq!(cfg_mixed["agent"]["plan"]["model"], "work/plan");
    assert_eq!(cfg_mixed["agent"]["plan"]["permission"]["skill"]["review"], "deny");
    for v2_name in ["build", "general", "explore", "custom-v2"] {
        let rules = cfg_mixed["agents"][v2_name]["permissions"]
            .as_array()
            .unwrap();
        assert_eq!(&rules[rules.len() - 2..], &expected_denies, "{v2_name}");
    }
}

#[test]
fn skill_manager_opencode_mixed_v2_disk_and_v1_inline_enforces_and_grants_v2_agents() {
    let fixture = crate::skill_manager::tests::Fixture::new();
    let root = fixture.0.join("repo");
    fs::create_dir_all(root.join(".git")).unwrap();
    // Disk defines V2 `agents.plan` and `agents.custom-v2`, plus V1-only `agent.legacy-only`.
    fs::write(
        root.join("opencode.json"),
        serde_json::json!({
            "agent": {
                "legacy-only": {"permission": {"*": "allow"}}
            },
            "agents": {
                "plan": {"permissions": [{"action": "*", "resource": "*", "effect": "allow"}]},
                "custom-v2": {"permissions": [{"action": "edit", "resource": "*", "effect": "deny"}]}
            }
        })
        .to_string(),
    )
    .unwrap();
    let discovered = opencode_all_agents_with_env(Some(&root), &OpenCodeEnv::default());
    assert!(discovered.has_v2_permissions);
    assert!(discovered.names.contains("legacy-only"));
    assert!(discovered.disk_v2_agents.contains("plan"));
    assert!(discovered.disk_v2_agents.contains("custom-v2"));
    assert!(!discovered.disk_v2_agents.contains("legacy-only"));

    // Inline uses legacy V1 `agent` for both `plan` (which IS a disk V2 agent) and
    // `legacy-only` (which is NOT a disk V2 agent).
    let inline_v1 = serde_json::json!({
        "agent": {
            "plan": {"model": "work/plan", "permission": {"*": "allow"}},
            "legacy-only": {"model": "work/legacy", "permission": {"*": "allow"}}
        }
    })
    .to_string();
    let disabled = BTreeSet::from(["review".into()]);
    let expected_denies = [
        serde_json::json!({"action": "skill", "resource": "review", "effect": "deny"}),
        serde_json::json!({"action": "skill", "resource": "review *", "effect": "deny"}),
    ];

    // 1. Skill denies must reach `agents.plan` (because disk defines V2 `agents.plan`, so
    // OpenCode 2.x ignores `agent.plan`) without shadowing `agent.legacy-only`.
    let launch = opencode_launch_with(&inline_v1, None, &disabled, &discovered);
    assert!(launch.enforced);
    let denied_cfg: serde_json::Value = serde_json::from_str(&launch.content).unwrap();
    for v2_name in ["plan", "build", "general", "explore", "custom-v2"] {
        let rules = denied_cfg["agents"][v2_name]["permissions"]
            .as_array()
            .unwrap();
        assert_eq!(&rules[rules.len() - 2..], &expected_denies, "{v2_name}: {}", launch.content);
    }
    assert!(
        denied_cfg["agents"].get("legacy-only").is_none(),
        "must not shadow legacy-only without disk V2 agents entry: {}",
        launch.content
    );
    assert_eq!(denied_cfg["agent"]["legacy-only"]["permission"]["skill"]["review"], "deny");

    // 2. Bound-tool grants must also reach `agents.plan` while still not shadowing `legacy-only`.
    let tool = "pandacode_architect_pandacode_explore";
    let trailing = trailing_key(tool);
    let (granted_inline, _) = opencode_tool_grants_with(
        &inline_v1,
        None,
        &["pandacode_explore"],
        &discovered,
    )
    .unwrap();
    let granted_cfg: serde_json::Value = serde_json::from_str(&granted_inline).unwrap();
    for v2_name in ["plan", "build", "general", "explore", "custom-v2"] {
        let rules = granted_cfg["agents"][v2_name]["permissions"]
            .as_array()
            .unwrap();
        assert!(
            rules.iter().any(|r| r["action"] == tool && r["effect"] == "allow"),
            "{v2_name}: {granted_inline}"
        );
        assert!(
            rules.iter().any(|r| r["action"] == trailing && r["effect"] == "allow"),
            "{v2_name}: {granted_inline}"
        );
    }
    assert!(
        granted_cfg["agents"].get("legacy-only").is_none(),
        "must not shadow legacy-only without disk V2 agents entry: {granted_inline}"
    );
    assert_eq!(granted_cfg["agent"]["legacy-only"]["permission"][tool], "allow");

    // 3. Mode policy (`apply_mode_permission`): updates `agents.plan` when disk has V2
    // `agents.plan`, but does NOT create `agents.plan` when disk has only top-level V2
    // `permissions` and inline defines legacy `agent.plan`.
    let mode_policy = serde_json::json!({"*": "deny", "read": "allow"});
    let with_disk_v2 =
        opencode_enforcement_with(&inline_v1, &disabled, &discovered, Some(&mode_policy));
    let with_disk_v2_cfg: serde_json::Value = serde_json::from_str(&with_disk_v2).unwrap();
    let plan_rules = with_disk_v2_cfg["agents"]["plan"]["permissions"]
        .as_array()
        .unwrap();
    assert_eq!(plan_rules[0]["action"], "*");
    assert_eq!(plan_rules[0]["effect"], "deny");

    let disk_top_only_agents = OpenCodeAgents {
        names: ["build", "plan", "general", "explore"]
            .into_iter()
            .map(String::from)
            .collect(),
        complete: true,
        has_v2_permissions: true,
        ..Default::default()
    };
    let without_disk_v2_plan = opencode_enforcement_with(
        &inline_v1,
        &disabled,
        &disk_top_only_agents,
        Some(&mode_policy),
    );
    let without_cfg: serde_json::Value =
        serde_json::from_str(&without_disk_v2_plan).unwrap();
    assert!(
        without_cfg["agents"].get("plan").is_none(),
        "must not shadow inline agent.plan when disk has no agents.plan: {without_disk_v2_plan}"
    );
    assert_eq!(without_cfg["agent"]["plan"]["model"], "work/plan");
    assert_eq!(without_cfg["agent"]["plan"]["permission"]["*"], "deny");
    assert_eq!(without_cfg["agent"]["plan"]["permission"]["skill"]["review"], "deny");
    assert!(without_cfg["agents"]["build"]["permissions"].is_array());
}
