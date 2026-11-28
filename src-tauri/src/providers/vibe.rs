//! Mistral Vibe's ACP approval policies. The provider is not registered yet.

pub(super) fn mode_id(mode: &str) -> Option<&'static str> {
    match mode {
        "ask" => Some("ask"),
        "auto" => Some("accept-edits"),
        "full" => Some("auto-approve"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_approval_modes_without_guessing_a_plan_policy() {
        assert_eq!(mode_id("ask"), Some("ask"));
        assert_eq!(mode_id("auto"), Some("accept-edits"));
        assert_eq!(mode_id("full"), Some("auto-approve"));
        assert_eq!(mode_id("plan"), None);
        assert_eq!(mode_id("unknown"), None);
    }
}
