use super::*;
#[test]
fn skill_manager_opencode_jsonc_preserves_strings_and_denies() {
    let text = r#"{
            // account configuration
            "url": "https://example.com/a/*b*/,}",
            "quoted": "\"//not a comment",
            "permission": {"skill": {"review*": "allow",},},
        }"#;
    let output = opencode_configuration(text, &BTreeSet::from(["review".into()]));
    let config: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert_eq!(config["url"], "https://example.com/a/*b*/,}");
    assert_eq!(config["quoted"], "\"//not a comment");
    assert_eq!(config["permission"]["skill"]["review"], "deny");
    for text in ["invalid", "[]", "null"] {
        let output = opencode_configuration(text, &BTreeSet::from(["*".into()]));
        let config: serde_json::Value = serde_json::from_str(&output).unwrap();
        assert_eq!(config["permission"]["skill"]["*"], "deny");
    }
}
#[test]
fn skill_manager_opencode_manager_denies_are_last_in_all_agents() {
    for pattern in ["review", "review*"] {
        let permission = format!(
            r#"{{"*":"allow","skill":{{"*":"deny","{pattern}":"allow","z*":"ask"}},"s*":"allow"}}"#
        );
        let text = r#"{"permission":PERM,"agent":{"build":{"permission":PERM},"plan":{"permission":PERM},"custom":{"permission":PERM}}}"#.replace("PERM", &permission);
        // Top level, build, plan, custom and the general/explore built-ins.
        for disabled in ["review", "*"] {
            let output = opencode_configuration(&text, &BTreeSet::from([disabled.into()]));
            // Denies must follow both wildcard permission and skill-resource allows.
            assert_eq!(
                output
                    .matches(&format!(r#""{disabled} *":"deny"}}}}"#))
                    .count(),
                6,
                "{output}"
            );
        }
    }
}
