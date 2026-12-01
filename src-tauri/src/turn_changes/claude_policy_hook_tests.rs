use super::settings_restrict_reads;
use serde_json::json;

fn hook(matcher: serde_json::Value) -> serde_json::Value {
    json!({"hooks":{"PreToolUse":[{"matcher":matcher,"hooks":[{"type":"command","command":"guard"}]}]}})
}

#[test]
fn pre_tool_use_hooks_matching_reads_withhold_explore() {
    for matcher in ["Read", "Grep", "Glob", "Read|Grep|Glob", "Edit|Read", "Gr.*", "^Gl", "*", "", ".*"] {
        assert!(settings_restrict_reads(&hook(json!(matcher))), "{matcher:?}");
    }
    let no_matcher = json!({"hooks":{"PreToolUse":[{"hooks":[{"type":"command","command":"guard"}]}]}});
    assert!(settings_restrict_reads(&no_matcher), "missing matcher");
    assert!(settings_restrict_reads(&hook(json!(null))), "null matcher");
}

#[test]
fn invalid_or_malformed_hooks_fail_closed() {
    for matcher in ["Read(", "(?=Bash)", "["] {
        assert!(settings_restrict_reads(&hook(json!(matcher))), "{matcher:?}");
    }
    assert!(settings_restrict_reads(&hook(json!(7))), "non-string matcher");
    for hooks in [json!("x"), json!({"PreToolUse":{}}), json!({"PreToolUse":["x"]})] {
        assert!(settings_restrict_reads(&json!({"hooks":hooks})), "{hooks}");
    }
}

#[test]
fn unrelated_hooks_leave_explore_available() {
    for matcher in ["Bash", "Edit|Write", "WebFetch", "mcp__other__.*", "^Bash$"] {
        assert!(!settings_restrict_reads(&hook(json!(matcher))), "{matcher:?}");
    }
    let post = json!({"hooks":{"PostToolUse":[{"matcher":"Read","hooks":[]}],"PreToolUse":[]}});
    assert!(!settings_restrict_reads(&post), "PostToolUse and empty PreToolUse");
    assert!(!settings_restrict_reads(&json!({"hooks":{}})), "no PreToolUse");
}
