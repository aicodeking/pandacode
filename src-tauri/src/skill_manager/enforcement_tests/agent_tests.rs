use super::*;
#[test]
fn skill_manager_opencode_deny_overrides_an_agent_level_allow_in_every_known_agent() {
    let text = r#"{"agent":{"custom":{"permission":{"skill":{"review":"allow","*":"allow"}}},"build":{"permission":{"skill":"allow"}}}}"#;
    let agents = OpenCodeAgents {
        names: ["build", "plan", "general", "explore", "from-file", "team/auditor"]
            .into_iter()
            .map(String::from)
            .collect(),
        ..Default::default()
    };
    let output = opencode_configuration_with(text, &BTreeSet::from(["review".into()]), &agents, None);
    let config: serde_json::Value = serde_json::from_str(&output).unwrap();
    for agent in [
        "custom",
        "build",
        "plan",
        "general",
        "explore",
        "from-file",
        "team/auditor",
    ] {
        let skill = &config["agent"][agent]["permission"]["skill"];
        assert_eq!(skill["review"], "deny", "{agent}: {output}");
    }
    // OpenCode applies the last matching rule: the manager deny follows the agent's allows.
    let custom = output.find(r#""custom""#).unwrap();
    let tail = &output[custom..];
    assert!(tail.find(r#""*":"allow""#).unwrap() < tail.find(r#""review":"deny""#).unwrap());
}
