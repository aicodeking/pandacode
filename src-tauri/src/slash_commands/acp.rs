use super::{claude::parse_entries, Catalog};
use serde_json::Value;
use std::{collections::HashSet, path::{Path, PathBuf}};

pub(super) const NO_COMMANDS: &str = "The harness did not advertise additional commands. Start a task or refresh to sync its command list.";

fn configure_discovery(provider: &str, path: &Path, command: &mut tokio::process::Command) {
    match provider {
        "opencode" => {
            command.arg("acp");
        }
        "kilo" => {
            command.arg("acp").env("KILO_DISABLE_AUTOUPDATE", "true");
        }
        "goose" => {
            command.arg("acp");
        }
        "letta" => {
            // The adapter takes no arguments; ACP stdio is its only mode.
        }
        "fx" => {
            command.arg("acp");
        }
        // Command Code serves ACP from its `acp` command and reads the saved key
        // before its own login. Discovery uses the global setup, without a connection.
        "commandcode" => {
            command.arg("acp");
            crate::providers::commandcode_key_environment(command);
        }
        // Grok Build publishes its command list right after session/new, which
        // needs the cached-credential authenticate step first.
        "cline" | "qwen" => {
            command.arg("--acp");
        }
        "grok" => {
            command.args(["--no-auto-update", "agent", "stdio"]);
        }
        "github-copilot" => {
            command.args(["--no-auto-update", "--acp", "--stdio"]);
        }
        "hermes" => {
            crate::providers::hermes::configure_command(command, path);
        }
        "antigravity" => crate::providers::acp::antigravity_args(command),
        "vibe" => {}
        _ => {
            #[cfg(target_os = "linux")]
            command.arg("--uid=");
        }
    }
}

pub(super) async fn discover(provider: &str, cwd: &Path) -> Result<Catalog, String> {
    // A custom client resolves entirely from the registry: its own command,
    // args and environment, exactly like a run — never an implicit flag.
    // Removed, disabled and unresolvable ids fail with their run's generic
    // notices, before any process is started.
    let custom = if crate::acp_registry::is_custom(provider) {
        let client = crate::acp_registry::client(provider)
            .ok_or_else(|| crate::acp_registry::REMOVED.to_owned())?;
        if !client.enabled {
            return Err(crate::acp_registry::DISABLED.to_owned());
        }
        let path = crate::acp_registry::resolve_command(&client.command)
            .ok_or_else(|| crate::acp_registry::NOT_FOUND.to_owned())?;
        // A configured working directory scopes discovery; otherwise the task's
        // project folder does, like for every roster harness.
        let discovery_cwd = client
            .cwd
            .as_deref()
            .map(PathBuf::from)
            .unwrap_or_else(|| cwd.to_path_buf());
        Some((path, discovery_cwd))
    } else {
        None
    };
    let path = match &custom {
        Some((path, _)) => path.clone(),
        None => crate::providers::executable(provider)
            .ok_or("Install the harness ACP server or choose its executable in Settings → Agents.")?,
    };
    if provider == "devin" {
        // Devin's discovery session is deleted afterwards, and its models come
        // from their own fuller probe, so this catalog never replaces them.
        let frame = crate::providers::devin_commands(&path, cwd).await?;
        return frame.as_ref().and_then(|frame| parse_runtime(provider, frame)).ok_or(NO_COMMANDS.into());
    }
    if provider == "cursor" {
        // Cursor cannot delete a session, so a discovery session would stay in the
        // project's chat history; its commands arrive with the first task instead.
        return Err(NO_COMMANDS.into());
    }
    let (mut command, cwd) = {
        let mut command = crate::providers::provider_command(provider, &path)?;
        if let Some((_, discovery_cwd)) = &custom {
            crate::acp_registry::configure_launch(&mut command, provider);
            (command, discovery_cwd.clone())
        } else {
            // Retain main's provider-specific discovery setup, including newer ACP harnesses.
            configure_discovery(provider, &path, &mut command);
            (command, cwd.to_path_buf())
        }
    };
    let _temp = (provider == "antigravity")
        .then(|| crate::providers::AgentTemp::redirect(&mut command))
        .flatten();
    let discovery = crate::providers::acp_catalog::begin(provider, &path);
    // Antigravity answers -32000 for a quota or a 429 as well as for sign-in.
    let (metadata, frame) = if provider == "antigravity" {
        crate::providers::acp::inspect_antigravity(command, &cwd, true).await?
    } else {
        crate::providers::acp::inspect_with(command, &cwd, true, provider == "grok").await?
    };
    // Model choices can be reused by the model picker, even when this session
    // never advertises commands. Commands themselves remain scoped to cwd.
    crate::providers::acp_catalog::store(discovery, &metadata);
    frame
        .as_ref()
        .and_then(|frame| parse_runtime(provider, frame))
        .ok_or(NO_COMMANDS.into())
}

