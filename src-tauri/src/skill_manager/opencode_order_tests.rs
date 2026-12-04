//! OpenCode merges config layers keeping the first layer's key order and applies the last
//! matching permission rule; these tests replay that merge on what a launch sends.
use super::*;

#[path = "opencode_order_tests/grants.rs"]
mod grants;
#[path = "opencode_order_tests/precedence.rs"]
mod precedence;
#[path = "opencode_order_tests/sentinels.rs"]
mod sentinels;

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
