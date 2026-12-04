use super::*;

#[test]
fn skill_manager_opencode_native_exact_denies_respect_later_rules_and_resources() {
    let tool = "pandacode_architect_pandacode_explore";
    let alias = trailing_key(tool);
    let input = serde_json::json!({
        "agents": {
            "build": {"permissions": [
                {"action": alias, "resource": "*", "effect": "deny"},
                {"action": tool, "resource": "*", "effect": "allow"}
            ]},
            "plan": {"permissions": [
                {"action": tool, "resource": "private", "effect": "deny"}
            ]}
        }
    });
    let (inline, _) =
        opencode_tool_grants(&input.to_string(), None, &["pandacode_explore"]).unwrap();
    let config: serde_json::Value = serde_json::from_str(&inline).unwrap();
    let build = config["agents"]["build"]["permissions"].as_array().unwrap();
    assert_eq!(build[2]["action"], tool);
    assert_eq!(build[2]["effect"], "allow");
    assert_eq!(build[3]["action"], alias);
    assert_eq!(build[3]["effect"], "allow");
    assert_eq!(
        config["agents"]["plan"]["permissions"],
        serde_json::json!([
            {"action": tool, "resource": "private", "effect": "deny"},
            {"action": tool, "resource": "*", "effect": "deny"},
            {"action": alias, "resource": "*", "effect": "deny"},
        ])
    );
}

