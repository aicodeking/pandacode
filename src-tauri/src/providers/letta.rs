//! Letta Code through the official adapter (`letta-acp`, the
//! `@letta-ai/letta-acp` npm package) over the shared ACP transport. The
//! `letta` CLI has no ACP mode of its own. Agent state and memory live in
//! Letta's backend (local by default), outside the project folder.
use super::*;

pub(super) const SIGN_IN: &str = "Letta Code is not signed in. Run `letta` in a terminal and use /login, then send again.";

/// The adapter's permission modes; it has no read-only mode, so Plan uses
/// `standard` and declines state-changing requests on PandaCode's side.
pub(super) fn mode_id(mode: &str) -> &'static str {
    match mode {
        "auto" => "acceptEdits",
        "full" => "unrestricted",
        _ => "standard",
    }
}

pub(super) fn configure(command: &mut Command) {
    // The adapter takes no subcommand: stdio ACP is its only mode. Backend
    // and agent pinning ride the provider environment (`LETTA_ACP_BACKEND`,
    // `LETTA_AGENT_ID`, `LETTA_API_KEY`) applied at spawn.
    let _ = command;
}

/// Plan mode allows read-only requests and declines the rest; every other mode
/// leaves the request to the user's prompt or the harness's own mode.
pub(super) fn permission(mode: &str, kind: &str) -> Option<&'static str> {
    if mode != "plan" {
        return None;
    }
    Some(if matches!(kind, "read" | "search" | "fetch" | "think") { "allow_once" } else { "reject_once" })
}

/// The catalog is session metadata only: never send a prompt during
/// discovery. Without a pinned `LETTA_AGENT_ID` session, the adapter creates
/// a fresh agent for a discovery session too; the catalog cache keeps that
/// rare, and pinning the agent avoids it entirely.
pub(super) async fn models(path: &Path) -> Result<Vec<ModelInfo>, String> {
    if let Some(models) = acp_catalog::get("letta", path) { return Ok(models); }
    let _refresh = acp_catalog::refresh_lock("letta", path).await;
    if let Some(models) = acp_catalog::get("letta", path) { return Ok(models); }
    let discovery = acp_catalog::begin("letta", path);
    let command = super::provider_command("letta", path, true)?;
    let (metadata, _) = acp::inspect(command, &std::env::temp_dir(), false).await?;
    acp_catalog::store(discovery, &metadata);
    Ok(acp::parse_models_for("letta", &metadata))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Recorded from `letta-acp` 0.1.11 (local backend); the model catalog is
    /// shortened from 237 entries and the conversation ID anonymized.
    fn initialize() -> Value {
        json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,
            "agentCapabilities":{"loadSession":true,"sessionCapabilities":{"list":{}},"mcpCapabilities":{"http":true,"sse":true},"promptCapabilities":{"image":true,"embeddedContext":true}},
            "authMethods":[]}})
    }

    fn session() -> Value {
        json!({"sessionId":"local-conv-test",
            "modes":{"currentModeId":"standard","availableModes":[
                {"id":"standard","name":"Ask before edits","description":"Allow workspace reads; ask before edits, shell commands, and outside-workspace reads"},
                {"id":"acceptEdits","name":"Accept edits","description":"Allow workspace reads and file edits; ask before shell commands and outside-workspace reads"},
                {"id":"unrestricted","name":"Bypass permissions","description":"Auto-allow all tool calls without asking"}]},
            "configOptions":[
                {"id":"permissions","name":"Permissions","description":"Approval behavior for tool calls","category":"mode","type":"select","currentValue":"standard","options":[
                    {"value":"standard","name":"Ask before edits"},{"value":"acceptEdits","name":"Accept edits"},{"value":"unrestricted","name":"Bypass permissions"}]},
                {"id":"model","name":"Model","description":"Model used for this Letta session","category":"model","type":"select","currentValue":"auto","options":[
                    {"value":"auto","name":"auto"},{"value":"auto-fast","name":"auto-fast"},{"value":"glm","name":"glm"}]}]})
    }

    fn ready(mode: &str) -> (Protocol, Step) {
        let mut cfg = super::super::tests::config("letta");
        cfg.mode = mode.into();
        let mut p = Protocol::new(cfg);
        let request = p.receive(initialize()).unwrap();
        assert_eq!(request.write[0]["method"], "session/new");
        let step = p.receive(json!({"jsonrpc":"2.0","id":2,"result":session()})).unwrap();
        (p, step)
    }

    #[test]
    fn recorded_modes_map_to_letta_permission_modes_before_prompting() {
        for mode in ["ask", "auto", "plan", "full"] {
            let (mut p, step) = ready(mode);
            // Like the other ACP providers, the mode is written even when the
            // session already starts in `standard`.
            assert_eq!(step.write[0]["method"], "session/set_config_option", "{mode}");
            assert_eq!(step.write[0]["params"]["value"], mode_id(mode), "{mode}");
            let prompt = p.receive(json!({"jsonrpc":"2.0","id":4,"result":{}})).unwrap();
            assert_eq!(prompt.write[0]["method"], "session/prompt");
        }
    }

    #[test]
    fn recorded_models_come_from_the_model_option_with_no_efforts() {
        let models = acp::parse_models_for("letta", &session());
        let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["default", "auto", "auto-fast", "glm"]);
        assert!(models.iter().all(|m| m.reasoning_efforts.is_empty()));
    }

    #[test]
    fn resume_cancel_and_authentication_use_lettas_protocol() {
        let mut cfg = super::super::tests::config("letta");
        cfg.resume_id = Some("local-conv-test".into());
        let mut p = Protocol::new(cfg);
        let step = p.receive(initialize()).unwrap();
        assert_eq!(step.write[0]["method"], "session/load");
        assert_eq!(step.write[0]["params"]["sessionId"], "local-conv-test");
        assert_eq!(p.cancel()["method"], "session/cancel");
        let error = p.receive(json!({"jsonrpc":"2.0","id":2,"error":{"code":-32000,"message":"Authentication required"}})).err().unwrap();
        assert_eq!(error, SIGN_IN);
    }

    #[test]
    fn launch_uses_the_adapter_binary_not_the_letta_cli() {
        assert_eq!(super::super::executable_name("letta"), "letta-acp");
    }

    #[test]
    fn only_plan_mode_answers_permission_requests() {
        for mode in ["ask", "auto", "full"] {
            for kind in ["read", "search", "fetch", "think", "edit", "execute"] {
                assert_eq!(permission(mode, kind), None, "{mode} {kind}");
            }
        }
        for kind in ["read", "search", "fetch", "think"] {
            assert_eq!(permission("plan", kind), Some("allow_once"), "{kind}");
        }
        assert_eq!(permission("plan", "edit"), Some("reject_once"));
        assert_eq!(permission("plan", "execute"), Some("reject_once"));
    }

    #[tokio::test]
    #[ignore = "needs letta-acp installed; metadata only, never sends a prompt"]
    async fn installed_letta_lists_models() {
        widen_process_path();
        let path = executable("letta").expect("Install @letta-ai/letta-acp first");
        let models = models(&path).await.unwrap();
        assert!(models.len() > 1, "{models:?}");
    }
}
