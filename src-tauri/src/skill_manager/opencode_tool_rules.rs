//! OpenCode bound-tool grants: which `pandacode_architect_<tool>` rules a launch may append
//! after the user's own rules, and where (top level, each agent, `OPENCODE_PERMISSION`).
//!
//! OpenCode applies the last matching rule, and PandaCode's exact grant is always last, so a
//! grant would override any earlier user rule. A user `deny` or `ask` that matches a served
//! tool (an exact name, a wildcard such as `pandacode_architect_*`, `pandacode_*` or `*`, or an
//! agent-wide `"permission": "deny"`) therefore withholds the grant for that scope; an exact
//! `deny` is also re-asserted after the mode's wildcard. Wildcard and agent-wide `allow`s keep
//! the grant. Names match ignoring ASCII case on every platform: a `deny` or `ask` spelled
//! with other capitals than the served tool (`PandaCode_Architect_pandacode_explore`) withholds
//! the grant too. A `deny` or `ask` (or unreadable effect) for OpenCode's own `read`, `grep`,
//! `glob` or `list` permission, on any resource, explicitly denies explore in that scope:
//! the explorer reads files without going through those permissions.
use super::*;

pub(super) const TOOL_PERMISSION_PREFIX: &str = "pandacode_architect_";

/// OpenCode's own read permissions, whose `deny` or `ask` the explorer would bypass.
const READ_PERMISSIONS: [&str; 4] = ["read", "grep", "glob", "list"];

/// Whether an action targets OpenCode's read permissions beyond a blanket setting.
pub(super) fn read_permission_rule(action: &str) -> bool {
    action != "*"
        && READ_PERMISSIONS
            .iter()
            .any(|permission| opencode_wildcard_matches(action, permission))
}