#[test]
fn skill_manager_opencode_tool_grants_append_to_native_permission_arrays() {
    let text = serde_json::json!({
        "permissions": [
            {"action": "*", "resource": "*", "effect": "ask"},
            {"action": "bash", "resource": "*", "effect": "deny"}
        ],
        "agents": {
            "build": {
                "permissions": [
                    {"action": "*", "resource": "*", "effect": "ask"}
                ]
            },
            "custom": {
                "permissions": [
                    {"action": "pandacode_architect_pandacode_explore", "resource": "*", "effect": "deny"},
                    {"action": "*", "resource": "*", "effect": "deny"}
                ]
            },
            "model_only": {
                "model": "work/model"
            }
        }
    })
    .to_string();

    let (inline, permission) = opencode_tool_grants(
        &text,
        Some(r#"{"bash":"ask"}"#),
        &["pandacode_explore", "pandacode_tool_list"],
    )
    .unwrap();

    let config: serde_json::Value = serde_json::from_str(&inline).unwrap();
    let expected_grants = [
        serde_json::json!({"action": "pandacode_architect_pandacode_explore", "resource": "*", "effect": "allow"}),
        serde_json::json!({"action": "pandacode_architect_pandacode_explore *", "resource": "*", "effect": "allow"}),
        serde_json::json!({"action": "pandacode_architect_pandacode_tool_list", "resource": "*", "effect": "allow"}),
        serde_json::json!({"action": "pandacode_architect_pandacode_tool_list *", "resource": "*", "effect": "allow"}),
    ];

    let top_rules = config["permissions"].as_array().unwrap();
    assert_eq!(top_rules.len(), 6);
    assert_eq!(top_rules[0]["effect"], "ask");
    assert_eq!(top_rules[1]["action"], "bash");
    assert_eq!(&top_rules[2..], &expected_grants);

    let build_rules = config["agents"]["build"]["permissions"].as_array().unwrap();
    assert_eq!(build_rules.len(), 5);
    assert_eq!(build_rules[0]["effect"], "ask");
    assert_eq!(&build_rules[1..], &expected_grants);

    // The exact deny is re-asserted; the agent's `*` deny withholds the other grant.
    let custom_rules = config["agents"]["custom"]["permissions"].as_array().unwrap();
    assert_eq!(custom_rules.len(), 4);
    assert_eq!(custom_rules[0]["action"], "pandacode_architect_pandacode_explore");
    assert_eq!(custom_rules[0]["effect"], "deny");
    assert_eq!(custom_rules[1]["effect"], "deny");
    assert_eq!(custom_rules[2]["effect"], "deny");
    assert_eq!(custom_rules[3]["effect"], "deny");
    assert!(!custom_rules.iter().any(|rule| rule["action"]
        .as_str()
        .is_some_and(|action| action.starts_with("pandacode_architect_pandacode_tool_list"))));

    // Agents without an existing `permissions` array (e.g. model-only overrides or `plan`)
    // still receive native 2.x grants so project-level agent wildcards cannot shadow them.
    assert_eq!(config["agents"]["model_only"]["model"], "work/model");
    assert_eq!(
        config["agents"]["model_only"]["permissions"]
            .as_array()
            .unwrap()
            .as_slice(),
        &expected_grants
    );
    for builtin in ["plan", "general", "explore"] {
        assert_eq!(
            config["agents"][builtin]["permissions"]
                .as_array()
                .unwrap()
                .as_slice(),
            &expected_grants,
            "{builtin}: {inline}"
        );
    }

    // Pure 2.x configs stay clean: no redundant legacy 1.x `permission` or `agent` keys are
    // injected alongside native `permissions`/`agents`.
    assert!(config.get("permission").is_none(), "{inline}");
    assert!(config.get("agent").is_none(), "{inline}");

    // `OPENCODE_PERMISSION` keeps the user's unrelated ask and gains the grants after it.
    let perm: serde_json::Value = serde_json::from_str(&permission.unwrap()).unwrap();
    assert_eq!(perm["bash"], "ask");
    assert_eq!(perm["pandacode_architect_pandacode_explore"], "allow");
}

#[test]
fn skill_manager_opencode_tool_grants_preserve_mixed_v1_and_v2_inline_configs() {
    let text = serde_json::json!({
        "permission": {"*": "ask"},
        "permissions": [{"action": "bash", "resource": "*", "effect": "deny"}],
        "agents": {
            "build": {
                "permissions": [{"action": "*", "resource": "*", "effect": "ask"}]
            }
        },
        "agent": {
            "plan": {
                "model": "work/plan-model",
                "permission": {"*": "ask"}
            }
        }
    })
    .to_string();

    let (inline, _) = opencode_tool_grants(&text, None, &["pandacode_explore"]).unwrap();
    let config: serde_json::Value = serde_json::from_str(&inline).unwrap();

    // Both native 2.x and existing legacy 1.x sections receive the grants at the end.
    let top_rules = config["permissions"].as_array().unwrap();
    assert_eq!(top_rules.len(), 3);
    assert_eq!(top_rules[0]["action"], "bash");
    assert_eq!(top_rules[1]["action"], "pandacode_architect_pandacode_explore");
    assert_eq!(
        top_rules[2]["action"],
        "pandacode_architect_pandacode_explore *"
    );
    assert_eq!(
        config["permission"]["pandacode_architect_pandacode_explore"],
        "allow"
    );

    let build_rules = config["agents"]["build"]["permissions"].as_array().unwrap();
    assert_eq!(build_rules.len(), 3);
    assert_eq!(build_rules[0]["effect"], "ask");
    assert_eq!(build_rules[1]["effect"], "allow");

    // `plan` is already configured under legacy `agent`, so `agents.plan` must not be created
    // (OpenCode 2.x would otherwise drop `agent.plan`'s model and permission rules).
    assert!(config["agents"].get("plan").is_none(), "{inline}");
    assert_eq!(config["agent"]["plan"]["model"], "work/plan-model");
    assert_eq!(
        config["agent"]["plan"]["permission"]["pandacode_architect_pandacode_explore"],
        "allow"
    );
}

#[test]
fn skill_manager_opencode_tool_grants_reinsert_after_wildcard_on_inline_alias_collision() {
    let tool = "pandacode_architect_pandacode_explore";
    let trailing = trailing_key(tool);
    // Allows only: a matching ask or deny would withhold the grant instead.
    let rules = format!(
        r#"{{"{tool}":"allow","{trailing}":"allow","pandacode_architect_*":"allow","*":"allow"}}"#
    );
    let agent_rules = rules.clone();
    let text = format!(
        r#"{{"permission":{rules},"agent":{{"build":{{"permission":{agent_rules}}},"plan":{{"permission":{agent_rules}}}}}}}"#
    );

    let (inline, permission) =
        opencode_tool_grants(&text, Some(&rules), &["pandacode_explore"]).unwrap();

    let assert_order = |obj: &Object, context: &str| {
        let keys: Vec<&str> = obj.0.iter().map(|(k, _)| k.as_str()).collect();
        let wildcard_pos = keys
            .iter()
            .position(|k| *k == "pandacode_architect_*")
            .unwrap();
        let star_pos = keys.iter().position(|k| *k == "*").unwrap();
        let exact_pos = keys.iter().position(|k| *k == tool).unwrap();
        let trailing_pos = keys.iter().position(|k| *k == trailing).unwrap();
        assert!(
            exact_pos > wildcard_pos && exact_pos > star_pos,
            "{context}: {keys:?}"
        );
        assert!(
            trailing_pos > exact_pos,
            "{context}: {keys:?}"
        );
        assert_eq!(
            serde_json::to_value(obj).unwrap()[tool],
            serde_json::json!("allow")
        );
        assert_eq!(
            serde_json::to_value(obj).unwrap()[&trailing],
            serde_json::json!("allow")
        );
    };

    let parsed: Object = serde_json::from_str(&inline).unwrap();
    let Json::Object(top) = &parsed.0.iter().find(|(k, _)| k == "permission").unwrap().1
    else {
        panic!("missing top-level permission");
    };
    assert_order(top, "top-level permission");

    let Json::Object(agents) = &parsed.0.iter().find(|(k, _)| k == "agent").unwrap().1 else {
        panic!("missing agent");
    };
    for name in ["build", "plan"] {
        let Json::Object(agent) = &agents.0.iter().find(|(k, _)| k == name).unwrap().1 else {
            panic!("missing agent {name}");
        };
        let Json::Object(perm) = &agent.0.iter().find(|(k, _)| k == "permission").unwrap().1
        else {
            panic!("missing {name} permission");
        };
        assert_order(perm, name);
    }

    let env_perm: Object = serde_json::from_str(&permission.unwrap()).unwrap();
    assert_order(&env_perm, "OPENCODE_PERMISSION");
}

#[test]
fn skill_manager_opencode_tool_grants_cover_general_explore_and_discovered_agents() {
    let tool = "pandacode_architect_pandacode_explore";
    let trailing = trailing_key(tool);
    let agents = OpenCodeAgents {
        names: BTreeSet::from([
            "build".into(),
            "plan".into(),
            "general".into(),
            "explore".into(),
            "custom-v1".into(),
            "custom-v2".into(),
        ]),
        complete: true,
        ..Default::default()
    };

    // 1.x inline config seeds all four built-ins plus discovered project/user agents.
    let (inline_v1, perm_v1) =
        opencode_tool_grants_with("{}", None, &["pandacode_explore"], &agents).unwrap();
    assert!(perm_v1.is_none());
    let cfg_v1: serde_json::Value = serde_json::from_str(&inline_v1).unwrap();
    assert!(cfg_v1.get("agents").is_none());
    for name in ["build", "plan", "general", "explore", "custom-v1", "custom-v2"] {
        assert_eq!(cfg_v1["agent"][name]["permission"][tool], "allow", "{name}");
        assert_eq!(
            cfg_v1["agent"][name]["permission"][&trailing], "allow",
            "{name}"
        );
    }

    // 2.x inline config seeds all four built-ins plus discovered agents under `agents`.
    let v2_in = serde_json::json!({
        "permissions": [{"action": "*", "resource": "*", "effect": "ask"}],
        "agents": {
            "custom-v2": {"permissions": [{"action": "edit", "resource": "*", "effect": "deny"}]}
        }
    })
    .to_string();
    let (inline_v2, _) =
        opencode_tool_grants_with(&v2_in, None, &["pandacode_explore"], &agents).unwrap();
    let cfg_v2: serde_json::Value = serde_json::from_str(&inline_v2).unwrap();
    assert!(cfg_v2.get("agent").is_none());
    for name in ["build", "plan", "general", "explore", "custom-v1", "custom-v2"] {
        let rules = cfg_v2["agents"][name]["permissions"].as_array().unwrap();
        let last_two = &rules[rules.len() - 2..];
        assert_eq!(
            last_two,
            &[
                serde_json::json!({"action": tool, "resource": "*", "effect": "allow"}),
                serde_json::json!({"action": trailing, "resource": "*", "effect": "allow"}),
            ],
            "{name}: {inline_v2}"
        );
    }

    // Mixed v1+v2 inline config preserves legacy `agent.<name>` without creating `agents.<name>`.
    let mixed_in = serde_json::json!({
        "agents": {
            "build": {"permissions": [{"action": "*", "resource": "*", "effect": "ask"}]}
        },
        "agent": {
            "plan": {"model": "work/plan", "permission": {"*": "ask"}},
            "custom-v1": {"model": "work/custom", "permission": {"edit": "deny"}}
        }
    })
    .to_string();
    let (inline_mixed, _) =
        opencode_tool_grants_with(&mixed_in, None, &["pandacode_explore"], &agents).unwrap();
    let cfg_mixed: serde_json::Value = serde_json::from_str(&inline_mixed).unwrap();
    for legacy in ["plan", "custom-v1"] {
        assert!(
            cfg_mixed["agents"].get(legacy).is_none(),
            "must not shadow legacy agent.{legacy}: {inline_mixed}"
        );
        assert_eq!(
            cfg_mixed["agent"][legacy]["permission"][tool], "allow",
            "{legacy}"
        );
    }
    for v2_name in ["build", "general", "explore", "custom-v2"] {
        let rules = cfg_mixed["agents"][v2_name]["permissions"]
            .as_array()
            .unwrap();
        assert_eq!(rules.last().unwrap()["action"], trailing, "{v2_name}");
        assert_eq!(rules.last().unwrap()["effect"], "allow", "{v2_name}");
    }
}

#[test]
fn skill_manager_opencode_tool_grants_keep_opaque_inline_and_grant_through_permission() {
    let tool = "pandacode_architect_pandacode_explore";
    let trailing = trailing_key(tool);
    let opaque = r#"{"provider":{"work": broken"#;

    // No served tools: still a no-op.
    assert!(opencode_tool_grants(opaque, None, &[]).is_none());

    // Genuinely broken inline text is kept verbatim and may hold a deny, so it withholds
    // every grant (as an unreadable disk config does) and adds no OPENCODE_PERMISSION.
    let (inline, perm) =
        opencode_tool_grants(opaque, None, &["pandacode_explore"]).unwrap();
    assert_eq!(inline, opaque);
    assert!(perm.is_none(), "{perm:?}");

    // Existing OPENCODE_PERMISSION object: rules and order kept, no grant appended.
    let existing = format!(
        r#"{{"{tool}":"deny","*":"ask","skill":{{"review":"deny"}}}}"#
    );
    let (inline, perm) =
        opencode_tool_grants(opaque, Some(&existing), &["pandacode_explore"]).unwrap();
    assert_eq!(inline, opaque);
    let perm: serde_json::Value = serde_json::from_str(&perm.unwrap()).unwrap();
    assert_eq!(perm[tool], "deny");
    assert_ne!(perm[&trailing], "allow", "{perm}");
    assert_eq!(perm["*"], "ask");
    assert_eq!(perm["skill"]["review"], "deny");

    // A bare action string still expands to a wildcard, without grants.
    for action in ["allow", "ask"] {
        let (inline, perm) = opencode_tool_grants(
            opaque,
            Some(&format!(r#""{action}""#)),
            &["pandacode_explore"],
        )
        .unwrap();
        assert_eq!(inline, opaque);
        assert_eq!(perm.as_deref(), Some(format!(r#"{{"*":"{action}"}}"#).as_str()));
    }
    // An exact allow already in OPENCODE_PERMISSION is the user's own and is kept.
    let (_, perm) = opencode_tool_grants(
        opaque,
        Some(&format!(r#"{{"{tool}":"allow"}}"#)),
        &["pandacode_explore"],
    )
    .unwrap();
    assert!(perm.unwrap().contains(&format!(r#""{tool}":"allow""#)));

    // Invalid or unusable OPENCODE_PERMISSION is left alone (no grants to add).
    for unusable in ["not-json", r#""sometimes""#, "42", "null"] {
        let (inline, perm) =
            opencode_tool_grants(opaque, Some(unusable), &["pandacode_explore"]).unwrap();
        assert_eq!(inline, opaque, "{unusable}");
        assert!(perm.is_none(), "{unusable}: {perm:?}");
    }

    // Malformed substitution tokens also stay opaque and withhold.
    for bad in [
        r#"{"x":{env:}}"#,
        r#"{"x":{file:}}"#,
        r#"{"x":{env:{nested}}}"#,
        r#"{"x":{env:A"B}}"#,
        r#"{"x":{env:A B}}"#,
    ] {
        let (inline, perm) =
            opencode_tool_grants(bad, None, &["pandacode_explore"]).unwrap();
        assert_eq!(inline, bad, "{bad}");
        assert!(perm.is_none(), "{bad}: {perm:?}");
    }

    // Structural permission/agent sentinels stay opaque too, but the sentinel may hold a deny,
    // so the grant is withheld (as for the same document on disk).
    for structural in [
        r#"{"permission":{env:PERM}}"#,
        r#"{"permissions":{env:PERMS}}"#,
        r#"{"agents":{file:./agents.json}}"#,
    ] {
        let (inline, perm) =
            opencode_tool_grants(structural, None, &["pandacode_explore"]).unwrap();
        assert_eq!(inline, structural, "{structural}");
        let perm: serde_json::Value = serde_json::from_str(&perm.unwrap()).unwrap();
        assert!(perm.get(tool).is_none(), "{structural}: {perm}");
        assert!(perm.get(&trailing).is_none(), "{structural}: {perm}");
    }
    // A sentinel in one agent's slot withholds only that agent; per-agent rules beat the
    // top-level OPENCODE_PERMISSION grant, so the global allow is still safe.
    let per_agent = r#"{"agents":{"build":{"permissions":{file:./p.json}}}}"#;
    let (inline, perm) =
        opencode_tool_grants(per_agent, None, &["pandacode_explore"]).unwrap();
    assert_eq!(inline, per_agent);
    assert!(perm.unwrap().contains(r#""allow""#));
}

#[test]
fn skill_manager_opencode_inline_structural_sentinel_keeps_literal_deny() {
    let tool = "pandacode_architect_pandacode_explore";
    let trailing = trailing_key(tool);
    let text = format!(r#"{{"permission":{{"{tool}":"deny"}},"agents":{{file:./agents.json}}}}"#);
    for existing in [None, Some(r#"{"bash":"ask"}"#)] {
        let (inline, perm) =
            opencode_tool_grants(&text, existing, &["pandacode_explore"]).unwrap();
        assert_eq!(inline, text);
        let perm: serde_json::Value = serde_json::from_str(&perm.unwrap()).unwrap();
        for key in [tool, trailing.as_str()] {
            assert_ne!(perm.get(key).and_then(|v| v.as_str()), Some("allow"), "{perm}");
        }
    }
}

#[test]
fn skill_manager_opencode_inline_structural_sentinel_matches_disk() {
    let tool = "pandacode_architect_pandacode_explore";
    let text = r#"{"permission":{env:PERM}}"#;
    let mut disk = OpenCodeAgents::default();
    discover_opencode_config(
        text,
        &mut |_: Option<&str>| {},
        &mut disk.tool_rules,
        &mut false,
        &mut BTreeSet::new(),
    );
    let disk_perm = grant_permission_env(None, &["pandacode_explore"], &mut disk.tool_rules, true)
        .unwrap();
    let (_, inline_perm) = opencode_tool_grants(text, None, &["pandacode_explore"]).unwrap();
    assert_eq!(inline_perm.as_deref(), Some(disk_perm.as_str()));
    assert!(!disk_perm.contains(tool), "{disk_perm}");
}
