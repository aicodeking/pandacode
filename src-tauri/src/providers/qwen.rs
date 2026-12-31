//! Qwen Code (`qwen --acp`) over the shared ACP transport. Sign-in stays with
//! Qwen Code itself (its OAuth flow, or an OpenAI-compatible key it is
//! configured with); PandaCode passes no credentials on the command line.
use super::*;

pub(super) const SIGN_IN: &str = "Qwen Code is not signed in. Run `qwen` in a terminal and use /auth to sign in, then send again.";

/// Qwen's approval modes are plan/default/auto-edit/auto/yolo. `auto` is its
/// classifier-reviewed mode, which no PandaCode mode selects.
pub(super) fn mode_id(mode: &str) -> &'static str {
    match mode {
        "plan" => "plan",
        "auto" => "auto-edit",
        "full" => "yolo",
        _ => "default",
    }
}

pub(super) fn configure(command: &mut Command) {
    command.arg("--acp");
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
pub(super) async fn models(path: &Path) -> Result<Vec<ModelInfo>, String> {
    if let Some(models) = acp_catalog::get("qwen", path) { return Ok(models); }
    let _refresh = acp_catalog::refresh_lock("qwen", path).await;
    if let Some(models) = acp_catalog::get("qwen", path) { return Ok(models); }
    let discovery = acp_catalog::begin("qwen", path);
    let mut command = super::provider_command("qwen", path, true)?;
    command.arg("--acp");
    let (metadata, _) = acp::inspect(command, &std::env::temp_dir(), false).await?;
    acp_catalog::store(discovery, &metadata);
    Ok(acp::parse_models_for("qwen", &metadata))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Recorded from `qwen --acp` 0.29.0; session ID anonymized, command list dropped.
    fn initialize() -> Value {
        json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,
            "agentInfo":{"name":"qwen-code","title":"Qwen Code","version":"0.29.0"},
            "authMethods":[{"id":"openai","name":"Use OpenAI API key","description":"Requires setting the `OPENAI_API_KEY` environment variable","_meta":{"type":"terminal","args":["--auth-type=openai"]}}],
            "agentCapabilities":{"loadSession":true,"promptCapabilities":{"image":true,"audio":true,"embeddedContext":true},"sessionCapabilities":{"list":{},"resume":{}},"mcpCapabilities":{"sse":true,"http":true}}}})
    }

    /// With OpenAI-compatible auth Qwen reports no model list, only the
    /// session's current model; the catalog must still surface that model.
    fn session() -> Value {
        json!({"sessionId":"ses_qwen_test",
            "models":{"currentModelId":"qwen3.7-max(openai)","availableModels":[]},
            "modes":{"currentModeId":"auto","availableModes":[
                {"id":"plan","name":"Plan","description":"Analyze only, do not modify files or execute commands"},
                {"id":"default","name":"Default","description":"Require approval for file edits or shell commands"},
                {"id":"auto-edit","name":"Auto Edit","description":"Automatically approve file edits"},
                {"id":"auto","name":"Auto","description":"LLM classifier auto-approves safe actions, blocks risky ones"},
                {"id":"yolo","name":"YOLO","description":"Automatically approve all tools"}]},
            "configOptions":[
                {"id":"mode","name":"Mode","description":"Session permission mode","category":"mode","type":"select","currentValue":"auto","options":[
                    {"value":"plan","name":"Plan"},{"value":"default","name":"Default"},{"value":"auto-edit","name":"Auto Edit"},{"value":"auto","name":"Auto"},{"value":"yolo","name":"YOLO"}]},
                {"id":"model","name":"Model","description":"AI model to use","category":"model","type":"select","currentValue":"qwen3.7-max(openai)","options":[]},
                {"id":"reasoning_effort","name":"Reasoning effort","description":"Thinking and reasoning effort for qwen3.7-max","category":"thought_level","type":"select","currentValue":"default","options":[
                    {"value":"none","name":"Thinking off","description":"Disable thinking for this session"},
                    {"value":"default","name":"Thinking on","description":"Use the model or provider thinking default"}],
                 "_meta":{"qwenCode/reasoning":{"toggleOnly":true}}}]})
    }

    fn ready(mode: &str) -> (Protocol, Step) {
        let mut cfg = super::super::tests::config("qwen");
        cfg.mode = mode.into();
        let mut p = Protocol::new(cfg);
        let request = p.receive(initialize()).unwrap();
        assert_eq!(request.write[0]["method"], "session/new");
        let step = p.receive(json!({"jsonrpc":"2.0","id":2,"result":session()})).unwrap();
        (p, step)
    }

    #[test]
    fn recorded_modes_map_to_qwen_approval_modes_before_prompting() {
        for mode in ["ask", "auto", "plan", "full"] {
            let (mut p, step) = ready(mode);
            assert_eq!(step.write[0]["method"], "session/set_config_option");
            assert_eq!(step.write[0]["params"]["value"], mode_id(mode));
            let prompt = p.receive(json!({"jsonrpc":"2.0","id":4,"result":{}})).unwrap();
            assert_eq!(prompt.write[0]["method"], "session/prompt");
        }
    }

    #[test]
    fn recorded_empty_catalog_still_lists_the_current_model_and_its_effort_toggle() {
        let models = acp::parse_models_for("qwen", &session());
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "default");
        assert_eq!(models[1].id, "qwen3.7-max(openai)");
        let efforts: Vec<&str> = models[1].reasoning_efforts.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(efforts, ["none", "default"]);
        assert_eq!(models[1].default_reasoning_effort.as_deref(), Some("default"));
    }

    #[test]
    fn resume_cancel_and_authentication_use_qwens_protocol() {
        let mut cfg = super::super::tests::config("qwen");
        cfg.resume_id = Some("ses_qwen_test".into());
        let mut p = Protocol::new(cfg);
        let step = p.receive(initialize()).unwrap();
        assert_eq!(step.write[0]["method"], "session/resume");
        assert_eq!(step.write[0]["params"]["sessionId"], "ses_qwen_test");
        assert_eq!(p.cancel()["method"], "session/cancel");
        let error = p.receive(json!({"jsonrpc":"2.0","id":2,"error":{"code":-32000,"message":"Authentication required: Authentication failed"}})).err().unwrap();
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
    #[ignore = "needs the Qwen Code CLI signed in; metadata only, never sends a prompt"]
    async fn installed_qwen_lists_models() {
        widen_process_path();
        let path = executable("qwen").expect("Install Qwen Code first");
        let models = models(&path).await.unwrap();
        assert!(!models.is_empty(), "{models:?}");
    }
}
