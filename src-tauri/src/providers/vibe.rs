//! Mistral Vibe's ACP integration.

use super::{acp, acp_catalog, ModelInfo};
use crate::slash_commands::claude::Pipe;
use serde_json::{json, Value};
use std::{path::Path, time::Duration};

const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(60);
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_PROBED_MODELS: usize = 128;

pub(super) fn configure(command: &mut tokio::process::Command) {
    command.env("VIBE_ENABLE_TELEMETRY", "false");
}

pub(super) fn configure_std(command: &mut std::process::Command) {
    command.env("VIBE_ENABLE_TELEMETRY", "false");
}

pub(super) fn mode_id(mode: &str) -> Option<&'static str> {
    match mode {
        "ask" => Some("ask"),
        "auto" => Some("accept-edits"),
        "full" => Some("auto-approve"),
        _ => None,
    }
}

pub(super) fn supports_unadvertised_http_mcp(provider: &str, result: &Value) -> bool {
    provider == "vibe"
        && result["agentInfo"]["name"] == "@mistralai/mistral-vibe"
        && result["agentCapabilities"].get("mcpCapabilities").is_none()
}

pub(super) async fn models(path: &Path) -> Result<Vec<ModelInfo>, String> {
    if let Some(models) = acp_catalog::get("vibe", path) {
        return Ok(models);
    }
    let _refresh = acp_catalog::refresh_lock("vibe", path).await;
    if let Some(models) = acp_catalog::get("vibe", path) {
        return Ok(models);
    }
    let discovery = acp_catalog::begin("vibe", path);
    let command = super::provider_command("vibe", path, true)?;
    let cwd = std::env::temp_dir();
    let mut pipe = Pipe::spawn(command, &cwd, DISCOVERY_TIMEOUT)
        .map_err(|_| "Could not start Mistral Vibe model discovery.".to_owned())?;
    let result = discover(&mut pipe, &cwd).await;
    pipe.finish().await;
    let models = result.map_err(|error| super::diagnostics::failure(&error, pipe.diagnostic()))?;
    acp_catalog::store_models(discovery, models.clone());
    Ok(models)
}

