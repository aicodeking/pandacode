//! The tools a stdio launch hands its harness: the per-run MCP bridge and host tools it
//! starts (or rebinds on an adopted warm spare), and the extra stdio servers it lists.

use super::*;

/// The run's host tools and per-run MCP bridge, by provider. An adopted Claude spare rebinds
/// the bridge it already listed; Codex keeps its dynamic tools and moves the per-run ones to a
/// bridge; every other MCP-capable harness gets the whole host on a bridge.
pub(super) async fn start_run_tools(
    config: &RunConfig,
    sink: &Sink,
    host: Option<ToolHost>,
    spare: &mut Option<warm::Adopting>,
) -> Result<(Option<host_tools::HostTools>, Option<mcp_host::Server>), String> {
    Ok(match (config.provider.as_str(), host) {
        ("claude", Some(host)) if spare.is_some() => {
            let server = spare.as_mut().and_then(warm::Adopting::server);
            if let Some(server) = &server {
                server.rebind(host, config.session_id.clone(), sink.clone(), &config.mode)?;
            }
            (None, server)
        }
        ("codex", host) => {
            // Dynamic tools are fixed at thread creation. A per-run MCP override
            // adds optional tools and title metadata to resumed conversations
            // without discarding their history. Both gates read the effective mode:
            // a `/plan` turn's catalog is Plan while `config.mode` stays its access.
            let (host, jev) = split_jev_host(host);
            let server = if let Some(jev) = jev {
                mcp_host::Server::start_for_run(
                    jev,
                    config.session_id.clone(),
                    sink.clone(),
                    host_tools::effective_mode(config),
                )
                .await?
            } else {
                None
            };
            (host.map(|host| host_tools::HostTools::for_run(host, config)).transpose()?, server)
        }
        (
            "claude" | "glm" | "mimo" | "alibaba" | "kimi" | "opencode" | "antigravity" | "grok" | "pi"
            | "deepseek" | "commandcode" | "cline" | "kilo" | "goose" | "qwen" | "letta" | "fx" | "omp" | "github-copilot" | "muse" | "devin" | "hermes" | "cursor" | "vibe" | "zcode",
            Some(host),
        ) => (
            None,
            mcp_host::Server::start_for_run(
                host,
                config.session_id.clone(),
                sink.clone(),
                host_tools::effective_mode(config),
            )
            .await?,
        ),
        (_, None) => (None, None),
        _ => return Err("Host tools are unavailable for this provider".into()),
    })
}

pub(super) fn split_jev_host(host: Option<ToolHost>) -> (Option<ToolHost>, Option<ToolHost>) {
    let Some(mut host) = host else {
        return (None, None);
    };
    let (jev, other): (Vec<_>, Vec<_>) = host.tools.into_iter().partition(|tool| {
        tool["name"]
            .as_str()
            .is_some_and(per_run_mcp_tool)
    });
    host.tools = other;
    if jev.is_empty() {
        return (Some(host), None);
    }
    let protected = host
        .approval_tools
        .iter()
        .filter(|name| per_run_mcp_tool(name))
        .cloned()
        .collect();
    host.approval_tools
        .retain(|name| !per_run_mcp_tool(name));
    let jev = ToolHost {
        tools: jev,
        approval_tools: protected,
        handler: host.handler.clone(),
    };
    ((!host.tools.is_empty()).then_some(host), Some(jev))
}

/// The extra stdio servers (Colab's MCP) a run sends in its session request. Claude-family
/// CLIs and Codex take them on their command line and thread config, and Cline from its
/// settings file when that was written (else from `session/new`, as the bridge falls back).
/// Pi and OMP speak their own RPC with no stdio MCP. ZCode's entries carry its session
/// isolation and always-load; every other ACP agent takes plain stdio entries.
pub(super) fn extra_mcp_servers(provider: &str, cline_settings: bool, stdio: &[mcp_host::Stdio]) -> Vec<Value> {
    match provider {
        "claude" | "glm" | "mimo" | "alibaba" | "codex" | "pi" | "omp" => Vec::new(),
        "cline" if cline_settings => Vec::new(),
        "zcode" => mcp_host::zcode_mcp_servers(stdio),
        _ => mcp_host::acp_mcp_servers(stdio),
    }
}
