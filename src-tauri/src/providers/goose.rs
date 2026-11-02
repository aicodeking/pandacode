//! Goose (`goose acp`) over the shared ACP transport. Provider choice, keys
//! and extensions stay in Goose's own configuration (`goose configure`).
use super::*;

pub(super) const SIGN_IN: &str = "Goose is not configured with a model provider. Run `goose configure` in a terminal, then send again.";

/// Goose defaults to `auto` (approves every tool call), so the mode is always
/// set explicitly. `chat` disables all tools and `smart_approve` delegates
/// approvals to Goose's own heuristics; no PandaCode mode selects either.
/// Plan uses `approve` and declines state-changing requests on this side.
pub(super) fn mode_id(mode: &str) -> &'static str {
    if mode == "full" { "auto" } else { "approve" }
}

pub(super) fn configure(command: &mut Command) {
    command.arg("acp");
}

/// Plan mode allows read-only requests and declines the rest; every other mode
/// leaves the request to the user's prompt or the harness's own mode.
pub(super) fn permission(mode: &str, kind: &str) -> Option<&'static str> {
    if mode != "plan" {
        return None;
    }
    Some(if matches!(kind, "read" | "search" | "fetch" | "think") { "allow_once" } else { "reject_once" })
}

/// The catalog is session metadata only: never send a prompt during discovery.
/// Session creation loads the user's configured extensions and can take a
/// while; the shared discovery timeout applies.
pub(super) async fn models(path: &Path) -> Result<Vec<ModelInfo>, String> {
    if let Some(models) = acp_catalog::get("goose", path) { return Ok(models); }
    let _refresh = acp_catalog::refresh_lock("goose", path).await;
    if let Some(models) = acp_catalog::get("goose", path) { return Ok(models); }
    let discovery = acp_catalog::begin("goose", path);
    let mut command = super::provider_command("goose", path, true)?;
    command.arg("acp");
    let (metadata, _) = acp::inspect(command, &std::env::temp_dir(), false).await?;
    acp_catalog::store(discovery, &metadata);
    Ok(acp::parse_models_for("goose", &metadata))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Recorded from `goose acp` 1.38.0; catalogs shortened, session ID anonymized.
    fn initialize() -> Value {
        json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,
            "agentCapabilities":{"loadSession":true,"promptCapabilities":{"image":true,"audio":false,"embeddedContext":true},"mcpCapabilities":{"http":true,"sse":false},"sessionCapabilities":{"list":{},"close":{}},"auth":{}},
            "authMethods":[{"id":"goose-provider","name":"Configure Provider","description":"Run `goose configure` to set up your AI provider and API key"}]}})
    }

    fn session() -> Value {
        json!({"sessionId":"ses_goose_test",
            "modes":{"currentModeId":"auto","availableModes":[
                {"id":"auto","name":"auto","description":"Automatically approve tool calls"},
                {"id":"approve","name":"approve","description":"Ask before every tool call"},
                {"id":"smart_approve","name":"smart_approve","description":"Ask only for sensitive tool calls"},
                {"id":"chat","name":"chat","description":"Chat only, no tool calls"}]},
            "models":{"currentModelId":"anthropic/claude-sonnet-4","availableModels":[
                {"modelId":"anthropic/claude-sonnet-4.5","name":"Claude Sonnet 4.5 (latest)"},
                {"modelId":"anthropic/claude-sonnet-4","name":"Claude Sonnet 4"},
                {"modelId":"google/gemini-2.5-pro","name":"Gemini 2.5 Pro"}]},
            "configOptions":[
                {"id":"provider","name":"Provider","type":"select","currentValue":"openrouter","options":[
                    {"value":"anthropic","name":"Anthropic"},{"value":"openrouter","name":"OpenRouter"}]},
                {"id":"mode","name":"Mode","category":"mode","type":"select","currentValue":"auto","options":[
                    {"value":"auto","name":"auto"},{"value":"approve","name":"approve"},{"value":"smart_approve","name":"smart_approve"},{"value":"chat","name":"chat"}]},
                {"id":"model","name":"Model","category":"model","type":"select","currentValue":"anthropic/claude-sonnet-4","options":[
                    {"value":"anthropic/claude-sonnet-4.5","name":"Claude Sonnet 4.5 (latest)"},
                    {"value":"anthropic/claude-sonnet-4","name":"Claude Sonnet 4"},
                    {"value":"google/gemini-2.5-pro","name":"Gemini 2.5 Pro"}]},
                {"id":"thinking_effort","name":"Thinking effort","category":"thought_level","type":"select","currentValue":"off","options":[
                    {"value":"off","name":"Off"},{"value":"low","name":"Low"},{"value":"medium","name":"Medium"},{"value":"high","name":"High"},{"value":"max","name":"Max"}]}]})
    }

    fn ready(mode: &str) -> (Protocol, Step) {
        let mut cfg = super::super::tests::config("goose");
        cfg.mode = mode.into();
        let mut p = Protocol::new(cfg);
        let request = p.receive(initialize()).unwrap();
        assert_eq!(request.write[0]["method"], "session/new");
        let step = p.receive(json!({"jsonrpc":"2.0","id":2,"result":session()})).unwrap();
        (p, step)
    }

    #[test]
    fn recorded_modes_are_set_explicitly_before_prompting() {
        for mode in ["ask", "auto", "plan", "full"] {
            let (mut p, step) = ready(mode);
            assert_eq!(step.write[0]["method"], "session/set_config_option", "{mode}");
            assert_eq!(step.write[0]["params"]["value"], mode_id(mode), "{mode}");
            assert!(!matches!(mode_id(mode), "smart_approve" | "chat"));
            let prompt = p.receive(json!({"jsonrpc":"2.0","id":4,"result":{}})).unwrap();
            assert_eq!(prompt.write[0]["method"], "session/prompt");
        }
    }

    #[test]
    fn recorded_models_scope_efforts_to_the_current_model_only() {
        let models = acp::parse_models_for("goose", &session());
        let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["default", "anthropic/claude-sonnet-4.5", "anthropic/claude-sonnet-4", "google/gemini-2.5-pro"]);
        let current = models.iter().find(|m| m.id == "anthropic/claude-sonnet-4").unwrap();
        let efforts: Vec<&str> = current.reasoning_efforts.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(efforts, ["off", "low", "medium", "high", "max"]);
        assert_eq!(current.default_reasoning_effort.as_deref(), Some("off"));
    }

    #[test]
    fn resume_cancel_and_authentication_use_gooses_protocol() {
        let mut cfg = super::super::tests::config("goose");
        cfg.resume_id = Some("ses_goose_test".into());
        let mut p = Protocol::new(cfg);
        let step = p.receive(initialize()).unwrap();
        assert_eq!(step.write[0]["method"], "session/load");
        assert_eq!(step.write[0]["params"]["sessionId"], "ses_goose_test");
        assert_eq!(p.cancel()["method"], "session/cancel");
        let error = p.receive(json!({"jsonrpc":"2.0","id":2,"error":{"code":-32000,"message":"Authentication required"}})).err().unwrap();
        assert_eq!(error, SIGN_IN);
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
    #[ignore = "needs the goose CLI configured; metadata only, never sends a prompt"]
    async fn installed_goose_lists_models() {
        widen_process_path();
        let path = executable("goose").expect("Install Goose first");
        let models = models(&path).await.unwrap();
        assert!(models.len() > 1, "{models:?}");
    }
}