async fn request(pipe: &mut Pipe, id: u64, method: &str, params: Value) -> Result<Value, String> {
    let transport = "Mistral Vibe model discovery ended or timed out.";
    pipe.send(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
        .await.map_err(|_| transport.to_owned())?;
    loop {
        let frame = pipe.read().await.map_err(|_| transport.to_owned())?;
        if frame.get("method").is_some() && frame.get("id").is_some() {
            pipe.send(&json!({"jsonrpc":"2.0","id":frame["id"],"error":{"code":-32601,"message":"Model discovery does not execute requests"}}))
                .await.map_err(|_| transport.to_owned())?;
        } else if frame["id"] == id {
            if frame.get("error").is_some() {
                return Err(acp::rpc_error(&frame, method));
            }
            return frame.get("result").cloned().ok_or_else(|| format!("Mistral Vibe returned no result for {method}."));
        }
    }
}

async fn discover(pipe: &mut Pipe, cwd: &Path) -> Result<Vec<ModelInfo>, String> {
    let initialized = request(pipe, 1, "initialize", json!({
        "protocolVersion":1,"clientCapabilities":{},"clientInfo":{"name":"pandacode","version":"0.1.0"}
    })).await?;
    if initialized["protocolVersion"] != 1 {
        return Err("Mistral Vibe does not support ACP protocol v1.".into());
    }
    let session = request(pipe, 2, "session/new", json!({
        "cwd":super::launch::external_path(cwd),"mcpServers":[]
    })).await?;
    let session_id = session["sessionId"].as_str().filter(|id| !id.is_empty() && id.len() <= 256)
        .ok_or("Mistral Vibe did not return a valid discovery session ID.")?;
    let result = discover_models(pipe, session_id, &session).await;
    pipe.set_deadline_after(CLEANUP_TIMEOUT);
    let cleanup = request(pipe, 3, "_session/delete", json!({"sessionId":session_id})).await;
    match (result, cleanup) {
        (Ok(models), Ok(_)) => Ok(models),
        (Err(error), Ok(_)) => Err(error),
        (Ok(_), Err(error)) => Err(format!("Mistral Vibe could not delete its temporary discovery session: {error}")),
        (Err(error), Err(cleanup)) => Err(format!("{error} Mistral Vibe could not delete its temporary discovery session: {cleanup}")),
    }
}

async fn discover_models(pipe: &mut Pipe, session_id: &str, session: &Value) -> Result<Vec<ModelInfo>, String> {
    let option = acp::options(session, "model").ok_or("Mistral Vibe did not advertise its model choices.")?;
    let current = super::field(option, "currentValue");
    let mut models = acp::parse_models_for("vibe", session);
    if models.len().saturating_sub(1) > MAX_PROBED_MODELS {
        return Err(format!("Mistral Vibe advertised more than {MAX_PROBED_MODELS} models; refresh after reducing its model list."));
    }
    for (index, model) in models.iter_mut().enumerate().skip(1) {
        if model.id == current {
            continue;
        }
        let id = model.id.clone();
        let metadata = request(pipe, 10 + index as u64, "session/set_config_option", json!({
            "sessionId":session_id,"configId":option["id"],"value":id
        })).await?;
        merge_model_effort(model, &metadata)?;
    }
    Ok(models)
}

fn merge_model_effort(model: &mut ModelInfo, metadata: &Value) -> Result<(), String> {
    let current = acp::options(metadata, "model").map(|option| super::field(option, "currentValue"));
    if current != Some(model.id.as_str()) {
        return Err(format!("Mistral Vibe did not confirm the selected model \"{}\" during discovery.", model.id));
    }
    let selected = acp::parse_models_for("vibe", metadata).into_iter()
        .find(|selected| selected.id == model.id)
        .ok_or_else(|| format!("Mistral Vibe did not advertise model \"{}\" after selecting it.", model.id))?;
    model.reasoning_efforts = selected.reasoning_efforts;
    model.default_reasoning_effort = selected.default_reasoning_effort;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn maps_approval_modes_without_guessing_a_plan_policy() {
        assert_eq!(mode_id("ask"), Some("ask"));
        assert_eq!(mode_id("auto"), Some("accept-edits"));
        assert_eq!(mode_id("full"), Some("auto-approve"));
        assert_eq!(mode_id("plan"), None);
        assert_eq!(mode_id("unknown"), None);
    }

    #[test]
    fn missing_http_mcp_advertisement_is_only_recovered_for_official_vibe() {
        let result = json!({
            "agentCapabilities": {},
            "agentInfo": {"name": "@mistralai/mistral-vibe", "version": "3.1.5"}
        });
        assert!(supports_unadvertised_http_mcp("vibe", &result));
        assert!(!supports_unadvertised_http_mcp("antigravity", &result));

        let mut other = result.clone();
        other["agentInfo"]["name"] = json!("another-vibe");
        assert!(!supports_unadvertised_http_mcp("vibe", &other));

        let mut explicit = result;
        explicit["agentCapabilities"]["mcpCapabilities"] = json!({"http": false});
        assert!(!supports_unadvertised_http_mcp("vibe", &explicit));
    }

    #[test]
    fn telemetry_cannot_be_reenabled_by_an_environment_override() {
        let mut command = tokio::process::Command::new("vibe-acp");
        command.env("VIBE_ENABLE_TELEMETRY", "true");
        configure(&mut command);
        assert!(command.as_std().get_envs().any(|(key, value)| {
            key == "VIBE_ENABLE_TELEMETRY" && value.is_some_and(|value| value == "false")
        }));
    }

    #[test]
    fn telemetry_is_disabled_for_standard_processes_too() {
        let mut command = std::process::Command::new("vibe-acp");
        command.env("VIBE_ENABLE_TELEMETRY", "true");
        configure_std(&mut command);
        assert!(command.get_envs().any(|(key, value)| {
            key == "VIBE_ENABLE_TELEMETRY" && value.is_some_and(|value| value == "false")
        }));
    }

    #[test]
    fn parses_advertised_models_and_keeps_default_available() {
        let models = super::super::acp::parse_models_for(
            "vibe",
            &json!({"configOptions":[{
                "id":"model", "category":"model", "type":"select",
                "currentValue":"mistral-large",
                "options":[{"value":"mistral-large","name":"Mistral Large"}]
            }]}),
        );
        assert_eq!(models.iter().map(|model| model.id.as_str()).collect::<Vec<_>>(), ["default", "mistral-large"]);
        assert_eq!(models[0].name, "Default");
    }

    #[test]
    fn switched_models_keep_their_own_advertised_thinking_choices() {
        let session = json!({"configOptions":[
            {"id":"model","category":"model","type":"select","currentValue":"glm",
             "options":[{"value":"glm"},{"value":"mistral"},{"value":"deepseek"}]},
            {"id":"thinking","category":"thinking","type":"select","currentValue":"high",
             "options":[{"value":"low"},{"value":"high"},{"value":"max"}]}
        ]});
        let mut models = acp::parse_models_for("vibe", &session);
        for (index, id, choices) in [
            (2, "mistral", vec!["low", "medium", "high"]),
            (3, "deepseek", vec!["off", "low", "high", "max"]),
        ] {
            let metadata = json!({"configOptions":[
                {"id":"model","category":"model","type":"select","currentValue":id,
                 "options":[{"value":"glm"},{"value":"mistral"},{"value":"deepseek"}]},
                {"id":"thinking","category":"thinking","type":"select","currentValue":"high",
                 "options":choices.iter().map(|value| json!({"value":value})).collect::<Vec<_>>()}
            ]});
            merge_model_effort(&mut models[index], &metadata).unwrap();
            assert_eq!(models[index].reasoning_efforts.iter().map(|effort| effort.id.as_str()).collect::<Vec<_>>(), choices);
            assert_eq!(models[index].default_reasoning_effort.as_deref(), Some("high"));
        }
        assert_eq!(models[1].reasoning_efforts.iter().map(|effort| effort.id.as_str()).collect::<Vec<_>>(), ["low", "high", "max"]);
        assert!(merge_model_effort(&mut models[2], &session).is_err());
    }

    #[tokio::test]
    #[ignore = "requires an installed, configured Mistral Vibe CLI"]
    async fn installed_vibe_lists_models() {
        let path = super::super::executable("vibe").expect("Install Mistral Vibe first");
        let models = models(&path).await.expect("Vibe ACP discovery should succeed");
        assert!(models.iter().any(|model| model.id == "default"));
        for model in models.iter().filter(|model| ["mistral-large-4-0", "zai-glm-5-3", "deepseek-v4-1-flash-1017"].contains(&model.id.as_str())) {
            assert!(!model.reasoning_efforts.is_empty(), "{} should advertise its thinking levels", model.id);
        }
    }

    #[tokio::test]
    #[ignore = "requires an installed, configured Mistral Vibe CLI; sends a prompt"]
    async fn installed_vibe_runs_a_task() {
        let cwd =
            std::env::temp_dir().join(format!("pandacode-vibe-live-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&cwd).unwrap();
        let mut config = super::super::tests::config("vibe");
        config.cwd = cwd.clone();
        config.prompt = "Reply with exactly the word PANDA and nothing else.".into();
        let events = std::sync::Arc::new(std::sync::Mutex::new(
            Vec::<crate::providers::AgentEvent>::new(),
        ));
        let seen = events.clone();
        let sink: crate::providers::Sink =
            std::sync::Arc::new(move |event| seen.lock().unwrap().push(event));
        let (input, receiver) =
            tokio::sync::mpsc::unbounded_channel::<crate::providers::RunInput>();
        let _input = input;
        super::super::run(config, sink, receiver)
            .await
            .expect("Vibe should complete the task");
        let events = events.lock().unwrap();
        let text: String = events
            .iter()
            .filter(|event| event.kind == "text")
            .map(|event| event.text.as_str())
            .collect();
        assert!(text.contains("PANDA"), "{events:#?}");
        let _ = std::fs::remove_dir_all(&cwd);
    }

    #[tokio::test]
    #[ignore = "requires an installed, configured Mistral Vibe CLI; calls an HTTP MCP tool"]
    async fn installed_vibe_uses_http_mcp_tools() {
        let cwd =
            std::env::temp_dir().join(format!("pandacode-vibe-mcp-live-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&cwd).unwrap();
        let called = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let observed = called.clone();
        let host = super::super::ToolHost {
            tools: vec![json!({
                "type": "function",
                "name": "pandacode_vibe_probe",
                "description": "Return a fixed success marker for the PandaCode Vibe integration probe.",
                "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
            })],
            approval_tools: Default::default(),
            handler: std::sync::Arc::new(move |_, _| {
                observed.store(true, std::sync::atomic::Ordering::SeqCst);
                Box::pin(async { Ok(json!({"content":[{"type":"text","text":"VIBE_MCP_OK"}]})) })
            }),
        };
        let mut config = super::super::tests::config("vibe");
        config.cwd = cwd.clone();
        config.mode = "full".into();
        config.prompt = "Call pandacode_vibe_probe once, then reply with exactly its returned text and nothing else.".into();
        let events = std::sync::Arc::new(std::sync::Mutex::new(
            Vec::<crate::providers::AgentEvent>::new(),
        ));
        let seen = events.clone();
        let sink: crate::providers::Sink =
            std::sync::Arc::new(move |event| seen.lock().unwrap().push(event));
        let (input, receiver) =
            tokio::sync::mpsc::unbounded_channel::<crate::providers::RunInput>();
        let _input = input;
        super::super::run_with_tools(
            config,
            sink,
            receiver,
            Some(host),
            Default::default(),
        )
        .await
        .expect("Vibe should complete the HTTP MCP task");
        assert!(
            called.load(std::sync::atomic::Ordering::SeqCst),
            "{events:#?}",
            events = events.lock().unwrap()
        );
        let _ = std::fs::remove_dir_all(&cwd);
    }
}