pub(super) fn parse_runtime(provider: &str, frame: &Value) -> Option<Catalog> {
    if frame["method"] != "session/update"
        || frame["params"]["update"]["sessionUpdate"] != "available_commands_update"
    {
        return None;
    }
    let entries = frame["params"]["update"]["availableCommands"].as_array()?;
    if provider == "devin" {
        let hidden = |entry: &&Value| entry["name"].as_str().is_some_and(|name| crate::providers::DEVIN_HIDDEN_COMMANDS.contains(&name));
        let shown: Vec<Value> = entries.iter().filter(|entry| !hidden(entry)).cloned().collect();
        return Some(parse_entries(&shown, provider, &HashSet::new()));
    }
    Some(parse_entries(entries, provider, &HashSet::new()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn devin_account_and_mode_commands_stay_with_its_cli_and_the_mode_picker() {
        let frame = json!({"method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"available_commands_update","availableCommands":[
            {"name":"login","description":"Authenticate with an API key","input":{"hint":"[api-key]"}},
            {"name":"bypass","description":"Switch to Bypass Permissions mode"},
            {"name":"compact","description":"Compact the conversation"},
            {"name":"review","description":"Review changes"}]}}});
        let catalog = parse_runtime("devin", &frame).unwrap();
        let ids: Vec<_> = catalog.commands.iter().map(|command| command.id.as_str()).collect();
        assert_eq!(ids, ["devin:/compact", "devin:/review"]);
    }

    #[test]
    fn commands_use_real_provider_names_and_advertised_hints() {
        for provider in ["opencode", "kilo", "antigravity", "grok", "github-copilot", "hermes", "cursor", "vibe"] {
            let catalog = parse_runtime(provider,&json!({"method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"available_commands_update","availableCommands":[{"name":"review","description":"Review changes","input":{"hint":"[focus]"}}]}}})).unwrap();
            assert_eq!(catalog.commands[0].id, format!("{provider}:/review"));
            assert_eq!(
                catalog.commands[0].argument_hint.as_deref(),
                Some("[focus]")
            );
        }
    }

    #[test]
    fn vibe_discovery_starts_without_extra_arguments() {
        let path = Path::new("vibe-acp");
        let mut command = crate::providers::provider_command("vibe", path).unwrap();
        configure_discovery("vibe", path, &mut command);
        assert_eq!(command.as_std().get_args().count(), 0);
        assert!(command
            .as_std()
            .get_envs()
            .any(|(key, value)| key == "VIBE_ENABLE_TELEMETRY"
                && value.is_some_and(|value| value == "false")));
    }

    /// Custom ACP command frames use the configured provider id as their namespace.
    #[test]
    fn custom_agent_commands_namespace_under_the_acp_client_id() {
        let provider = format!("acp:{}", uuid::Uuid::new_v4());
        let catalog = parse_runtime(&provider, &json!({"method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"available_commands_update","availableCommands":[{"name":"review","description":"Review changes","input":{"hint":"[focus]"}}]}}})).unwrap();
        assert_eq!(catalog.commands[0].id, format!("{provider}:/review"));
        assert_eq!(catalog.commands[0].argument_hint.as_deref(), Some("[focus]"));
    }

    /// Missing, disabled and unresolvable custom clients fail before spawning.
    #[tokio::test]
    async fn custom_discovery_fails_generic_before_spawning() {
        let dir = std::env::temp_dir().join(format!("pandacode-acp-slash-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let client = |display_name: &str, command: &str, enabled: bool| crate::acp_registry::AcpClient {
            id: format!("acp:{}", uuid::Uuid::new_v4()),
            display_name: display_name.into(),
            command: command.into(),
            enabled,
            ..Default::default()
        };
        let off = client("Disabled Agent", "/opt/bin/x", false);
        let on = client("Enabled Agent", "/nonexistent/fixture-binary", true);
        crate::acp_registry::install_for_tests(&dir, vec![off.clone(), on.clone()]);
        let cwd = std::env::temp_dir();
        assert_eq!(discover(&format!("acp:{}", uuid::Uuid::new_v4()), &cwd).await.unwrap_err(), crate::acp_registry::REMOVED);
        assert_eq!(discover(&off.id, &cwd).await.unwrap_err(), crate::acp_registry::DISABLED);
        assert_eq!(discover(&on.id, &cwd).await.unwrap_err(), crate::acp_registry::NOT_FOUND);
        std::fs::remove_dir_all(dir).unwrap();
    }
    }
}
