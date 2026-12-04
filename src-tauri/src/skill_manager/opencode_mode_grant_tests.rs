//! End-to-end OpenCode launch order: the selected mode is written into the inline config
//! (`opencode_enforcement_with`, as `acp::configuration` does), then bound-tool grants are
//! appended to that output (`opencode_tool_grants_with`, as `acp::allow_tools_with_agents`).
use super::*;

const SERVED: [&str; 3] = ["pandacode_explore", "pandacode_tool_list", "pandacode_tool_save"];
const MODES: [&str; 4] = ["standard", "auto", "full", "plan"];

/// The policies `acp::configuration` writes for each PandaCode mode.
fn mode_policy(mode: &str) -> serde_json::Value {
    match mode {
        "full" => serde_json::json!({"*":"allow"}),
        "auto" => serde_json::json!({"*":"ask","read":"allow","glob":"allow","grep":"allow","edit":"allow"}),
        "plan" => serde_json::json!({"*":"deny","read":"allow","glob":"allow","grep":"allow","list":"allow","lsp":"allow","webfetch":"allow","websearch":"allow","external_directory":"ask"}),
        _ => serde_json::json!({"*":"ask","read":"allow","glob":"allow","grep":"allow"}),
    }
}

fn agents() -> OpenCodeAgents {
    OpenCodeAgents {
        names: BTreeSet::from(["reviewer".into()]),
        complete: true,
        ..Default::default()
    }
}

/// The inline config and `OPENCODE_PERMISSION` one launch ends with.
fn launch(
    mode: &str,
    inline: &str,
    permission: Option<&str>,
    disabled: &BTreeSet<String>,
) -> (String, Option<String>, String) {
    let agents = agents();
    let configured = opencode_enforcement_with(inline, disabled, &agents, Some(&mode_policy(mode)));
    let (out, permission) =
        opencode_tool_grants_with(&configured, permission, &SERVED, &agents).unwrap();
    (configured, permission, out)
}

/// Every allow grant for a served tool anywhere in a JSON document (v1 keys and v2 rules).
fn allow_grants(value: &serde_json::Value) -> Vec<String> {
    let served = |action: &str| {
        SERVED
            .iter()
            .any(|name| action.starts_with(&format!("{TOOL_PERMISSION_PREFIX}{name}")))
    };
    let mut found = Vec::new();
    match value {
        serde_json::Value::Object(map) => {
            if map.get("effect").and_then(|e| e.as_str()) == Some("allow")
                && map.get("action").and_then(|a| a.as_str()).is_some_and(served)
            {
                found.push(map["action"].to_string());
            }
            for (key, value) in map {
                if served(key) && value.as_str() == Some("allow") {
                    found.push(key.clone());
                }
                found.extend(allow_grants(value));
            }
        }
        serde_json::Value::Array(items) => items.iter().for_each(|v| found.extend(allow_grants(v))),
        _ => {}
    }
    found
}

fn assert_no_grants(out: &str, permission: Option<&str>, context: &str) {
    let cfg: serde_json::Value = serde_json::from_str(out).unwrap();
    assert!(allow_grants(&cfg).is_empty(), "{context}: {out}");
    if let Some(permission) = permission {
        let env: serde_json::Value = serde_json::from_str(permission).unwrap();
        assert!(allow_grants(&env).is_empty(), "{context}: {permission}");
    }
}

/// The key order of one v1 permission object.
fn keys(config: &str, path: &[&str]) -> Vec<String> {
    let (object, _) = parse_opencode_config(config).unwrap();
    let mut scope = &object;
    for key in path {
        match scope.get(key) {
            Some(Json::Object(next)) => scope = next,
            other => panic!("{key}: {}", other.is_some()),
        }
    }
    scope.0.iter().map(|(k, _)| k.clone()).collect()
}

