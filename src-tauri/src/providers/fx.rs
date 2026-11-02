//! fx (`fx acp`, Vercel Labs) over the shared ACP transport. fx is a 0.0.x
//! experimental CLI; this stays a thin adapter over its ACP server. Sign-in
//! stays with fx itself (`fx login`, a Codex or Grok subscription, or
//! `AI_GATEWAY_API_KEY` in the environment).
use super::*;

pub(super) const SIGN_IN: &str = "fx needs access to Vercel AI Gateway. Run `fx login` in a terminal to sign in, use `fx login vercel --api-key`, or set AI_GATEWAY_API_KEY, then send again.";

/// fx's modes are auto (its own safety review), ask and full-access. `auto`
/// is never selected for a PandaCode mode; Plan uses `ask` and declines
/// state-changing permission requests on PandaCode's side.
pub(super) fn mode_id(mode: &str) -> &'static str {
    if mode == "full" { "full-access" } else { "ask" }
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
/// Signed out, fx refuses `initialize` itself, so discovery fails fast with
/// fx's own sign-in guidance instead of hanging.
pub(super) async fn models(path: &Path) -> Result<Vec<ModelInfo>, String> {
    if let Some(models) = acp_catalog::get("fx", path) { return Ok(models); }
    let _refresh = acp_catalog::refresh_lock("fx", path).await;
    if let Some(models) = acp_catalog::get("fx", path) { return Ok(models); }
    let discovery = acp_catalog::begin("fx", path);
    let mut command = super::provider_command("fx", path, true)?;
    command.arg("acp");
    let (metadata, _) = acp::inspect(command, &std::env::temp_dir(), false).await?;
    acp_catalog::store(discovery, &metadata);
    Ok(acp::parse_models_for("fx", &metadata))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Recorded from `fx acp` 0.0.18 with a gateway key present; the model
    /// catalog is shortened from 267 entries and the session ID anonymized.
    fn initialize() -> Value {
        json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,
            "agentCapabilities":{"loadSession":true,"promptCapabilities":{"image":true,"audio":false,"embeddedContext":true},"mcpCapabilities":{"http":true,"sse":false,"acp":false},"sessionCapabilities":{"list":{},"resume":{},"close":{},"systemPrompt":{}},"_meta":{"fx":{"steering":true}}},
            "agentInfo":{"name":"fx","title":"fx","version":"0.0.18"},"authMethods":[]}})
    }

    fn session() -> Value {
        json!({"sessionId":"ses_fx_test","configOptions":[
            {"id":"provider","name":"Provider","category":"model","type":"select","currentValue":"gateway","options":[
                {"value":"gateway","name":"Vercel AI Gateway"},{"value":"codex","name":"Codex subscription"},{"value":"grok","name":"Grok subscription"}]},
            {"id":"model","name":"Model","category":"model","type":"select","currentValue":"spacexai/grok-4.7","options":[
                {"value":"anthropic/claude-sonnet-5.5","name":"anthropic/claude-sonnet-5.5"},
                {"value":"openai/gpt-6.2-astra","name":"openai/gpt-6.2-astra"},
                {"value":"spacexai/grok-4.7","name":"spacexai/grok-4.7"}]},
            {"id":"mode","name":"Mode","category":"mode","type":"select","currentValue":"full-access","options":[
                {"value":"auto","name":"Auto"},{"value":"ask","name":"Ask"},{"value":"full-access","name":"Full access"}]},
            {"id":"effort","name":"Effort","category":"thought_level","type":"select","currentValue":"auto","options":[
                {"value":"auto","name":"Auto"},{"value":"low","name":"Low"},{"value":"medium","name":"Medium"},{"value":"high","name":"High"},{"value":"xhigh","name":"Xhigh"}]}],
            "modes":{"currentModeId":"full-access","availableModes":[
                {"id":"auto","name":"Auto","description":"Check actions with an automatic safety review instead of asking"},
                {"id":"ask","name":"Ask","description":"Request permission before making any changes"},
                {"id":"full-access","name":"Full access","description":"Run every action without fx permission checks"}]}})
    }

    fn ready(mode: &str) -> (Protocol, Step) {
        let mut cfg = super::super::tests::config("fx");
        cfg.mode = mode.into();
        let mut p = Protocol::new(cfg);
        let request = p.receive(initialize()).unwrap();
        assert_eq!(request.write[0]["method"], "session/new");
        let step = p.receive(json!({"jsonrpc":"2.0","id":2,"result":session()})).unwrap();
        (p, step)
    }

    #[test]
    fn recorded_modes_never_select_fx_auto() {
        for mode in ["ask", "auto", "plan", "full"] {
            let (mut p, step) = ready(mode);
            assert_eq!(step.write[0]["method"], "session/set_config_option");
            assert_eq!(step.write[0]["params"]["value"], mode_id(mode));
            assert_ne!(mode_id(mode), "auto");
            let prompt = p.receive(json!({"jsonrpc":"2.0","id":4,"result":{}})).unwrap();
            assert_eq!(prompt.write[0]["method"], "session/prompt");
        }
    }

    // The session and update envelopes match the fx ACP recording above.
    fn message_chunk(id: &str, text: &str) -> Value {
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"ses_fx_test","update":{
            "sessionUpdate":"agent_message_chunk","messageId":id,"content":{"type":"text","text":text}
        }}})
    }

    #[test]
    fn fx_console_updates_do_not_become_assistant_text() {
        let (mut protocol, _) = ready("ask");
        protocol.receive(json!({"jsonrpc":"2.0","id":4,"result":{}})).unwrap();
        let id = "long-diagnostic-id".repeat(24);
        for (id, text) in [
            (id.as_str(), "[context] Loading project"),
            (id.as_str(), "\nDiagnostic continuation"),
            ("warning", "skill discovery warning: directory unavailable"),
        ] {
            assert!(protocol.receive(message_chunk(id, text)).unwrap().events.is_empty());
        }
        let answer = "HTTP error handling is documented in the guide.";
        let step = protocol.receive(message_chunk("answer", answer)).unwrap();
        assert!(step.events.iter().any(|event| event.text == answer));
        let end = protocol.receive(json!({"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}})).unwrap();
        assert!(end.done && end.failure.is_none() && end.events.is_empty());
    }

    #[test]
    fn fx_prompt_failures_survive_console_filtering() {
        let (mut protocol, _) = ready("ask");
        protocol.receive(json!({"jsonrpc":"2.0","id":4,"result":{}})).unwrap();
        assert!(protocol.receive(message_chunk("diagnostic", "[context] Loading project")).unwrap().events.is_empty());
        let end = protocol.receive(json!({"jsonrpc":"2.0","id":3,"result":{"stopReason":"refusal"}})).unwrap();
        assert!(end.events.iter().any(|event| event.kind == "note" && event.text.contains("refused")));

        for stop_reason in ["end_turn", "cancelled"] {
            let (mut protocol, _) = ready("ask");
            protocol.receive(json!({"jsonrpc":"2.0","id":4,"result":{}})).unwrap();
            let diagnostic = protocol.receive(message_chunk("failure", "HTTP error: 401")).unwrap();
            assert!(diagnostic.events.is_empty());
            let end = protocol.receive(json!({"jsonrpc":"2.0","id":3,"result":{"stopReason":stop_reason}})).unwrap();
            assert!(end.failure.as_deref().is_some_and(|error| error.contains("HTTP error")));
        }

        let (mut protocol, _) = ready("ask");
        protocol.receive(json!({"jsonrpc":"2.0","id":4,"result":{}})).unwrap();
        let error = protocol.receive(json!({"jsonrpc":"2.0","id":3,"error":{"code":-32603,"message":"Gateway unavailable"}})).err().unwrap();
        assert!(error.contains("Gateway unavailable"), "{error}");
    }

    #[test]
    fn recorded_models_come_from_the_model_option_not_the_provider_option() {
        let models = acp::parse_models_for("fx", &session());
        let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["default", "anthropic/claude-sonnet-5.5", "openai/gpt-6.2-astra", "spacexai/grok-4.7"]);
        let current = models.iter().find(|m| m.id == "spacexai/grok-4.7").unwrap();
        let efforts: Vec<&str> = current.reasoning_efforts.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(efforts, ["auto", "low", "medium", "high", "xhigh"]);
        assert_eq!(current.default_reasoning_effort.as_deref(), Some("auto"));
    }

    #[test]
    fn unsigned_initialize_error_becomes_sign_in_guidance() {
        let mut p = Protocol::new(super::super::tests::config("fx"));
        let error = p.receive(json!({"jsonrpc":"2.0","id":1,"error":{"code":-32600,"message":"fx needs access to Vercel AI Gateway. Run fx login to sign in, fx login vercel --api-key to use an API key, or set AI_GATEWAY_API_KEY."}})).err().unwrap();
        assert_eq!(error, SIGN_IN);
    }

    #[test]
    fn resume_and_cancel_use_fx_protocol() {
        let mut cfg = super::super::tests::config("fx");
        cfg.resume_id = Some("ses_fx_test".into());
        let mut p = Protocol::new(cfg);
        let step = p.receive(initialize()).unwrap();
        assert_eq!(step.write[0]["method"], "session/resume");
        assert_eq!(step.write[0]["params"]["sessionId"], "ses_fx_test");
        assert_eq!(p.cancel()["method"], "session/cancel");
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
    #[ignore = "needs the fx CLI signed in; metadata only, never sends a prompt"]
    async fn installed_fx_lists_models() {
        widen_process_path();
        let path = executable("fx").expect("Install fx first");
        let models = models(&path).await.unwrap();
        assert!(models.len() > 1, "{models:?}");
    }
}