pub(super) fn exact_tool_name(action: &str) -> Option<&str> {
    let name = action.strip_prefix(TOOL_PERMISSION_PREFIX)?;
    let name = name.strip_suffix(" *").unwrap_or(name);
    (!name.is_empty()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')))
    .then_some(name)
}

/// An action that starts with the served prefix in other capitals: not an exact rule, but it
/// may match a served tool, so a `deny` or `ask` there withholds like a wildcard.
fn case_variant_prefix(action: &str) -> bool {
    exact_tool_name(action).is_none()
        && action
            .get(..TOOL_PERMISSION_PREFIX.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(TOOL_PERMISSION_PREFIX))
}

/// OpenCode's `Wildcard.match`: `*` is any text, `?` one character, and a trailing ` *` also
/// matches the bare name. ASCII case is ignored, which can only withhold more grants.
pub(super) fn opencode_wildcard_matches(pattern: &str, text: &str) -> bool {
    fn glob(pattern: &[u8], text: &[u8]) -> bool {
        let (mut p, mut t) = (0, 0);
        // The most recent star and the text position it currently absorbs up to.
        let mut star: Option<(usize, usize)> = None;
        while t < text.len() {
            match pattern.get(p) {
                Some(b'*') => {
                    star = Some((p, t));
                    p += 1;
                }
                Some(&c) if c == b'?' || c.eq_ignore_ascii_case(&text[t]) => {
                    p += 1;
                    t += 1;
                }
                _ => match star {
                    Some((star_p, star_t)) => {
                        star = Some((star_p, star_t + 1));
                        p = star_p + 1;
                        t = star_t + 1;
                    }
                    None => return false,
                },
            }
        }
        pattern[p..].iter().all(|b| *b == b'*')
    }
    glob(pattern.as_bytes(), text.as_bytes())
        || pattern
            .strip_suffix(" *")
            .is_some_and(|base| glob(base.as_bytes(), text.as_bytes()))
}

/// Whether the OpenCode wildcard `pattern` can match some `pandacode_architect_<tool>`
/// permission: the pattern survives reading the whole prefix with input left to match.
pub(super) fn may_match_served_tool(pattern: &str) -> bool {
    fn reaches(pattern: &[u8]) -> bool {
        let close = |states: &mut [bool]| {
            for (i, byte) in pattern.iter().enumerate() {
                if states[i] && *byte == b'*' {
                    states[i + 1] = true;
                }
            }
        };
        let mut states = vec![false; pattern.len() + 1];
        states[0] = true;
        close(&mut states);
        for c in TOOL_PERMISSION_PREFIX.bytes() {
            let mut next = vec![false; pattern.len() + 1];
            for (i, byte) in pattern.iter().enumerate() {
                match *byte {
                    _ if !states[i] => {}
                    b'*' => next[i] = true,
                    b'?' => next[i + 1] = true,
                    byte if byte.eq_ignore_ascii_case(&c) => next[i + 1] = true,
                    _ => {}
                }
            }
            close(&mut next);
            states = next;
        }
        states[..pattern.len()].contains(&true)
    }
    reaches(pattern.as_bytes())
        || pattern
            .strip_suffix(" *")
            .is_some_and(|base| reaches(base.as_bytes()))
}

/// A v1 rule value that may deny or ask: any effect but a plain `allow` (a scrubbed
/// `{env:...}` sentinel or an unknown effect may hide a deny).
pub(super) fn may_withhold(value: &Json) -> bool {
    let not_allow = |value: &serde_json::Value| value.as_str().is_some_and(|e| e != "allow");
    match value {
        Json::Other(value) => not_allow(value),
        Json::Object(resources) => resources
            .0
            .iter()
            .any(|(_, value)| !matches!(value, Json::Other(v) if v.as_str() == Some("allow"))),
    }
}

/// The action under which a user's wildcard rule in a scope PandaCode's mode rewrites is kept,
/// when it is a deny or ask (`withholds`) that may match a bound tool. The rewrite places it
/// before the mode's own `*`, so OpenCode still follows the mode while the bound-tool grant
/// step reads it and withholds the grant, as it does for disk and `OPENCODE_PERMISSION` rules.
/// The user's bare `*` (or an agent-wide `"permission": "deny"`) collides with the mode's key
/// and is kept as `pandacode_architect_*`. A deny or ask for one of OpenCode's read
/// permissions is kept too (withholding the explore grant); an exact `read`, `grep`, `glob` or
/// `list`, which the mode also sets, is kept as its trailing-wildcard alias (`read *`), so the
/// mode's later rule still decides for OpenCode.
pub(super) fn served_tool_withhold(action: &str, withholds: bool) -> Option<String> {
    if withholds && read_permission_rule(action) {
        return Some(match READ_PERMISSIONS.contains(&action) {
            true => trailing_key(action),
            false => action.to_owned(),
        });
    }
    let pattern = action.contains(['*', '?']) || case_variant_prefix(action);
    if !withholds || !pattern || exact_tool_name(action).is_some() {
        return None;
    }
    if action == "*" {
        return Some(format!("{TOOL_PERMISSION_PREFIX}*"));
    }
    may_match_served_tool(action).then(|| action.to_owned())
}

#[derive(Clone, Copy)]
enum ToolGrant {
    Allow,
    Deny,
    Withhold,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResourceEffect {
    Allow,
    Deny,
    Ask,
    /// Unreadable `{env:...}` / `{file:...}` sentinel; may evaluate to `deny` or `ask`.
    Withheld,
}

/// Resource rules in evaluation order; `None` is an opaque sentinel key or whole-tool sentinel.
type ToolResources = Vec<(Option<String>, ResourceEffect)>;

fn resources_have(entries: &ToolResources, target: ResourceEffect) -> bool {
    entries.iter().any(|(_, effect)| *effect == target)
}

pub(super) fn is_sentinel_json(tokens: &OpenCodeTokens, value: &Json) -> bool {
    matches!(value, Json::Other(v) if tokens.is_sentinel_value(v))
}

#[derive(Clone, Debug, Default)]
struct ExactToolRules {
    // The trailing action alias shares the same entry; any surviving `Deny` fails closed.
    tools: BTreeMap<String, ToolResources>,
    // Wildcard actions with a `deny`, `ask` or unreadable effect; any served tool they match is
    // withheld in this scope.
    withheld_patterns: BTreeSet<String>,
    withheld: bool,
    // A `deny`, `ask` or unreadable rule for one of OpenCode's read permissions blocks explore.
    reads_restricted: bool,
}

impl ExactToolRules {
    fn record(&mut self, action: &str, resource: &str, effect: &str) {
        self.record_rule(action, resource, effect, false);
    }

    fn record_rule(&mut self, action: &str, resource: &str, effect: &str, in_place_merge: bool) {
        if matches!(effect, "deny" | "ask") && read_permission_rule(action) {
            self.reads_restricted = true;
        }
        let Some(name) = exact_tool_name(action) else {
            if matches!(effect, "deny" | "ask") {
                self.withhold_pattern(action);
            }
            return;
        };
        let effect = match effect {
            "allow" => ResourceEffect::Allow,
            "deny" => ResourceEffect::Deny,
            "ask" => ResourceEffect::Ask,
            _ => return,
        };
        self.record_entry(name, Some(resource.to_owned()), effect, in_place_merge);
    }

    fn record_entry(
        &mut self,
        name: &str,
        key: Option<String>,
        effect: ResourceEffect,
        in_place: bool,
    ) {
        if !in_place && key.as_deref() == Some("*") {
            self.tools.insert(name.to_owned(), vec![(key, effect)]);
            return;
        }
        let entries = self.tools.entry(name.to_owned()).or_default();
        if let Some(resource) = key.as_deref() {
            if in_place {
                if let Some(idx) = entries.iter().position(|(k, _)| k.as_deref() == Some(resource)) {
                    entries[idx].1 = effect;
                    if resource == "*" {
                        let mut i = 0;
                        entries.retain(|(k, _)| (i >= idx || k.is_none(), i += 1).0);
                    }
                    return;
                }
            } else {
                entries.retain(|(k, _)| k.as_deref() != Some(resource));
            }
            if resource == "*" {
                entries.retain(|(k, _)| in_place && k.is_none());
            }
        } else if entries.contains(&(None, ResourceEffect::Withheld)) {
            return;
        }
        entries.push((key, effect));
    }

    /// Only actions with wildcard characters, or the served prefix in other capitals, can match
    /// a served tool without being exact (patterns match ignoring ASCII case).
    fn withhold_pattern(&mut self, action: &str) {
        if action.contains(['*', '?']) || case_variant_prefix(action) {
            self.withheld_patterns.insert(action.to_owned());
        }
    }

    /// A rule whose effect or resource is unreadable (a sentinel) may be a deny.
    fn withhold_action(&mut self, action: &str) {
        if read_permission_rule(action) {
            self.reads_restricted = true;
        }
        match exact_tool_name(action) {
            Some(name) => self.record_entry(name, None, ResourceEffect::Withheld, false),
            None => self.withhold_pattern(action),
        }
    }

    /// `mode_owned`: this scope holds PandaCode's selected mode, whose bare `*` rule replaced
    /// the user's own before OpenCode reads it; that rule is not a user decision.
    fn collect_v1(&mut self, permission: &Object, tokens: &OpenCodeTokens, mode_owned: bool) {
        for (action, value) in &permission.0 {
            if tokens.contains_sentinel_str(action) {
                self.withhold();
                continue;
            }
            if mode_owned && action == "*" {
                continue;
            }
            match value {
                Json::Other(value) if tokens.is_sentinel_value(value) => self.withhold_action(action),
                Json::Other(value) => {
                    if let Some(effect) = value.as_str() {
                        self.record(action, "*", effect);
                    }
                }
                Json::Object(resources) => {
                    for (resource, value) in &resources.0 {
                        if tokens.contains_sentinel_str(resource) {
                            self.withhold_action(action);
                        } else if is_sentinel_json(tokens, value) {
                            if read_permission_rule(action) {
                                self.reads_restricted = true;
                            }
                            match exact_tool_name(action) {
                                Some(n) => self.record_entry(n, Some(resource.clone()), ResourceEffect::Withheld, true),
                                None => self.withhold_pattern(action),
                            }
                        } else if let Json::Other(v) = value {
                            if let Some(effect) = v.as_str() {
                                self.record_rule(action, resource, effect, true);
                            }
                        }
                    }
                }
            }
        }
    }

    fn collect_v2(&mut self, rule: &serde_json::Value, tokens: &OpenCodeTokens, mode_owned: bool) {
        if tokens.is_sentinel_value(rule)
            || tokens.is_sentinel_value(&rule["action"])
            || rule
                .as_object()
                .is_some_and(|map| map.keys().any(|k| tokens.contains_sentinel_str(k)))
        {
            return self.withhold();
        }
        let Some(action) = rule["action"].as_str() else {
            return;
        };
        if mode_owned && action == "*" {
            return;
        }
        let resource_field = rule.get("resource");
        if tokens.is_sentinel_value(&rule["effect"])
            || resource_field.is_some_and(|r| tokens.is_sentinel_value(r))
        {
            return self.withhold_action(action);
        }
        let Some(resource) = resource_field.map_or(Some("*"), serde_json::Value::as_str) else {
            return;
        };
        if let Some(effect) = rule["effect"].as_str() {
            self.record(action, resource, effect);
        }
    }

    fn collect_permissions(&mut self, config: &Object, tokens: &OpenCodeTokens, mode_owned: bool) {
        match config.get("permission") {
            Some(Json::Object(permission)) => self.collect_v1(permission, tokens, mode_owned),
            Some(value) if is_sentinel_json(tokens, value) => self.withhold(),
            // `"permission": "deny"` is the whole-scope shorthand for `{"*": "deny"}`.
            Some(Json::Other(serde_json::Value::String(effect))) => self.record("*", "*", effect),
            _ => {}
        }
        match config.get("permissions") {
            Some(value) if is_sentinel_json(tokens, value) => self.withhold(),
            Some(Json::Other(serde_json::Value::Array(permissions))) => {
                for rule in permissions {
                    self.collect_v2(rule, tokens, mode_owned);
                }
            }
            _ => {}
        }
    }

    /// Withholding can only make this scope more restrictive: keep denies, `reads_restricted`
    /// and `withheld_patterns`, while dropping earlier allows so the unreadable layer cannot
    /// be bypassed.
    fn withhold(&mut self) {
        self.tools.retain(|_, entries| {
            let keep = resources_have(entries, ResourceEffect::Deny);
            if keep {
                entries.retain(|(_, e)| *e == ResourceEffect::Deny);
                entries.push((None, ResourceEffect::Withheld));
            }
            keep
        });
        self.withheld = true;
    }

    fn is_withheld(&self, tool: &str) -> bool {
        self.withheld
            || self.tools.get(tool).is_some_and(|entries| {
                entries
                    .iter()
                    .any(|(_, e)| matches!(e, ResourceEffect::Ask | ResourceEffect::Withheld))
            })
    }

    fn explicit_decision(&self, tool: &str) -> Option<ToolGrant> {
        let exact = self.tools.get(tool).and_then(|entries| {
            if resources_have(entries, ResourceEffect::Deny) {
                return Some(ToolGrant::Deny);
            }
            let wildcard = entries
                .iter()
                .rfind(|(k, _)| k.as_deref() == Some("*"))
                .map(|(_, e)| *e);
            match wildcard {
                Some(ResourceEffect::Ask) if !resources_have(entries, ResourceEffect::Withheld) => {
                    Some(ToolGrant::Withhold)
                }
                Some(ResourceEffect::Allow)
                    if entries.iter().all(|(_, e)| *e == ResourceEffect::Allow) =>
                {
                    Some(ToolGrant::Allow)
                }
                _ => None,
            }
        });
        if let Some(decision @ (ToolGrant::Deny | ToolGrant::Withhold)) = exact {
            return Some(decision);
        }
        // The same name in other capitals: a deny or ask there withholds the grant.
        let variant_withholds = self.tools.iter().any(|(name, entries)| {
            name != tool
                && name.eq_ignore_ascii_case(tool)
                && entries.iter().any(|(_, e)| *e != ResourceEffect::Allow)
        });
        if variant_withholds {
            return Some(ToolGrant::Withhold);
        }
        let permission = format!("{TOOL_PERMISSION_PREFIX}{tool}");
        if self
            .withheld_patterns
            .iter()
            .any(|pattern| opencode_wildcard_matches(pattern, &permission))
        {
            return Some(ToolGrant::Withhold);
        }
        exact
    }

    fn decision(&self, tool: &str) -> Option<ToolGrant> {
        self.explicit_decision(tool)
            .or_else(|| self.is_withheld(tool).then_some(ToolGrant::Withhold))
    }
}

#[derive(Clone, Debug, Default)]
pub(in crate::skill_manager) struct OpenCodeToolRules {
    global: ExactToolRules,
    agents: BTreeMap<String, ExactToolRules>,
    config_withheld: bool,
    fold_agents: bool,
}

/// The built-in agents whose permissions PandaCode's selected mode rewrites.
const MODE_AGENTS: [&str; 2] = ["build", "plan"];

impl OpenCodeToolRules {
    fn agent_scope(&mut self, name: &str) -> &mut ExactToolRules {
        self.agents.entry(name.to_owned()).or_default()
    }

    /// `mode_applied`: this is the inline configuration after PandaCode wrote its selected mode
    /// into the top level and the `build`/`plan` agents (`apply_mode_permission`).
    fn collect_config(&mut self, config: &Object, tokens: &OpenCodeTokens, mode_applied: bool) {
        let mut withhold_all = config.0.iter().any(|(k, _)| tokens.contains_sentinel_str(k));
        self.global.collect_permissions(config, tokens, mode_applied);
        for key in ["mode", "agent", "agents"] {
            match config.get(key) {
                Some(value) if is_sentinel_json(tokens, value) => withhold_all = true,
                Some(Json::Object(agents)) => {
                    for (name, agent) in &agents.0 {
                        if tokens.contains_sentinel_str(name) {
                            withhold_all = true;
                            continue;
                        }
                        let mode_owned =
                            mode_applied && key != "mode" && MODE_AGENTS.contains(&name.as_str());
                        if is_sentinel_json(tokens, agent) {
                            self.agent_scope(name).withhold();
                        } else if let Json::Object(agent) = agent {
                            self.agent_scope(name)
                                .collect_permissions(agent, tokens, mode_owned);
                        }
                    }
                }
                _ => {}
            }
        }
        if withhold_all {
            self.withhold_config();
        }
    }

    pub(in crate::skill_manager) fn collect_markdown(
        &mut self,
        name: &str,
        rules: Option<Vec<(String, String, String)>>,
    ) {
        let scope = self.agent_scope(name);
        if let Some(rules) = rules {
            for (action, resource, effect) in rules {
                scope.record(&action, &resource, &effect);
            }
        } else {
            scope.withhold();
        }
    }

    pub(in crate::skill_manager) fn withhold_config(&mut self) {
        self.global.withhold();
        for agent in self.agents.values_mut() {
            agent.withhold();
        }
        self.config_withheld = true;
    }

    /// OpenCode evaluates all top-level rules across every layer (including `OPENCODE_PERMISSION`)
    /// before all per-agent rules. A read restriction requires an explicit explore deny after
    /// those rules. For ordinary tool rules, an explicit agent decision takes precedence; when
    /// there is none, a retained top-level deny still wins over withholding so Full access's
    /// wildcard allow never overrides it, and otherwise an unreadable config withholds grants.
    fn effect(&self, tool: &str, agent: Option<&str>) -> Option<&'static str> {
        let agent_rules = agent.and_then(|name| self.agents.get(name));
        let fold = agent.is_none() && self.fold_agents;
        if tool == crate::providers::EXPLORE_TOOL
            && (self.global.reads_restricted
                || agent_rules.is_some_and(|rules| rules.reads_restricted)
                || (fold && self.agents.values().any(|rules| rules.reads_restricted)))
        {
            return Some("deny");
        }
        let global_decision = self.global.decision(tool);
        let folded_deny = fold
            && self
                .agents
                .values()
                .any(|r| matches!(r.explicit_decision(tool), Some(ToolGrant::Deny)));
        let effective = match agent {
            None if folded_deny => Some(ToolGrant::Deny),
            None => global_decision,
            Some(_) => {
                let agent_explicit = agent_rules.and_then(|rules| rules.explicit_decision(tool));
                let agent_withheld =
                    self.config_withheld || agent_rules.is_some_and(|rules| rules.is_withheld(tool));
                match agent_explicit {
                    Some(decision) => Some(decision),
                    None if matches!(global_decision, Some(ToolGrant::Deny)) => Some(ToolGrant::Deny),
                    None if agent_withheld => Some(ToolGrant::Withhold),
                    None => global_decision,
                }
            }
        };
        match effective {
            None | Some(ToolGrant::Allow) => Some("allow"),
            Some(ToolGrant::Deny) => Some("deny"),
            Some(ToolGrant::Withhold) => None,
        }
    }
}

/// Read a bounded disk config once, keeping v1 rule order and agent-name validation.
pub(in crate::skill_manager) fn discover_opencode_config(
    text: &str,
    add: &mut impl FnMut(Option<&str>),
    tool_rules: &mut OpenCodeToolRules,
    has_v2_permissions: &mut bool,
    disk_v2_agents: &mut BTreeSet<String>,
) {
    let Some((config, tokens)) = parse_opencode_config(text) else {
        add(None);
        tool_rules.withhold_config();
        return;
    };
    let schema = OpenCodeSchema::detect(&config);
    *has_v2_permissions |= schema.use_v2_permissions
        || schema.use_v2_agents
        || config
            .get("permissions")
            .is_some_and(|v| is_sentinel_json(&tokens, v))
        || config
            .get("agents")
            .is_some_and(|v| is_sentinel_json(&tokens, v));
    if config.0.iter().any(|(k, _)| tokens.contains_sentinel_str(k)) {
        add(None);
    }
    tool_rules.collect_config(&config, &tokens, false);
    for key in ["agent", "agents", "mode"] {
        match config.get(key) {
            Some(Json::Object(agents)) => {
                for (name, agent) in &agents.0 {
                    let usable = !tokens.contains_sentinel_str(name);
                    add(usable.then_some(name.as_str()));
                    if key == "agents" && usable {
                        disk_v2_agents.insert(name.clone());
                    }
                    if let Json::Object(agent_obj) = agent {
                        *has_v2_permissions |= agent_obj.get("permissions").is_some_and(|v| {
                            matches!(v, Json::Other(serde_json::Value::Array(_)))
                                || is_sentinel_json(&tokens, v)
                        });
                    }
                }
            }
            Some(value) if is_sentinel_json(&tokens, value) => add(None),
            _ => {}
        }
    }
}

/// Two exact action spellings for each served tool. A whole-tool deny also follows the
/// mode's wildcard in each relevant layer, which would otherwise allow it in Full access.
fn served_tool_rules<'a>(
    served: &'a [&str],
    tool_rules: &'a OpenCodeToolRules,
    agent: Option<&'a str>,
) -> impl Iterator<Item = (String, &'static str)> + 'a {
    served
        .iter()
        .filter_map(move |name| {
            let effect = tool_rules.effect(name, agent)?;
            let name = format!("{TOOL_PERMISSION_PREFIX}{name}");
            let trailing = trailing_key(&name);
            Some([(name, effect), (trailing, effect)])
        })
        .flatten()
}

/// Appends exact bound-server grants to an OpenCode 2.x `permissions` array field, creating it
/// when absent so OpenCode 2.x (which ignores legacy `agent.<name>` when `agents.<name>` exists)
/// still carries the grants after any project-level agent wildcards.
fn grant_v2_permissions(target: &mut Object, rules: impl Iterator<Item = (String, &'static str)>) {
    let mut rules = rules.peekable();
    if rules.peek().is_none() {
        return;
    }
    if target.get("permissions").is_none() {
        target.put("permissions".into(), Json::Other(serde_json::json!([])));
    }
    if let Some(Json::Other(serde_json::Value::Array(permissions))) = target.get_mut("permissions")
    {
        permissions.extend(rules.map(|(action, effect)| permission_rule(&action, effect)));
    }
}

fn grant_v1_permissions(
    permission: &mut Object,
    rules: impl Iterator<Item = (String, &'static str)>,
) {
    for (action, effect) in rules {
        permission.put(action, Json::Other(serde_json::json!(effect)));
    }
}

fn parse_permission_env(permission: Option<&str>, create_if_missing: bool) -> Option<Object> {
    match permission {
        Some(text) => match serde_json::from_str::<Json>(text) {
            Ok(Json::Object(rules)) => Some(rules),
            Ok(Json::Other(serde_json::Value::String(action)))
                if PERMISSION_ACTIONS.contains(&action.as_str()) =>
            {
                let mut rules = Object::default();
                rules.put("*".into(), Json::Other(serde_json::Value::String(action)));
                Some(rules)
            }
            _ if create_if_missing => {
                eprintln!("Warning: OPENCODE_PERMISSION is not a permission object or action; launching OpenCode with bound tool grants only.");
                Some(Object::default())
            }
            _ => None,
        },
        None if create_if_missing => Some(Object::default()),
        None => None,
    }
}

pub(super) fn grant_permission_env(
    permission: Option<&str>,
    served: &[&str],
    tool_rules: &mut OpenCodeToolRules,
    create_if_missing: bool,
) -> Option<String> {
    let mut rules = parse_permission_env(permission, create_if_missing)?;
    tool_rules
        .global
        .collect_v1(&rules, &OpenCodeTokens::default(), false);
    grant_v1_permissions(&mut rules, served_tool_rules(served, tool_rules, None));
    Some(serde_json::to_string(&rules).expect("OpenCode permission"))
}

/// Exact bound-server grants for built-in agents; launches without tools stay untouched.
/// Unparseable inline text is preserved verbatim and withholds every grant (it may hold a deny,
/// as for an unreadable disk config). Unquoted `{env:...}` / `{file:...}` tokens are scrubbed to sentinels
/// during parsing and restored verbatim so grants still merge into `OPENCODE_CONFIG_CONTENT`.
#[cfg(test)]
pub(super) fn opencode_tool_grants(
    text: &str,
    permission: Option<&str>,
    served: &[&str],
) -> Option<(String, Option<String>)> {
    opencode_tool_grants_with(text, permission, served, &OpenCodeAgents::default())
}

/// Exact bound-server grants for built-ins plus every discovered agent in `agents`.
/// Unquoted `{env:...}` / `{file:...}` tokens are preserved byte-for-byte while merging grants
/// directly into `OPENCODE_CONFIG_CONTENT`; genuinely unparseable inline text is preserved
/// verbatim and withholds allow grants while still emitting any required denies via
/// `OPENCODE_PERMISSION`.
pub(crate) fn opencode_tool_grants_with(
    text: &str,
    permission: Option<&str>,
    served: &[&str],
    agents: &OpenCodeAgents,
) -> Option<(String, Option<String>)> {
    if served.is_empty() {
        return None;
    }
    let parsed = parse_opencode_config(text);
    let readable = parsed.is_some();
    let mut tool_rules = agents.tool_rules.clone();
    // A valid document with a sentinel in a permission/agent slot still has its literal rules
    // read (and those slots withheld), exactly like a disk config, before it is left opaque.
    // Every launch writes the selected mode into readable inline text before its grants
    // (`acp::configuration`), keeping the user's wildcard denies and asks before the mode's
    // `*` (`served_tool_withhold`); only text skill enforcement cannot rewrite keeps the
    // user's own top-level and `build`/`plan` wildcards, which then count as user rules.
    match &parsed {
        Some((config, tokens)) => {
            let mode_applied = !has_structural_sentinel(config, tokens, true);
            tool_rules.collect_config(config, tokens, mode_applied);
        }
        // Text that cannot be read may hold a deny or ask: withhold, as for a disk config.
        None => tool_rules.withhold_config(),
    }
    let inline =
        parsed.filter(|(config, tokens)| !has_structural_sentinel(config, tokens, false));
    tool_rules.fold_agents = inline.is_none();
    let has_deny = inline.is_none()
        && served_tool_rules(served, &tool_rules, None).any(|(_, effect)| effect == "deny");
    let create_permission = inline.is_none() && (readable || has_deny);
    let permission = grant_permission_env(permission, served, &mut tool_rules, create_permission);
    let Some((mut inline, tokens)) = inline else {
        return Some((text.to_owned(), permission));
    };
    let schema = OpenCodeSchema::detect(&inline);

    let use_v2_permissions = schema.use_v2_permissions || agents.has_v2_permissions;
    let use_v2_agents = schema.use_v2_agents || agents.has_v2_permissions;
    if use_v2_permissions {
        grant_v2_permissions(&mut inline, served_tool_rules(served, &tool_rules, None));
    }
    if !use_v2_permissions || schema.has_v1_permission {
        let mut rules = served_tool_rules(served, &tool_rules, None).peekable();
        if rules.peek().is_some() {
            grant_v1_permissions(inline.child("permission").object(true), rules);
        }
    }

    let target_agents: BTreeSet<&str> = super::opencode_agents::BUILTIN
        .into_iter()
        .chain(agents.names.iter().map(String::as_str))
        .collect();
    let v1_agent_names: BTreeSet<String> = match inline.get("agent") {
        Some(Json::Object(agents)) => agents.0.iter().map(|(k, _)| k.clone()).collect(),
        _ => BTreeSet::new(),
    };
    if use_v2_agents {
        let to_add: Vec<&str> = target_agents
            .iter()
            .copied()
            .filter(|name| !v1_agent_names.contains(*name) || agents.disk_v2_agents.contains(*name))
            .collect();
        if !to_add.is_empty() || inline.get("agents").is_some() {
            let v2_agents = inline.child("agents").object(false);
            for name in to_add {
                v2_agents.child(name);
            }
            for (name, agent) in &mut v2_agents.0 {
                if let Json::Object(agent) = agent {
                    grant_v2_permissions(agent, served_tool_rules(served, &tool_rules, Some(name)));
                }
            }
        }
    }
    if !use_v2_agents || schema.has_v1_agent {
        let agents = inline.child("agent").object(false);
        if !use_v2_agents {
            for name in &target_agents {
                agents.child(name);
            }
        }
        for (name, agent) in &mut agents.0 {
            let mut rules = served_tool_rules(served, &tool_rules, Some(name)).peekable();
            if rules.peek().is_some() {
                grant_v1_permissions(agent.object(false).child("permission").object(true), rules);
            }
        }
    }
    let serialized = serde_json::to_string(&inline).expect("OpenCode configuration");
    Some((restore_opencode_tokens(serialized, &tokens), permission))
}

#[cfg(test)]
#[path = "opencode_read_rule_tests.rs"]
mod read_rule_tests;

#[cfg(test)]
#[path = "opencode_tool_rules_tests.rs"]
mod withhold_tests;