#[test]
fn skill_manager_opencode_inline_wildcard_deny_and_ask_survive_the_mode_rewrite() {
    let none = BTreeSet::new();
    let review = BTreeSet::from(["review".to_owned()]);
    for effect in ["deny", "ask"] {
        let texts = [
            format!(r#"{{"permission":{{"pandacode_architect_*":"{effect}"}}}}"#),
            format!(r#"{{"permission":{{"pandacode_*":{{"*":"{effect}"}}}}}}"#),
            format!(r#"{{"permission":{{"*":"{effect}","bash":"allow"}}}}"#),
            format!(r#"{{"permission":"{effect}"}}"#),
            format!(r#"{{"permissions":[{{"action":"pandacode_architect_*","resource":"*","effect":"{effect}"}}]}}"#),
            format!(r#"{{"permissions":[{{"action":"*","effect":"{effect}"}}]}}"#),
        ];
        for mode in MODES {
            for disabled in [&none, &review] {
                for text in &texts {
                    let (configured, permission, out) = launch(mode, text, None, disabled);
                    let context = format!("{mode} {effect} {text}");
                    assert_no_grants(&out, permission.as_deref(), &context);
                    // OpenCode still follows the mode: the kept rule sits before its `*`.
                    if text.contains(r#""permission""#) {
                        let order = keys(&configured, &["permission"]);
                        let kept = order.iter().position(|k| k.starts_with("pandacode_"));
                        let star = order.iter().position(|k| k == "*");
                        assert!(kept.is_some() && kept < star, "{context}: {configured}");
                    }
                }
            }
            // The same rule in a mode-owned agent withholds that agent; `reviewer`, which the
            // mode does not rewrite, keeps its grant through the top level.
            for agent in ["build", "plan"] {
                let text = format!(
                    r#"{{"agent":{{"{agent}":{{"permission":{{"pandacode_architect_*":"{effect}"}}}}}}}}"#
                );
                let (_, _, out) = launch(mode, &text, None, &none);
                let cfg: serde_json::Value = serde_json::from_str(&out).unwrap();
                let context = format!("{mode} {agent}: {out}");
                assert!(allow_grants(&cfg["agent"][agent]).is_empty(), "{context}");
                assert!(!allow_grants(&cfg["agent"]["reviewer"]).is_empty(), "{context}");
                assert!(!allow_grants(&cfg["permission"]).is_empty(), "{context}");
            }
        }
    }
}

#[test]
fn skill_manager_opencode_mode_rewrite_keeps_grants_for_allows_and_unrelated_wildcards() {
    let none = BTreeSet::new();
    let tool = "pandacode_architect_pandacode_explore";
    for mode in MODES {
        for text in [
            "{}",
            r#"{"permission":{"pandacode_*":"allow","*":"allow"}}"#,
            r#"{"permission":{"other_server_*":"deny","bash":{"*":"ask"},"*":"allow"}}"#,
            r#"{"permissions":[{"action":"other_*","resource":"*","effect":"deny"}]}"#,
        ] {
            let (configured, _, out) = launch(mode, text, None, &none);
            let cfg: serde_json::Value = serde_json::from_str(&out).unwrap();
            assert_eq!(cfg["permission"][tool], "allow", "{mode} {text}: {out}");
            assert_eq!(cfg["agent"]["plan"]["permission"][tool], "allow", "{mode}: {out}");
            // Unrelated user rules are still replaced by the mode.
            assert!(!configured.contains("other_"), "{mode}: {configured}");
        }
    }
    // An exact user deny is still re-asserted after the mode's wildcard.
    let text = format!(r#"{{"permission":{{"{tool}":"deny"}}}}"#);
    let (_, _, out) = launch("full", &text, None, &none);
    let cfg: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(cfg["permission"][tool], "deny", "{out}");
}

#[test]
fn skill_manager_opencode_unparseable_inline_withholds_grants_in_every_mode() {
    let none = BTreeSet::new();
    let review = BTreeSet::from(["review".to_owned()]);
    let opaque = r#"{"provider":{"work": broken"#;
    for mode in MODES {
        // Without skill denies the text reaches OpenCode untouched and no grant is added.
        let (configured, permission, out) = launch(mode, opaque, None, &none);
        assert_eq!(configured, opaque);
        assert_eq!(out, opaque);
        assert!(permission.is_none(), "{mode}: {permission:?}");
        // An existing OPENCODE_PERMISSION is kept without grants.
        let existing = r#"{"skill":{"review":"deny"}}"#;
        let (_, permission, out) = launch(mode, opaque, Some(existing), &none);
        assert_eq!(out, opaque);
        let env: serde_json::Value = serde_json::from_str(&permission.unwrap()).unwrap();
        assert_eq!(env["skill"]["review"], "deny");
        assert!(allow_grants(&env).is_empty(), "{mode}: {env}");
        // With skill denies the text is replaced; the grant is still withheld.
        let (configured, permission, out) = launch(mode, opaque, None, &review);
        assert!(configured.contains(r#""review":"deny""#), "{mode}: {configured}");
        assert_no_grants(&out, permission.as_deref(), mode);
    }
}

#[test]
fn skill_manager_opencode_served_tool_wildcards_follow_opencode_matching() {
    for pattern in [
        "*",
        "pandacode_*",
        "pandacode_architect_*",
        "PandaCode_*",
        "pandacode_architect_pandacode_explor?",
        "*_explore",
        "pan?acode*",
        "pandacode_* *",
        "**",
    ] {
        assert!(may_match_served_tool(pattern), "{pattern}");
    }
    for pattern in ["other_*", "pandacode_architect_", "pandacode", "bash *", "skill*", "?"] {
        assert!(!may_match_served_tool(pattern), "{pattern}");
    }
    assert_eq!(served_tool_withhold("*", true).as_deref(), Some("pandacode_architect_*"));
    assert_eq!(served_tool_withhold("pandacode_*", true).as_deref(), Some("pandacode_*"));
    assert_eq!(served_tool_withhold("pandacode_*", false), None);
    assert_eq!(served_tool_withhold("pandacode_architect_pandacode_explore *", true), None);
    assert_eq!(served_tool_withhold("other_*", true), None);
}

#[test]
fn skill_manager_opencode_mode_written_twice_keeps_its_own_wildcard_out_of_user_rules() {
    // A launch writes the mode, then again after a named connection's environment.
    let agents = agents();
    let review = BTreeSet::from(["review".to_owned()]);
    let tool = "pandacode_architect_pandacode_explore";
    for mode in MODES {
        let policy = mode_policy(mode);
        for (text, granted) in [
            ("{}", true),
            (r#"{"permissions":[]}"#, true),
            (r#"{"permission":{"pandacode_*":"deny"}}"#, false),
            (r#"{"permissions":[{"action":"*","effect":"deny"}]}"#, false),
        ] {
            for disabled in [&BTreeSet::new(), &review] {
                let once = opencode_enforcement_with(text, disabled, &agents, Some(&policy));
                let twice = opencode_enforcement_with(&once, disabled, &agents, Some(&policy));
                let (out, _) = opencode_tool_grants_with(&twice, None, &SERVED, &agents).unwrap();
                let cfg: serde_json::Value = serde_json::from_str(&out).unwrap();
                let context = format!("{mode} {text}: {twice}");
                if granted {
                    assert_eq!(cfg["permission"][tool], "allow", "{context}");
                    assert!(!twice.contains("pandacode_architect_*"), "{context}");
                } else {
                    assert!(allow_grants(&cfg).is_empty(), "{context}");
                }
            }
        }
    }
}

/// Whether any allow grant for `pandacode_explore` is left in the output or the environment.
fn explore_granted(out: &str, permission: Option<&str>) -> bool {
    let granted = |text: &str| {
        let value: serde_json::Value = serde_json::from_str(text).unwrap();
        allow_grants(&value).iter().any(|grant| grant.contains("pandacode_explore"))
    };
    granted(out) || permission.is_some_and(granted)
}

/// R61: an exact rule spelled with other capitals than the served tool is not ignored: a
/// `deny` or `ask` withholds that tool's grant in every mode and layer; an `allow` keeps it.
#[test]
fn skill_manager_opencode_case_variant_exact_rules_withhold_grants() {
    let none = BTreeSet::new();
    let names = ["PandaCode_Architect_pandacode_explore", "pandacode_architect_PandaCode_Explore",
        "PANDACODE_ARCHITECT_PANDACODE_EXPLORE"];
    for mode in MODES {
        for name in names {
            for effect in ["deny", "ask"] {
                let inline = [
                    format!(r#"{{"permission":{{"{name}":"{effect}"}}}}"#),
                    format!(r#"{{"permission":{{"{name}":{{"*":"{effect}"}}}}}}"#),
                    format!(r#"{{"permissions":[{{"action":"{name}","effect":"{effect}"}}]}}"#),
                ];
                for text in &inline {
                    let (_, permission, out) = launch(mode, text, None, &none);
                    assert!(!explore_granted(&out, permission.as_deref()), "{mode} {text}: {out}");
                    let cfg: serde_json::Value = serde_json::from_str(&out).unwrap();
                    assert!(!allow_grants(&cfg).is_empty(), "other tools keep grants: {mode} {text}");
                }
                for agent in ["build", "reviewer"] {
                    let text = format!(r#"{{"agent":{{"{agent}":{{"permission":{{"{name}":"{effect}"}}}}}}}}"#);
                    let (_, _, out) = launch(mode, &text, None, &none);
                    let cfg: serde_json::Value = serde_json::from_str(&out).unwrap();
                    let agent_out = cfg["agent"][agent].to_string();
                    assert!(!explore_granted(&agent_out, None), "{mode} {agent} {name}: {out}");
                }
                let env = format!(r#"{{"{name}":"{effect}"}}"#);
                let (_, permission, out) = launch(mode, "{}", Some(&env), &none);
                assert!(!explore_granted(&out, permission.as_deref()), "{mode} env {env}: {permission:?}");
            }
            let allow = format!(r#"{{"permission":{{"{name}":"allow"}}}}"#);
            let (_, permission, out) = launch(mode, &allow, None, &none);
            assert!(explore_granted(&out, permission.as_deref()), "{mode} allow {name}: {out}");
        }
    }
}
