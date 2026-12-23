//! A0 Lite (Agent Zero CLI) over its ACP mode (`a0lite acp`). Authentication and
//! model provider configuration remain with A0 Lite (~/.a0lite/).
use super::*;

pub(super) fn configure(command: &mut Command) {
    command.arg("acp");
}

pub(super) async fn models(path: &Path) -> Result<Vec<ModelInfo>, String> {
    if let Some(models) = acp_catalog::get("a0lite", path) {
        return Ok(models);
    }
    let _refresh = acp_catalog::refresh_lock("a0lite", path).await;
    if let Some(models) = acp_catalog::get("a0lite", path) {
        return Ok(models);
    }
    let discovery = acp_catalog::begin("a0lite", path);
    let mut command = super::provider_command("a0lite", path)?;
    configure(&mut command);
    let (metadata, _) = acp::inspect(command, &std::env::temp_dir(), false).await?;
    acp_catalog::store(discovery, &metadata);
    Ok(acp::parse_models_for("a0lite", &metadata))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session_with_models() -> Value {
        json!({
            "sessionId": "a0lite-session-1",
            "configOptions": [
                {
                    "type": "select",
                    "id": "model",
                    "name": "Model",
                    "category": "model",
                    "currentValue": "openai/gpt-5",
                    "options": [
                        { "value": "openai/gpt-5", "name": "GPT-5" },
                        { "value": "anthropic/claude-sonnet-4", "name": "Claude Sonnet 4" }
                    ]
                }
            ]
        })
    }

    #[test]
    fn configure_launches_a0lite_in_acp_mode() {
        let mut cmd = Command::new("a0lite");
        configure(&mut cmd);
        assert_eq!(cmd.as_std().get_args().collect::<Vec<_>>(), ["acp"]);
    }

    #[test]
    fn acp_configure_adds_the_acp_mode_argument() {
        let cfg = super::super::tests::config("a0lite");
        let mut cmd = Command::new("a0lite");
        acp::configure(&mut cmd, &cfg);
        assert_eq!(cmd.as_std().get_args().collect::<Vec<_>>(), ["acp"]);
    }

    #[test]
    fn session_without_models_resolves_to_default_only() {
        let session = json!({"sessionId": "a0lite-session-0", "configOptions": []});
        let models = acp::parse_models_for("a0lite", &session);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "default");
    }

    #[test]
    fn session_advertised_models_are_parsed_and_default_is_retained() {
        let models = acp::parse_models_for("a0lite", &session_with_models());
        assert_eq!(models.len(), 3);
        assert_eq!(models[0].id, "default");
        assert_eq!(models[1].id, "openai/gpt-5");
        assert_eq!(models[1].name, "GPT-5");
        assert_eq!(models[2].id, "anthropic/claude-sonnet-4");
    }
}
