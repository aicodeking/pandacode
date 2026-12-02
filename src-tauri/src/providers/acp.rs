//! ACP v1 transport for OpenCode, Kilo, Antigravity, Grok Build, Command Code, Cline,
//! GitHub Copilot CLI, Devin, Hermes and Cursor. Kimi retains its provider-specific mode mapping.
use super::*;
use crate::slash_commands::claude::Pipe;

const DISCOVERY_STARTUP: Duration = Duration::from_secs(60);
const COMMAND_GRACE: Duration = Duration::from_secs(1);
pub(crate) const ACP_STARTUP_TIMEOUT: &str = "ACP startup timed out after 60 seconds. Check the harness installation and sign-in, then refresh.";

pub(super) fn rpc_error(frame: &Value, stage: &str) -> String {
    let message = model_text(frame["error"]["message"].as_str(), "ACP request failed", 1000);
    let data = &frame["error"]["data"];
    let detail = data.as_str().or_else(|| data["message"].as_str()).or_else(|| data["details"].as_str()).unwrap_or("");
    super::diagnostics::failure(&format!("ACP {stage}: {message}"), detail)
}

fn transport_error(pipe: &Pipe, stage: &str) -> String {
    if pipe.timed_out() {
        ACP_STARTUP_TIMEOUT.into()
    } else {
        format!("ACP {stage} ended before a valid response. Check the harness installation and sign-in, then refresh.")
    }
}

/// Shown when Grok Build has no usable cached credentials.
pub(super) const GROK_SIGN_IN: &str =
    "Grok Build is not signed in. Run `grok login` in a terminal, then send again.";
/// Shown when Antigravity has no usable cached credentials.
pub(super) const ANTIGRAVITY_SIGN_IN: &str =
    "Antigravity is not signed in. Run `agy acp --login` in a terminal, then retry.";
/// For ACP harnesses with no read-only session mode (Grok Build, DeepSeek, Muse,
/// Hermes): plan mode is enforced by declining state-changing permission requests
/// and telling the model up front with this prefix.
pub(super) const READ_ONLY_PLAN_PREFIX: &str = "Plan mode is on for this session: work read-only. Investigate with read-only tools, then reply with a concrete, step-by-step plan. Do not edit files or run commands that change state; requests to do so will be declined.";

/// DeepSeek Harness serves ACP from its `acp` profile.
pub(super) const DEEPSEEK_ARGS: [&str; 2] = ["--profile", "acp"];
/// dsh reports every tool as kind "other"; these are its file-editing tools.
const DEEPSEEK_EDIT_TOOLS: [&str; 3] = ["edit", "write", "str_replace_editor"];

pub(super) fn configure(command: &mut Command, config: &RunConfig) {
    match config.provider.as_str() {
        "deepseek" => {
            command.args(DEEPSEEK_ARGS);
            // Overrides any inherited value so PandaCode's mode picks the sandbox.
            command.env(super::deepseek::PERMISSION_ENV, super::deepseek::sandbox(&config.mode));
        }
        "commandcode" => {
            // Modes are Command Code's own session modes; the saved key is set by the run.
            command.args(super::commandcode::ACP_ARGS);
        }
        "opencode" => {
            command.arg("acp");
        }
        "grok" => {
            // Global flags precede `agent`; agent flags precede the `stdio` transport.
            // The permission mode overrides the user's config.toml so PandaCode's
            // approval choice, not the TUI's saved yolo setting, decides prompts.
            command.args(["--no-auto-update", "--permission-mode", grok_permission_mode(&config.mode), "agent"]);
            if config.mode == "full" {
                command.arg("--always-approve");
            }
            if !config.model.is_empty() && config.model != "default" {
                command.args(["--model", &config.model]);
            }
            if let Some(effort) = &config.reasoning_effort {
                command.args(["--reasoning-effort", effort]);
            }
            command.arg("stdio");
        }
        "github-copilot" => {
            command.args(["--no-auto-update", "--acp", "--stdio"]);
        }
        "cline" => super::cline::configure(command, config),
        "kilo" => super::kilo::configure(command),
        "goose" => super::goose::configure(command),
        "qwen" => super::qwen::configure(command),
        "letta" => super::letta::configure(command),
        "fx" => super::fx::configure(command),
        "devin" => super::devin::configure(command),
        "cursor" => super::cursor::configure(command),
        "hermes" => super::hermes::configure(command, config),
        "vibe" => {
            super::vibe::configure(command);
        }
        "antigravity" => {
            configure_antigravity_base(command, config);
            antigravity_gemini_dir(command);
        }
        _ => {
            #[cfg(target_os = "linux")]
            command.arg("--uid=");
        }
    }
}

/// Whether `path` points to the standalone `agy` CLI rather than `agy_acp_server`.
pub(crate) fn is_agy_cli(path: &Path) -> bool {
    path.file_stem()
        .is_some_and(|stem| stem.eq_ignore_ascii_case("agy"))
}

fn command_env(command: &Command, name: &str) -> Option<PathBuf> {
    command
        .as_std()
        .get_envs()
        .find(|(key, _)| key.to_string_lossy().eq_ignore_ascii_case(name))
        .and_then(|(_, value)| value)
        .filter(|value| !value.to_string_lossy().trim().is_empty())
        .map(PathBuf::from)
}

fn command_home(command: &Command) -> Option<PathBuf> {
    if cfg!(windows) {
        command_env(command, "USERPROFILE")
            .filter(|path| path.is_absolute())
            .or_else(|| command_env(command, "HOME").filter(|path| path.is_absolute()))
    } else {
        command_env(command, "HOME")
            .filter(|path| path.is_absolute())
            .or_else(|| command_env(command, "USERPROFILE").filter(|path| path.is_absolute()))
    }
}

/// Drops every `GEMINI_DIR` and `ANTIGRAVITY_GEMINI_DIR` spelling already on the command,
/// then blocks inheritance of `GEMINI_DIR`. Unix environments are case-sensitive, so one
/// `env_remove` leaves `gemini_dir` in place.
fn remove_gemini_dir_envs(command: &mut Command) {
    let keys: Vec<std::ffi::OsString> = command
        .as_std()
        .get_envs()
        .filter(|(key, _)| is_gemini_dir_var(key))
        .map(|(key, _)| key.to_os_string())
        .collect();
    for key in keys {
        command.env_remove(key);
    }
    command.env_remove("GEMINI_DIR");
}

fn is_gemini_dir_var(key: &std::ffi::OsStr) -> bool {
    let key = key.to_string_lossy();
    key.eq_ignore_ascii_case("GEMINI_DIR") || key.eq_ignore_ascii_case("ANTIGRAVITY_GEMINI_DIR")
}

fn is_gemini_dir_arg(arg: &std::ffi::OsStr) -> bool {
    let arg = arg.to_string_lossy();
    ["--gemini-dir", "--gemini_dir"]
        .iter()
        .any(|flag| arg == *flag || arg.starts_with(&format!("{flag}=")))
}

fn is_home_var(key: &std::ffi::OsStr) -> bool {
    let key = key.to_string_lossy();
    key.eq_ignore_ascii_case("HOME") || key.eq_ignore_ascii_case("USERPROFILE")
}

/// The Gemini directory chosen on `command`: PandaCode's `GEMINI_DIR` (a named
/// connection's config folder or the provider environment), else agy's own
/// `ANTIGRAVITY_GEMINI_DIR`. agy's ACP server reads neither; it takes its
/// directory from `--gemini-dir` alone.
fn chosen_gemini_dir(command: &Command) -> Option<PathBuf> {
    let chosen: Vec<(String, PathBuf)> = command
        .as_std()
        .get_envs()
        .filter_map(|(key, value)| Some((key.to_string_lossy().into_owned(), PathBuf::from(value?))))
        .filter(|(key, value)| is_gemini_dir_var(std::ffi::OsStr::new(key)) && !value.to_string_lossy().trim().is_empty())
        .collect();
    ["GEMINI_DIR", "ANTIGRAVITY_GEMINI_DIR"]
        .iter()
        .find_map(|name| chosen.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)))
        .map(|(_, dir)| dir.clone())
}

/// True when this Named Connection's own environment sets `HOME` or `USERPROFILE`.
pub(super) fn connection_overrides_home(env: &[(String, String)]) -> bool {
    env.iter().any(|(key, value)| {
        (key.eq_ignore_ascii_case("HOME") || key.eq_ignore_ascii_case("USERPROFILE"))
            && !value.trim().is_empty()
    })
}

/// True when this Named Connection's own env or args choose a Gemini directory.
pub(super) fn connection_sets_gemini_dir(env: &[(String, String)], args: &[String]) -> bool {
    env.iter()
        .any(|(key, value)| is_gemini_dir_var(std::ffi::OsStr::new(key)) && !value.trim().is_empty())
        || args.iter().any(|arg| is_gemini_dir_arg(std::ffi::OsStr::new(arg)))
}

/// The Gemini directory this Named Connection's own env chooses: `GEMINI_DIR`, else
/// `ANTIGRAVITY_GEMINI_DIR` (any letter case, non-empty). Provider-wide settings are
/// not consulted, so a connection's choice beats them.
pub(super) fn connection_gemini_dir(env: &[(String, String)]) -> Option<PathBuf> {
    ["GEMINI_DIR", "ANTIGRAVITY_GEMINI_DIR"].iter().find_map(|name| {
        env.iter()
            .find(|(key, value)| key.eq_ignore_ascii_case(name) && !value.trim().is_empty())
            .map(|(_, value)| PathBuf::from(value.trim()))
    })
}

/// Rejects a `--gemini-dir` / `--gemini_dir` argument whose value is missing, blank or
/// relative: agy would resolve it against the project folder.
fn check_gemini_dir_args(command: &Command) -> Result<(), String> {
    let args: Vec<String> = command
        .as_std()
        .get_args()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    for (index, arg) in args.iter().enumerate() {
        let value = ["--gemini-dir", "--gemini_dir"].iter().find_map(|flag| {
            if arg == flag {
                Some(args.get(index + 1).map(String::as_str))
            } else {
                arg.strip_prefix(&format!("{flag}=")).map(Some)
            }
        });
        let Some(value) = value else { continue };
        let usable = value.is_some_and(|value| !value.trim().is_empty() && Path::new(value.trim()).is_absolute());
        if !usable {
            return Err("Antigravity needs an absolute path for --gemini-dir in this named connection.".into());
        }
    }
    Ok(())
}

fn antigravity_base_args(command: &mut Command) {
    let program = Path::new(command.as_std().get_program());
    if is_agy_cli(program) {
        command
            .args(["acp", "--process-per-session"])
            .args(super::privacy::antigravity_arguments());
        command.env("AGY_CLI_DISABLE_AUTO_UPDATE", "true");
    } else if cfg!(target_os = "linux") {
        command.arg("--uid=");
    }
}

pub(super) fn configure_antigravity_base(command: &mut Command, config: &RunConfig) {
    antigravity_base_args(command);
    let program = Path::new(command.as_std().get_program());
    if config.mode == "full" && is_agy_cli(program) {
        command.arg("--dangerously-skip-permissions");
    }
}

fn antigravity_gemini_dir_with(
    command: &mut Command,
    process_home: Option<PathBuf>,
    connection_overrides_home: bool,
    connection_sets_gemini_dir: bool,
    connection_dir: Option<PathBuf>,
) {
    let program = Path::new(command.as_std().get_program());
    if !is_agy_cli(program) {
        return;
    }
    let command_home = command_home(command);
    // A Named Connection that relocates HOME without choosing its own Gemini dir
    // must not keep a global, provider, or host GEMINI_DIR.
    if connection_overrides_home && !connection_sets_gemini_dir {
        remove_gemini_dir_envs(command);
        if let Some(home) = command_home {
            command.arg("--gemini-dir").arg(home.join(".gemini"));
        }
        return;
    }
    // agy reads its directory from `--gemini-dir` alone, so a `GEMINI_DIR` or
    // `ANTIGRAVITY_GEMINI_DIR` on the command (a named connection's config folder or
    // the provider environment) is passed on and removed, the host's is never
    // inherited, and an explicit argument wins. A Named Connection's own choice beats
    // a provider-wide one, whatever spelling each uses.
    let chosen = connection_dir
        .filter(|path| path.is_absolute())
        .or_else(|| chosen_gemini_dir(command));
    remove_gemini_dir_envs(command);
    if command.as_std().get_args().any(is_gemini_dir_arg) {
        return;
    }
    if let Some(dir) = chosen.filter(|path| path.is_absolute()) {
        command.arg("--gemini-dir").arg(dir);
    } else if let Some(home) = command_home {
        command.arg("--gemini-dir").arg(home.join(".gemini"));
    } else if let Some(home) = process_home.filter(|path| path.is_absolute()) {
        command.arg("--gemini-dir").arg(home.join(".gemini"));
    }
}

/// Appends `--gemini-dir` for the standalone `agy` CLI: the directory chosen on
/// `command` (an argument, `GEMINI_DIR` or `ANTIGRAVITY_GEMINI_DIR`), else
/// `HOME`/`USERPROFILE`'s `.gemini`, else the process home's.
pub(super) fn antigravity_gemini_dir(command: &mut Command) {
    antigravity_gemini_dir_with(command, crate::agent_usage_providers::home(), false, false, None);
}

/// Like `antigravity_gemini_dir`, with provenance from the Named Connection's own
/// env and args (before they are mixed with global or provider settings). agy
/// resolves a relative path against the project folder, which would put the Gemini
/// directory (settings, conversation store, credentials) inside it, so the task
/// fails here, before the process starts. `connection_env` and `connection_args` are
/// the connection's own (empty when there is none).
pub(super) fn antigravity_gemini_dir_isolated(
    command: &mut Command,
    connection_env: &[(String, String)],
    connection_args: &[String],
) -> Result<(), String> {
    for (key, value) in command.as_std().get_envs() {
        if !is_home_var(key) && !is_gemini_dir_var(key) {
            continue;
        }
        let relative = value.is_some_and(|value| {
            !value.to_string_lossy().trim().is_empty() && !Path::new(value).is_absolute()
        });
        if relative {
            return Err(format!(
                "Antigravity needs an absolute path for {} in this named connection.",
                key.to_string_lossy().to_ascii_uppercase()
            ));
        }
    }
    check_gemini_dir_args(command)?;
    antigravity_gemini_dir_with(
        command,
        crate::agent_usage_providers::home(),
        connection_overrides_home(connection_env),
        connection_sets_gemini_dir(connection_env, connection_args),
        connection_gemini_dir(connection_env),
    );
    Ok(())
}

/// The `agy` CLI needs a worker per session to accept editor-configured HTTP MCP servers.
pub(crate) fn antigravity_args(command: &mut Command) {
    antigravity_base_args(command);
    antigravity_gemini_dir(command);
}

pub(super) fn is_acp_provider(provider: &str) -> bool {
    matches!(
        provider,
        "kimi"
            | "opencode"
            | "antigravity"
            | "grok"
            | "deepseek"
            | "commandcode"
            | "cline"
            | "kilo"
            | "goose"
            | "qwen"
            | "letta"
            | "fx"
            | "github-copilot"
            | "devin"
            | "hermes"
            | "cursor"
            | "vibe"
    )
}

pub(super) fn stop_before_prompt_returns(provider: &str, phase: u8) -> bool {
    phase == 0 && is_acp_provider(provider)
}

fn session_capability(capabilities: &Value, name: &str) -> bool {
    capabilities["sessionCapabilities"]
        .get(name)
        .is_some_and(|v| v.is_object() || v == true)
}

fn acp_missing_session_error(frame: &Value) -> bool {
    let error = &frame["error"];
    if error["code"].as_i64() == Some(-32002) {
        return true;
    }
    let mut parts = Vec::new();
    for candidate in [
        error["message"].as_str(),
        error["data"].as_str(),
        error["data"]["message"].as_str(),
        error["data"]["details"].as_str(),
        error["data"]["error"].as_str(),
    ] {
        if let Some(part) = candidate.filter(|s| !s.is_empty()) {
            parts.push(part);
        }
    }
    let lower = parts.join(" ").to_ascii_lowercase();
    [
        "failed to read session",
        "session not found",
        "no such session",
        "unknown session",
        "session does not exist",
        "cannot read session",
        "could not find session",
        "invalid session",
        "or load it with session/load",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
        || (lower.contains("conversation") && lower.contains("not found"))
}

/// An error's message and data text, lowercased.
fn acp_error_text(frame: &Value) -> String {
    let error = &frame["error"];
    [
        error["message"].as_str(),
        error["data"].as_str(),
        error["data"]["message"].as_str(),
        error["data"]["details"].as_str(),
        error["data"]["error"].as_str(),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" ")
    .to_ascii_lowercase()
}

/// Antigravity answers -32000 for its context window as well. That limit is per
/// conversation: neither a sign-in problem nor an account limit to rotate on.
fn antigravity_context_error(frame: &Value) -> bool {
    acp_error_text(frame).contains("context")
}

/// Whether an error's text names a sign-in problem (stems, so "Not authenticated"
/// counts), as opposed to a session agy cannot find on resume, which it also
/// answers with -32000.
fn acp_sign_in_error(frame: &Value) -> bool {
    let text = acp_error_text(frame);
    [
        "authenticat", "login", "log in", "credential", "unauthori", "oauth", "signed in", "sign in",
        "auth token", "access token", "refresh token", "id token",
    ]
        .iter()
        .any(|needle| text.contains(needle))
}

pub(crate) fn grok_permission_mode(mode: &str) -> &'static str {
    match mode {
        "full" => "bypassPermissions",
        "auto" => "acceptEdits",
        _ => "default",
    }
}

/// The auth method Grok Build advertises for its cached credentials, if any.
fn cached_auth_method(result: &Value) -> Option<String> {
    let methods = result["authMethods"].as_array()?;
    let advertised = |id: &str| methods.iter().any(|method| method["id"] == id);
    result["_meta"]["defaultAuthMethodId"]
        .as_str()
        .filter(|id| advertised(id))
        .or_else(|| advertised("cached_token").then_some("cached_token"))
        .map(str::to_owned)
}

/// Read-only tools stay automatic in plan mode; anything that changes state is declined.
fn grok_read_only(tool: &Value) -> bool {
    tool["_meta"]["x.ai/tool"]["read_only"] == true
        || matches!(field(tool, "kind"), "read" | "search" | "fetch" | "think")
}

/// Apply process-local mode defaults using the schema discovered for this launch.
pub(super) fn configuration(
    mode: &str,
    inline: Option<&str>,
    disabled: &std::collections::BTreeSet<String>,
    agents: &crate::skill_manager::OpenCodeAgents,
) -> String {
    let permission = match mode {
        "full" => json!({"*":"allow"}),
        "auto" => json!({"*":"ask","read":"allow","glob":"allow","grep":"allow","edit":"allow"}),
        // Investigation stays open: web lookups run; reads outside the project ask.
        "plan" => json!({"*":"deny","read":"allow","glob":"allow","grep":"allow","list":"allow","lsp":"allow","webfetch":"allow","websearch":"allow","external_directory":"ask"}),
        _ => json!({"*":"ask","read":"allow","glob":"allow","grep":"allow"}),
    };
    crate::skill_manager::opencode_enforcement_with(
        inline.unwrap_or("{}"),
        disabled,
        agents,
        Some(&permission),
    )
}

/// Add only the bound server's grants to the effective launch, after connection and skill rules.
pub(super) fn allow_tools(command: &mut Command, served: &[&str]) {
    if served.is_empty() {
        return;
    }
    let env = super::opencode_environment(command);
    let agents = crate::skill_manager::opencode_all_agents_with_env(command.as_std().get_current_dir(), &env);
    allow_tools_with_agents(command, served, &agents);
}

/// Apply bound-server tool grants using a pre-scanned OpenCode agent roster.
pub(super) fn allow_tools_with_agents(
    command: &mut Command,
    served: &[&str],
    agents: &crate::skill_manager::OpenCodeAgents,
) {
    if served.is_empty() {
        return;
    }
    let inline = super::command_environment(command, "OPENCODE_CONFIG_CONTENT")
        .unwrap_or_else(|| "{}".into());
    let permission = super::command_environment(command, "OPENCODE_PERMISSION");
    if let Some((inline, permission)) = crate::skill_manager::opencode_tool_grants_with(
        &inline,
        permission.as_deref(),
        served,
        agents,
    ) {
        command.env("OPENCODE_CONFIG_CONTENT", inline);
        if let Some(permission) = permission {
            command.env("OPENCODE_PERMISSION", permission);
        }
    }
}

/// How much a harness's own mode ID approves without asking: 1 asks, 2 edits,
/// 3 anything. A guess from the name, used only to refuse a fallback.
fn mode_reach(provider: &str, id: &str) -> u8 {
    if provider == "antigravity" && id.eq_ignore_ascii_case("auto") {
        return 3;
    }
    let id = id.to_ascii_lowercase();
    if ["bypass", "yolo", "full", "danger", "dont", "trust", "unsafe"].iter().any(|word| id.contains(word)) {
        3
    } else if ["accept", "auto", "edit"].iter().any(|word| id.contains(word)) {
        2
    } else {
        1
    }
}
/// Why a task did not start: the server advertises no mode for the approval choice.
fn mode_unadvertised(provider: &str) -> String {
    if provider == "antigravity" {
        // agy 1.5.7+ opens new sessions in Auto, so running in agy's own default mode
        // would approve more than the task allows; the standalone ACP server is older
        // and advertises no mode at all.
        "Antigravity did not offer this task's approval mode, so the task did not start; it would have run in agy's own default mode. Run `agy update` in a terminal outside PandaCode (or use its official installer), or select the agy CLI instead of the standalone ACP server, then retry.".into()
    } else {
        "This harness does not advertise the selected task mode.".into()
    }
}
pub(super) fn options<'a>(config: &'a Value, category: &str) -> Option<&'a Value> {
    let selects = || config["configOptions"].as_array().into_iter().flatten().take(64).filter(|option| option["type"] == "select");
    // An exact ID wins: Cline files its account `provider` option under the model category too.
    selects()
        .find(|option| option["id"] == category)
        .or_else(|| selects().find(|option| option["category"] == category))
}
fn effort_option<'a>(provider: &str, config: &'a Value) -> Option<&'a Value> {
    options(config, "thought_level")
        .or_else(|| options(config, "effort"))
        .or_else(|| (provider == "vibe").then(|| options(config, "thinking")).flatten())
}
pub(super) fn choices(option: &Value) -> Vec<&Value> {
    option["options"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|entry| {
            entry["options"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_else(|| std::slice::from_ref(entry))
        })
        // Match discovery's catalog limit and bound the flattened total, rather
        // than discarding valid choices after the first 1,000 in each group.
        .take(MODEL_CATALOG_LIMIT)
        .collect()
}
/// Phrases of the ACP startup errors for a reasoning effort the harness refuses (no adjustable
/// effort; a level it does not offer), shared with the team scheduler that relaunches a worker
/// without the effort (`architect::model_efforts::rejected`). The messages read as before.
pub(crate) const NO_ADJUSTABLE_EFFORT: &str = "does not advertise an adjustable reasoning effort";
pub(crate) const UNADVERTISED_CHOICE: &str = "does not advertise the selected";
fn choice_request(session: &str, id: u64, option: &Value, value: &str) -> Result<Value, String> {
    let offered = choices(option);
    if !offered.iter().any(|entry| entry["value"] == value) {
        // Name the setting, the rejected value and what the harness actually offers
        // (issue #209): the generic sentence left no way to see which side disagreed.
        let setting = ["id", "category"]
            .into_iter()
            .find_map(|field| option[field].as_str().filter(|name| !name.is_empty()))
            .unwrap_or("setting");
        let names: Vec<&str> = offered
            .iter()
            .filter_map(|entry| entry["value"].as_str())
            .collect();
        let take = names.len().min(12);
        let shown = names[..take].join(", ");
        let offers = if names.len() > take {
            format!("{shown}, …")
        } else if names.is_empty() {
            "nothing".to_owned()
        } else {
            shown
        };
        return Err(format!(
            "The harness {UNADVERTISED_CHOICE} {setting} \"{value}\". It offers: {offers}. Refresh its models or choose the harness default."
        ));
    }
    Ok(
        json!({"jsonrpc":"2.0","id":id,"method":"session/set_config_option","params":{"sessionId":session,"configId":option["id"],"value":value}}),
    )
}

impl Protocol {
    /// `mcpServers` for `session/new`, `session/load` and `session/resume`: the
    /// bridge's HTTP entry (when the agent takes HTTP MCP) and any extra stdio
    /// servers, which every ACP agent accepts without a capability.
    pub(super) fn acp_mcp_servers(&self) -> Vec<Value> {
        self.mcp_server.iter().chain(&self.extra_mcp_servers).cloned().collect()
    }
    pub(super) fn acp(&mut self, value: Value) -> Result<Step, String> {
        let mut step = Step::default();
        let grok = self.config.provider == "grok";
        if self.acp_live_answered(&value, &mut step)? {
            return Ok(step);
        }
        if value.get("error").is_some() {
            let stage = match value["id"].as_u64() {
                Some(1) => "initialize",
                Some(2) => "session creation or resume",
                Some(3) => "session/prompt",
                Some(4) => "mode selection",
                Some(5) => "model selection",
                Some(6) => "reasoning selection",
                _ => "request",
            };
            // Hermes uses -32000 for several provider-specific conditions; check
            // them first so they are not masked by generic authentication guidance.
            if self.config.provider == "hermes" {
                let err_str = value["error"]["data"].as_str()
                    .or_else(|| value["error"]["data"]["details"].as_str())
                    .or_else(|| value["error"]["message"].as_str())
                    .unwrap_or("");
                if err_str.contains("No LLM provider configured") || err_str.contains("ProviderNotConfiguredError") {
                    return Err("Hermes Agent has no inference provider configured. Run `hermes model` or set model.provider in ~/.hermes/config.yaml (e.g. 'openrouter'), then retry.".into());
                }
                if err_str.contains("No endpoints found that support tool use") {
                    return Err("The configured Hermes Agent model does not support tool use. Run `hermes model` to select a model that supports function calling, then retry.".into());
                }
                if err_str.contains("Key limit exceeded") {
                    return Err("Hermes Agent inference failed: API key quota or credit limit exceeded. Check your provider account credits/limits or choose a free model with `hermes model`.".into());
                }
                if err_str.contains("storage_unavailable") || value["error"]["code"] == -32000 {
                    return Err("Hermes Agent is not configured with a default model. Run `hermes model` or `hermes acp --setup` in a terminal (or set model.default in ~/.hermes/config.yaml), then retry.".into());
                }
            }
            // fx refuses initialize itself while signed out, with the
            // gateway sign-in guidance in a plain -32600 error.
            if self.config.provider == "fx"
                && value["error"]["code"] == -32600
                && value["error"]["message"].as_str().is_some_and(|m| m.contains("AI Gateway"))
            {
                return Err(super::fx::SIGN_IN.into());
            }
            // Antigravity answers -32000 for sign-in and for an exhausted quota
            // or rate limit. Reporting a limit surfaces the quota/reset notice
            // instead of asking for a login (and rotates any pooled account if
            // enabled), and wins over a missing-session retry quoting it.
            let limit = (self.config.provider == "antigravity")
                .then(|| super::limits::antigravity_rpc_limited(&value, super::limits::now_epoch_ms()))
                .flatten();
            if let Some(resets_at) = limit {
                step.events.push(self.limited_event(resets_at, None));
                step.failure = Some(format!(
                    "{}: {}",
                    self.config.provider,
                    rpc_error(&value, stage)
                ));
                return Ok(step);
            }
            // Check -32000 authentication errors BEFORE missing-session fallback
            // so an auth error mentioning "not found" is never misreported. agy
            // answers a resume of a missing session with -32000 as well: with no
            // sign-in word that is the missing session, and telling a signed-in
            // user to log in would never recover the thread.
            let missing_resume = self.config.provider == "antigravity"
                && value["id"] == 2
                && self.acp_resuming
                && acp_missing_session_error(&value)
                && !acp_sign_in_error(&value);
            if value["error"]["code"] == -32000
                || (grok && value["id"] == 7)
                || (self.config.provider == "cursor" && value["id"] == 7)
            {
                // OpenCode can open a session before the model's upstream provider
                // rejects the prompt for missing credentials (#391).
                if self.config.provider == "opencode"
                    && value["error"]["code"] == -32000
                    && value["id"] == 3
                    && self.phase == 1
                    && !self.remote_id.is_empty()
                {
                    if let Some(error) = self.opencode_prompt_auth_error() {
                        return Err(error);
                    }
                }
                if self.config.provider == "antigravity" && antigravity_context_error(&value) {
                    return Err(format!("{}: {}", self.config.provider, rpc_error(&value, stage)));
                }
                // The server's own words stay visible: an unexpected -32000 (an
                // unknown model, for instance) is then not hidden behind a login hint.
                if !missing_resume {
                    return Err(match self.config.provider.as_str() {
                        "antigravity" => format!("{ANTIGRAVITY_SIGN_IN} (The server said: {})", rpc_error(&value, stage)),
                        "github-copilot" => "GitHub Copilot CLI requires sign-in. Run `copilot login` in a terminal, then retry.".into(),
                        "grok" => GROK_SIGN_IN.into(),
                        "commandcode" => super::commandcode::SIGN_IN.into(),
                        "cline" => super::cline::SIGN_IN.into(),
                        "kilo" => super::kilo::SIGN_IN.into(),
                        "goose" => super::goose::SIGN_IN.into(),
                        "qwen" => super::qwen::SIGN_IN.into(),
                        "letta" => super::letta::SIGN_IN.into(),
                        "fx" => super::fx::SIGN_IN.into(),
                        "devin" => super::devin::SIGN_IN.into(),
                        "cursor" => super::cursor::SIGN_IN.into(),
                        other => format!("{other} requires authentication. Sign in using its own CLI or official extension, then retry."),
                    });
                }
            }
            if value["id"] == 2 && self.acp_resuming && acp_missing_session_error(&value) {
                if self.acp_can_load && !self.acp_load_fallback_tried {
                    self.acp_load_fallback_tried = true;
                    self.acp_config = Value::Null;
                    self.acp_context_window = None;
                    self.acp_pending_phase0_usage = None;
                    self.acp_saw_any_usage_update = false;
                    self.early_kimi_commands = None;
                    let params = self.acp_resume_params.take().unwrap_or_else(|| {
                        json!({
                            "cwd": launch::external_path(&self.config.cwd),
                            "mcpServers": self.mcp_server.iter().collect::<Vec<_>>(),
                            "sessionId": self.remote_id,
                        })
                    });
                    step.write.push(json!({"jsonrpc":"2.0","id":2,"method":"session/load","params":params}));
                    self.acp_startup_status(&mut step);
                    return Ok(step);
                }
                if !self.acp_fresh_fallback_tried {
                    if self.config.no_fresh_resume_fallback {
                        // Account-pool rotation already rewrote the prompt as a resume.
                        // An empty session/new would treat that text as a new task.
                        self.acp_pending_phase0_usage = None;
                    } else {
                        self.acp_fresh_fallback_tried = true;
                        self.acp_resuming = false;
                        self.remote_id.clear();
                        self.config.resume_id = None;
                        self.acp_resume_params = None;
                        self.acp_config = Value::Null;
                        self.acp_context_window = None;
                        self.acp_pending_phase0_usage = None;
                        self.acp_saw_any_usage_update = false;
                        self.early_kimi_commands = None;
                        step.events.push(self.event(
                            "note",
                            "Saved session could not be resumed; started a fresh session.",
                            None,
                        ));
                        step.write.push(json!({
                            "jsonrpc": "2.0",
                            "id": 2,
                            "method": "session/new",
                            "params": {
                                "cwd": launch::external_path(&self.config.cwd),
                                "mcpServers": self.mcp_server.iter().collect::<Vec<_>>(),
                            }
                        }));
                        self.acp_startup_status(&mut step);
                        return Ok(step);
                    }
                }
            }
            return Err(format!("{}: {}", self.config.provider, rpc_error(&value, stage)));
        }
        if grok {
            self.grok_observe(&value, &mut step);
        }
        if let Some(id) = value["id"]
            .as_u64()
            .filter(|_| value.get("result").is_some())
        {
            let result = &value["result"];
            match id {
                1 => {
                    if self.config.provider == "deepseek" && !self.remote_id.is_empty() {
                        match super::deepseek::saved_session(&self.remote_id, &self.config.mode) {
                            Some(id) => self.remote_id = id,
                            None => {
                                self.remote_id.clear();
                                step.events.push(self.event("status", "Approval mode changed: starting a fresh DeepSeek session", None));
                            }
                        }
                    }
                    if result["protocolVersion"] != 1 {
                        return Err("This harness does not support ACP protocol v1.".into());
                    }
                    let capabilities = &result["agentCapabilities"];
                    self.acp_can_load = capabilities["loadSession"] == true
                        || session_capability(capabilities, "load");
                    self.acp_can_close = session_capability(capabilities, "close");
                    self.acp_resuming = false;
                    self.acp_load_fallback_tried = false;
                    self.acp_fresh_fallback_tried = false;
                    self.acp_resume_params = None;
                    if !self.image_blocks.is_empty()
                        && capabilities["promptCapabilities"]["image"] != true
                    {
                        return Err(if grok {
                            "Grok Build does not accept images yet. Remove them and describe what they show.".into()
                        } else {
                            "This harness does not advertise image input. Remove the images or update the harness.".into()
                        });
                    }
                    if self.mcp_server.is_some()
                        && capabilities["mcpCapabilities"]["http"] != true
                        && !super::vibe::supports_unadvertised_http_mcp(
                            self.config.provider.as_str(),
                            result,
                        )
                    {
                        if self.mcp_required {
                            return Err("This harness does not advertise HTTP MCP support required for PandaCode tools. Update its ACP server.".into());
                        }
                        // Title suggestions and host tools are optional capabilities.
                        // Older ACP agents or harnesses without HTTP MCP can continue
                        // normally using the local fallback.
                        self.mcp_server = None;
                        self.mcp_tool_names.clear();
                    }
                    let mut params = json!({"cwd":launch::external_path(&self.config.cwd),"mcpServers":self.acp_mcp_servers()});
                    let method = if self.remote_id.is_empty() {
                        "session/new"
                    } else {
                        params["sessionId"] = json!(self.remote_id);
                        if session_capability(capabilities, "resume") {
                            self.acp_resuming = true;
                            self.acp_resume_params = Some(params.clone());
                            "session/resume"
                        } else if self.acp_can_load {
                            self.acp_resuming = true;
                            self.acp_load_fallback_tried = true;
                            "session/load"
                        } else {
                            return Err("This ACP server cannot resume saved tasks. Update the server or start a new task.".into());
                        }
                    };
                    let session = json!({"jsonrpc":"2.0","id":2,"method":method,"params":params});
                    if grok {
                        // Grok Build wants an explicit authenticate before any session call,
                        // even with cached credentials. No cached method means no sign-in.
                        let method = cached_auth_method(result).ok_or(GROK_SIGN_IN)?;
                        self.acp_pending_session = Some(session);
                        step.write.push(json!({"jsonrpc":"2.0","id":7,"method":"authenticate","params":{"methodId":method}}));
                    } else if let Some(method) = super::cursor::login_method(self.config.provider.as_str(), result) {
                        // Cursor's documented flow is initialize, then authenticate
                        // with the advertised cursor_login method, then the session.
                        self.acp_pending_session = Some(session);
                        step.write.push(json!({"jsonrpc":"2.0","id":7,"method":"authenticate","params":{"methodId":method}}));
                    } else {
                        step.write.push(session);
                    }
                }
                7 => {
                    if let Some(session) = self.acp_pending_session.take() {
                        step.write.push(session);
                    }
                }
                2 => {
                    self.acp_resuming = false;
                    self.acp_resume_params = None;
                    let returned = field(result, "sessionId");
                    if !returned.is_empty() && returned.len() <= 256 {
                        self.remote_id = returned.into();
                    }
                    if self.remote_id.is_empty() {
                        return Err("ACP did not return a session ID".into());
                    }
                    self.flush_pending_phase0_usage(&mut step);
                    self.acp_merge_config(result);
                    if let Some(bytes) = self.early_kimi_commands.take() {
                        if let Ok(frame) = serde_json::from_slice::<Value>(&bytes) {
                            if frame["params"]["sessionId"] == self.remote_id {
                                self.commands_changed(&frame, &mut step);
                            }
                        }
                    }
                    let saved = if self.config.provider == "deepseek" {
                        super::deepseek::resume_id(&self.remote_id, &self.config.mode)
                    } else {
                        self.remote_id.clone()
                    };
                    step.events.push(self.event("session", saved, None));
                    self.acp_mode(&mut step)?;
                }
                4 => {
                    self.acp_update_config(result);
                    if self.config.provider == "github-copilot" {
                        self.acp_copilot_permissions(&mut step)?;
                    } else {
                        self.acp_model(&mut step)?;
                    }
                }
                8 if self.config.provider == "github-copilot" => {
                    self.acp_update_config(result);
                    self.acp_model(&mut step)?;
                }
                5 => {
                    // A previous model's window must not bleed into the model just selected.
                    self.acp_context_window = None;
                    self.acp_update_config(result);
                    self.acp_effort(&mut step)?;
                }
                6 => self.kimi_prompt(&mut step),
                3 => {
                    if let Some(total) = result["_meta"]["totalTokens"].as_u64().filter(|_| grok) {
                        let window = self.grok_context_window();
                        self.usage(total, window, &mut step);
                    } else if self.config.provider == "antigravity" && !self.acp_saw_usage_update {
                        // Only Antigravity's turn-end `usage` was recorded as window
                        // occupancy; other agents report a per-call sum, which would
                        // make their meter jump at each turn end.
                        let usage = &result["usage"];
                        let used = usage["inputTokens"].as_u64().or_else(|| {
                            (!self.acp_saw_any_usage_update)
                                .then(|| usage["totalTokens"].as_u64())
                                .flatten()
                        });
                        if let Some(used) = used {
                            let window = usage["contextWindow"]
                                .as_u64()
                                .filter(|&n| n > 0 && n <= 1_000_000_000)
                                .or(self.acp_context_window);
                            self.usage(used, window, &mut step);
                        }
                    }
                    self.acp_turn_end(result, &mut step)?;
                }
                _ => {}
            }
            self.acp_startup_status(&mut step);
            return Ok(step);
        }
        if !self.remote_id.is_empty()
            && value["method"] == "session/update"
            && value["params"]["sessionId"] == self.remote_id
            && value["params"]["update"]["sessionUpdate"] == "config_option_update"
        {
            self.acp_update_config(&value["params"]["update"]);
        }
        if self.config.provider == "devin" && super::devin::subagent_usage(&value) {
            return Ok(step);
        }
        if self.config.provider == "cursor" && self.cursor_request(&value, &mut step) {
            return Ok(step);
        }
        if value["method"] == "session/request_permission" {
            if value["params"]["sessionId"]
                .as_str()
                .is_some_and(|id| id != self.remote_id)
            {
                step.write.push(json!({"jsonrpc":"2.0","id":value["id"],"result":{"outcome":{"outcome":"cancelled"}}}));
                return Ok(step);
            }
            if self.allow_pandacode_tools(&value, &mut step) {
                return Ok(step);
            }
            // ACP modes aren't universally approval policies. Keep user prompts
            // intact unless Full access, or Auto edits for an explicit edit call.
            let options = value["params"]["options"].as_array();
            let one_allow = options.is_some_and(|values| {
                values
                    .iter()
                    .filter(|entry| entry["kind"] == "allow_once")
                    .count()
                    == 1
            });
            let structured_question = options.is_some_and(|options| {
                options.iter().any(|option| {
                    field(option, "optionId")
                        .strip_prefix('q')
                        .and_then(|id| id.split_once("_opt_"))
                        .is_some_and(|(number, _)| number.parse::<usize>().is_ok())
                })
            });
            // Command Code asks to leave plan mode with two `allow_once` options, which
            // the question heuristic below would otherwise cancel before it is shown.
            if self.config.provider == "commandcode"
                && super::commandcode::is_plan_exit_prompt(&value)
            {
                if super::commandcode::is_plan_approval(&value) {
                    self.approval_with_prefix(
                        value,
                        "Approve exiting Plan mode and enabling auto-accept edits?".into(),
                        super::PLAN_EXIT_APPROVAL_PREFIX,
                        &mut step,
                    );
                } else {
                    step.write.push(json!({"jsonrpc":"2.0","id":value["id"],"result":{"outcome":{"outcome":"cancelled"}}}));
                }
                return Ok(step);
            }
            // As for Claude: a registered self-scoped host tool can't touch the checkout.
            if one_allow
                && !structured_question
                && self.self_scoped_mcp_tool(&value["params"]["toolCall"]).is_some()
            {
                let allow = options
                    .unwrap()
                    .iter()
                    .find(|entry| entry["kind"] == "allow_once")
                    .unwrap();
                step.write.push(json!({"jsonrpc":"2.0","id":value["id"],"result":{"outcome":{"outcome":"selected","optionId":allow["optionId"]}}}));
                return Ok(step);
            }
            let deepseek = self.config.provider == "deepseek";
            let copilot = self.config.provider == "github-copilot";
            let policy: Option<fn(&str, &str) -> Option<&'static str>> = match self.config.provider.as_str() {
                "kilo" => Some(super::kilo::permission),
                "goose" => Some(super::goose::permission),
                "qwen" => Some(super::qwen::permission),
                "letta" => Some(super::letta::permission),
                "fx" => Some(super::fx::permission),
                "cursor" => Some(super::cursor::permission),
                _ => None,
            };
            if let Some(policy) = policy {
                let tool = &value["params"]["toolCall"];
                // A locked PandaOS install run never answers Allow for the user: the harness's own
                // tool kind is unverified, so even a "read" reaches the one-time prompt.
                let wanted = policy(&self.config.mode, field(tool, "kind")).filter(|wanted| self.install.is_none() || *wanted != "allow_once");
                if let Some(wanted) = wanted {
                    let selected = options.and_then(|values| values.iter().find(|entry| entry["kind"] == wanted));
                    let outcome = match selected {
                        Some(selected) => json!({"outcome":"selected","optionId":selected["optionId"]}),
                        None => json!({"outcome":"cancelled"}),
                    };
                    if wanted == "reject_once" {
                        let title = model_text(tool["title"].as_str(), "a state-changing action", 200);
                        step.events.push(self.event("status", format!("Plan mode declined: {title}"), None));
                    }
                    step.write.push(json!({"jsonrpc":"2.0","id":value["id"],"result":{"outcome":outcome}}));
                    return Ok(step);
                }
            }
            if deepseek && self.config.mode == "plan" {
                // dsh runs read-only here and asks only to escalate past it.
                if let Some(selected) = options.and_then(|values| values.iter().find(|entry| entry["kind"] == "reject_once")) {
                    let name = self.tools.get(field(&value["params"]["toolCall"], "toolCallId")).map_or("a state-changing action", |tool| tool.name.as_str());
                    step.events.push(self.event("status", format!("Plan mode declined: {}", model_text(Some(name), "a state-changing action", 200)), None));
                    step.write.push(json!({"jsonrpc":"2.0","id":value["id"],"result":{"outcome":{"outcome":"selected","optionId":selected["optionId"]}}}));
                    return Ok(step);
                }
            }
            if grok && self.config.mode == "plan" {
                let tool = &value["params"]["toolCall"];
                let wanted = if grok_read_only(tool) { "allow_once" } else { "reject_once" };
                let choice = options.and_then(|values| values.iter().find(|entry| entry["kind"] == wanted));
                if let Some(selected) = choice {
                    if wanted == "reject_once" {
                        let title = model_text(tool["title"].as_str(), "a state-changing action", 200);
                        step.events.push(self.event("status", format!("Plan mode declined: {title}"), None));
                    }
                    step.write.push(json!({"jsonrpc":"2.0","id":value["id"],"result":{"outcome":{"outcome":"selected","optionId":selected["optionId"]}}}));
                    return Ok(step);
                }
            }
            // Read, search and fetch requests keep the ordinary approval path, as in Standard mode.
            if copilot
                && self.config.mode == "plan"
                && !matches!(field(&value["params"]["toolCall"], "kind"), "read" | "search" | "fetch")
            {
                let tool = &value["params"]["toolCall"];
                let kind = field(tool, "kind");
                let read_only = kind == "think";
                let wanted = if read_only {
                    "allow_once"
                } else {
                    "reject_once"
                };
                let choice =
                    options.and_then(|values| values.iter().find(|entry| entry["kind"] == wanted));
                if let Some(selected) = choice {
                    if !read_only {
                        let title =
                            model_text(tool["title"].as_str(), "a state-changing action", 200);
                        step.events.push(self.event(
                            "status",
                            format!("Plan mode declined: {title}"),
                            None,
                        ));
                    }
                    step.write.push(json!({"jsonrpc":"2.0","id":value["id"],"result":{"outcome":{"outcome":"selected","optionId":selected["optionId"]}}}));
                } else {
                    // A Plan task must not turn an unrecognized ACP permission
                    // request into a user-overridable write approval.
                    step.write.push(json!({"jsonrpc":"2.0","id":value["id"],"result":{"outcome":{"outcome":"cancelled"}}}));
                }
                return Ok(step);
            }
            if self.config.provider == "hermes" && self.config.mode == "plan" {
                let tool = &value["params"]["toolCall"];
                let kind = field(tool, "kind");
                let read_only = matches!(kind, "read" | "search" | "fetch" | "think");
                let wanted = if read_only { "allow_once" } else { "reject_once" };
                let choice = options.and_then(|values| values.iter().find(|entry| entry["kind"] == wanted));
                if let Some(selected) = choice {
                    if wanted == "reject_once" {
                        let title = model_text(tool["title"].as_str().or_else(|| self.tools.get(field(tool, "toolCallId")).map(|t| t.name.as_str())), "a state-changing action", 200);
                        step.events.push(self.event("status", format!("Plan mode declined: {title}"), None));
                    }
                    step.write.push(json!({"jsonrpc":"2.0","id":value["id"],"result":{"outcome":{"outcome":"selected","optionId":selected["optionId"]}}}));
                    return Ok(step);
                }
            }
            if self.config.provider == "devin" {
                return self.devin_permission(value, step);
            }
            if self.config.provider == "cline" {
                let tool = &value["params"]["toolCall"];
                let wanted = super::cline::permission(&self.config.mode, field(tool, "kind")).filter(|wanted| self.install.is_none() || *wanted != "allow_once");
                if let Some(selected) = wanted.and_then(|wanted| options.and_then(|values| values.iter().find(|entry| entry["kind"] == wanted))) {
                    if selected["kind"] == "reject_once" {
                        let title = model_text(tool["title"].as_str(), "a file change", 200);
                        step.events.push(self.event("status", format!("Plan mode declined: {title}"), None));
                    }
                    step.write.push(json!({"jsonrpc":"2.0","id":value["id"],"result":{"outcome":{"outcome":"selected","optionId":selected["optionId"]}}}));
                    return Ok(step);
                }
            }
            if self.plan_fallback {
                // The harness runs in its own mode, so PandaCode enforces the
                // plan rules itself: reads pass, anything else is declined.
                let tool = &value["params"]["toolCall"];
                let read_only = matches!(field(tool, "kind"), "read" | "search" | "fetch" | "think");
                let wanted = if read_only { "allow_once" } else { "reject_once" };
                let choice = options.and_then(|values| values.iter().find(|entry| entry["kind"] == wanted));
                if let Some(selected) = choice {
                    if !read_only {
                        let title = model_text(tool["title"].as_str().or_else(|| self.tools.get(field(tool, "toolCallId")).map(|t| t.name.as_str())), "a state-changing action", 200);
                        step.events.push(self.event("status", format!("Plan mode declined: {title}"), None));
                    }
                    step.write.push(json!({"jsonrpc":"2.0","id":value["id"],"result":{"outcome":{"outcome":"selected","optionId":selected["optionId"]}}}));
                    return Ok(step);
                }
                if !read_only {
                    // A plan task must not turn an unrecognized ACP permission
                    // request into a user-overridable write approval.
                    step.write.push(json!({"jsonrpc":"2.0","id":value["id"],"result":{"outcome":{"outcome":"cancelled"}}}));
                    return Ok(step);
                }
                // Read, search and fetch requests keep the ordinary approval
                // path, as in Standard mode.
            }
            let edit = value["params"]["toolCall"]["kind"] == "edit"
                || (deepseek
                    && self.tools.get(field(&value["params"]["toolCall"], "toolCallId"))
                        .is_some_and(|tool| DEEPSEEK_EDIT_TOOLS.contains(&tool.name.as_str())));
            let auto = self.config.mode == "full" || (self.config.mode == "auto" && edit);
            // More than one one-time allow reads as a question in every mode, Full
            // access included: never guess between grants.
            if auto && one_allow && !structured_question {
                let selected = options
                    .unwrap()
                    .iter()
                    .find(|entry| entry["kind"] == "allow_once")
                    .unwrap();
                step.write.push(json!({"jsonrpc":"2.0","id":value["id"],"result":{"outcome":{"outcome":"selected","optionId":selected["optionId"]}}}));
                return Ok(step);
            }
        }
        // ACP's streaming text, tools, usage, cancel, and interactive approvals
        // share the same schema as Kimi, without Kimi's initialization rules.
        // Provider observations gathered above lead the shared step.
        let mut inner = self.kimi(value)?;
        if step.events.is_empty() && step.write.is_empty() {
            return Ok(inner);
        }
        step.events.append(&mut inner.events);
        step.write.append(&mut inner.write);
        step.calls.append(&mut inner.calls);
        step.goal_acknowledgements.append(&mut inner.goal_acknowledgements);
        step.done |= inner.done;
        step.failure = step.failure.or(inner.failure);
        Ok(step)
    }
    fn self_scoped_mcp_tool<'a>(&self, tool_call: &'a Value) -> Option<&'a str> {
        // Auto-approval is only for the two harnesses whose MCP titles we can verify.
        // Every other ACP agent keeps the normal permission prompt.
        // Cline injects the host through its private settings file, so `mcp_server`
        // stays empty while `mcp_tool_names` still lists the tools registered for this run.
        // Antigravity only auto-approves while that ACP server is attached.
        let tool_call_id = field(tool_call, "toolCallId");
        if tool_call_id.is_empty()
            || self.non_mcp_tools.contains(tool_call_id)
            || self.non_mcp_tools.contains(&limited(tool_call_id, 256))
        {
            return None;
        }
        if !matches!(field(tool_call, "kind"), "" | "other") {
            return None;
        }
        // A tool call that names filesystem locations is not a self-scoped host tool.
        // Only an absent, null or empty `locations` qualifies: any other value fails closed.
        let locations = &tool_call["locations"];
        if !locations.is_null() && !locations.as_array().is_some_and(Vec::is_empty) {
            return None;
        }
        let title = field(tool_call, "title");
        let candidate = match self.config.provider.as_str() {
            "cline" => super::cline::host_tool(title)?,
            "antigravity" => {
                self.mcp_server.as_ref()?;
                let trimmed = title.trim();
                trimmed
                    .strip_prefix("mcp__pandacode_architect__")
                    .or_else(|| trimmed.strip_prefix("mcp_pandacode_architect_"))?
            }
            _ => return None,
        };
        (super::self_scoped_host_tool(candidate) && self.mcp_tool_names.contains(candidate))
            .then_some(candidate)
    }

    fn acp_merge_config(&mut self, result: &Value) {
        if let Some(incoming) = result.as_object() {
            if !self.acp_config.is_object() {
                self.acp_config = json!({});
            }
            let target = self.acp_config.as_object_mut().unwrap();
            for (key, value) in incoming {
                if value.is_null() {
                    continue;
                }
                if key == "configOptions" {
                    let Some(items) = value.as_array() else {
                        continue;
                    };
                    if items.is_empty()
                        && target
                            .get("configOptions")
                            .and_then(Value::as_array)
                            .is_some_and(|existing| !existing.is_empty())
                    {
                        continue;
                    }
                }
                target.insert(key.clone(), value.clone());
            }
        } else if !self.acp_config.is_object() {
            self.acp_config = result.clone();
        }
    }

    fn acp_update_config(&mut self, result: &Value) {
        if let Some(items) = result["configOptions"].as_array() {
            if items.is_empty()
                && self.acp_config["configOptions"]
                    .as_array()
                    .is_some_and(|existing| !existing.is_empty())
            {
                return;
            }
            if !self.acp_config.is_object() {
                self.acp_config = json!({});
            }
            self.acp_config["configOptions"] = result["configOptions"].clone();
        }
    }

    fn acp_startup_status(&mut self, step: &mut Step) {
        let label = step.write.iter().find_map(|request| match field(request, "method") {
            "authenticate" => Some("Checking harness sign-in"),
            "session/new" => Some("Opening session"),
            "session/load" | "session/resume" => Some("Restoring session"),
            "session/set_mode" => Some("Applying task mode"),
            "session/set_model" => Some("Applying model settings"),
            "session/set_config_option" => Some(match request["id"].as_u64() {
                Some(4) => "Applying task mode",
                Some(6) => "Applying reasoning settings",
                _ => "Applying model settings",
            }),
            "session/prompt" => Some("Waiting for response"),
            _ => None,
        });
        if label == Some("Waiting for response") {
            if let Some(note) = self.mode_note.take() {
                step.events.push(self.event("status", note, None));
                return;
            }
        }
        if let Some(label) = label { step.events.push(self.event("status", label, None)); }
    }
    /// Grok Build annotates every frame with the context it currently holds and
    /// reports model switches on its own notification channel.
    fn grok_observe(&mut self, value: &Value, step: &mut Step) {
        let params = &value["params"];
        if params["sessionId"] != self.remote_id || self.remote_id.is_empty() {
            return;
        }
        if value["method"] == "session/update" {
            if let Some(total) = value["_meta"]["totalTokens"].as_u64() {
                if total != self.grok_context_used {
                    self.grok_context_used = total;
                    let window = self.grok_context_window();
                    self.usage(total, window, step);
                }
            }
            match field(&params["update"], "sessionUpdate") {
                "agent_thought_chunk" if !self.grok_reasoning => {
                    self.grok_reasoning = true;
                    step.events.push(self.event("status", "Reasoning", None));
                }
                "agent_message_chunk" | "tool_call" => self.grok_reasoning = false,
                _ => {}
            }
        } else if value["method"] == "_x.ai/session_notification"
            && params["update"]["sessionUpdate"] == "model_changed"
        {
            let model = field(&params["update"], "model_id");
            if valid_model_id(model) {
                self.active_model = model.into();
            }
        }
    }
    fn grok_context_window(&self) -> Option<u64> {
        let models = &self.acp_config["models"];
        let current = if self.active_model.is_empty() || self.active_model == "default" {
            field(models, "currentModelId")
        } else {
            self.active_model.as_str()
        };
        models["availableModels"]
            .as_array()?
            .iter()
            .find(|model| model["modelId"] == current)
            .and_then(|model| model["_meta"]["totalContextTokens"].as_u64())
    }
    fn acp_mode(&mut self, step: &mut Step) -> Result<(), String> {
        if matches!(self.config.provider.as_str(), "grok" | "deepseek") {
            // No session modes over ACP; plan mode lives in the permission policy.
            return self.acp_model(step);
        }
        let candidates: &[&str] = if self.config.provider == "commandcode" {
            // Command Code's ACP modes are its permission modes, so each PandaCode
            // choice has exactly one, and a missing one must not widen access.
            &[super::commandcode::mode_id(&self.config.mode)]
        } else if self.config.provider == "kilo" {
            &[super::kilo::mode_id(&self.config.mode)]
        } else if self.config.provider == "goose" {
            &[super::goose::mode_id(&self.config.mode)]
        } else if self.config.provider == "qwen" {
            &[super::qwen::mode_id(&self.config.mode)]
        } else if self.config.provider == "letta" {
            &[super::letta::mode_id(&self.config.mode)]
        } else if self.config.provider == "fx" {
            &[super::fx::mode_id(&self.config.mode)]
        } else if self.config.provider == "devin" {
            &[super::devin::mode_id(&self.config.mode)]
        } else if self.config.provider == "cursor" {
            &[super::cursor::mode_id(&self.config.mode)]
        } else if self.config.provider == "vibe" {
            &[super::vibe::mode_id(&self.config.mode)
                .ok_or("Mistral Vibe does not yet support this task mode in PandaCode.")?]
        } else if self.config.provider == "hermes" {
            match self.config.mode.as_str() {
                "auto" => &["accept_edits", "default"],
                "full" => &["dont_ask", "default"],
                _ => &["default"],
            }
        } else if self.config.provider == "cline" {
            // Cline has Plan and Act; approvals ride on permission requests.
            &[if self.config.mode == "plan" { "plan" } else { "act" }]
        } else if self.config.provider == "github-copilot" {
            let suffix = if self.config.mode == "plan" {
                "#plan"
            } else {
                "#agent"
            };
            if let Some(option) = options(&self.acp_config, "mode") {
                let mode_choices = choices(option);
                let found = mode_choices
                    .iter()
                    .find(|entry| field(entry, "value").ends_with(suffix));
                let Some(found) = found else {
                    return Err("GitHub Copilot CLI does not advertise the selected task mode. Update Copilot CLI, then refresh.".into());
                };
                step.write.push(choice_request(
                    &self.remote_id,
                    4,
                    option,
                    field(found, "value"),
                )?);
                return Ok(());
            }
            let Some(mode) = self.acp_config["modes"]["availableModes"]
                .as_array()
                .and_then(|modes| {
                    modes
                        .iter()
                        .find(|mode| field(mode, "id").ends_with(suffix))
                })
            else {
                return Err("GitHub Copilot CLI does not advertise the selected task mode. Update Copilot CLI, then refresh.".into());
            };
            step.write.push(json!({"jsonrpc":"2.0","id":4,"method":"session/set_mode","params":{"sessionId":self.remote_id,"modeId":mode["id"]}}));
            return Ok(());
        } else if self.config.provider == "opencode" {
            if self.config.mode == "plan" {
                &["plan"]
            } else {
                &["build"]
            }
        } else if self.config.provider == "antigravity" {
            match self.config.mode.as_str() {
                "plan" => &["plan", "planning"],
                "auto" => &["accept-edits", "default"],
                "full" => &["auto", "default"],
                _ => &["default"],
            }
        } else if self.config.mode == "plan" {
            &["plan", "planning"]
        } else {
            &["default", "ask", "code"]
        };
        // On these harnesses the ACP mode is the approval policy, so a missing
        // one must fail the run rather than silently widen access.
        let permission_modes = matches!(
            self.config.provider.as_str(),
            "opencode" | "kilo" | "goose" | "qwen" | "letta" | "fx" | "commandcode" | "cline" | "devin" | "cursor" | "antigravity" | "vibe"
        );
        if let Some(option) = options(&self.acp_config, "mode") {
            let found = candidates
                .iter()
                .find(|id| choices(option).iter().any(|entry| entry["value"] == **id));
            if let Some(id) = found {
                if self.unchanged(option, id) {
                    return self.acp_model(step);
                }
                step.write
                    .push(choice_request(&self.remote_id, 4, option, id)?);
                return Ok(());
            }
            if permission_modes {
                return Err(mode_unadvertised(&self.config.provider));
            }
            self.mode_fallback()?;
        } else if let Some(modes) = self.acp_config["modes"]["availableModes"].as_array() {
            if let Some(mode) = candidates
                .iter()
                .find_map(|id| modes.iter().find(|mode| mode["id"] == *id))
            {
                step.write.push(json!({"jsonrpc":"2.0","id":4,"method":"session/set_mode","params":{"sessionId":self.remote_id,"modeId":mode["id"]}}));
                return Ok(());
            }
            if permission_modes {
                return Err(mode_unadvertised(&self.config.provider));
            }
            self.mode_fallback()?;
        } else if self.config.mode == "plan"
            || matches!(
                self.config.provider.as_str(),
                "kilo" | "goose" | "qwen" | "letta" | "fx" | "devin" | "cursor" | "antigravity" | "vibe"
            )
        {
            // With no mode information at all (a bare resumed session, for
            // instance) the run still fails rather than guess.
            return Err(if matches!(
                self.config.provider.as_str(),
                "kilo" | "goose" | "qwen" | "letta" | "fx" | "devin" | "cursor" | "antigravity" | "vibe"
            ) {
                mode_unadvertised(&self.config.provider)
            } else {
                "This harness does not advertise a read-only planning mode.".to_owned()
            });
        }
        self.acp_model(step)
    }
    /// A generic harness without the selected mode keeps running in its own
    /// mode, with a note naming that mode instead of a failed session (#269).
    /// It never runs in a mode that approves more than the task allows, and a
    /// plan task keeps its read-only rules on PandaCode's side.
    fn mode_fallback(&mut self) -> Result<(), String> {
        let (id, name) = match options(&self.acp_config, "mode") {
            Some(option) => {
                let id = field(option, "currentValue");
                (id, choices(option).into_iter().find(|entry| entry["value"] == id).map_or("", |entry| field(entry, "name")))
            }
            None => {
                let id = field(&self.acp_config["modes"], "currentModeId");
                let modes = self.acp_config["modes"]["availableModes"].as_array();
                (id, modes.and_then(|modes| modes.iter().find(|mode| mode["id"] == id)).map_or("", |mode| field(mode, "name")))
            }
        };
        let current = model_text(Some(if name.is_empty() { id } else { name }), "default", 80);
        let reach = mode_reach(&self.config.provider, id);
        let chosen = match self.config.mode.as_str() { "plan" => 0, "auto" => 2, "full" => 3, _ => 1 };
        let label = match chosen { 0 => "Plan", 2 => "Accept edits", 3 => "Full access", _ => "Standard" };
        if reach > chosen.max(1) {
            return Err(format!("This harness does not advertise a {label} mode, and its own mode ({current}) approves more than {label} allows."));
        }
        self.plan_fallback = chosen == 0;
        self.mode_note = match chosen {
            0 => Some(format!("This harness has no Plan mode; it runs in its {current} mode, and PandaCode asks for a plan and declines changes.")),
            1 => None,
            _ => Some(format!("This harness has no {label} mode; it runs in its {current} mode.")),
        };
        Ok(())
    }
    /// Devin, Cursor and Antigravity keep each setting on the session, so a run
    /// skips the round trip for any value it already has.
    fn unchanged(&self, option: &Value, value: &str) -> bool {
        matches!(self.config.provider.as_str(), "devin" | "cursor" | "antigravity")
            && option["currentValue"] == value
    }
    /// Devin's permission requests carry only the tool call ID and options, and
    /// several allow options grant standing access, so the generic path (which
    /// treats more than one allow as a question) does not apply.
    fn devin_permission(&mut self, value: Value, mut step: Step) -> Result<Step, String> {
        let plan_exit = super::devin::is_plan_exit(&value);
        // Full access answers only an unambiguous request: an `allow_once` option and no
        // other one-time allow to choose between (several read as a question, as elsewhere).
        let one_allow = value["params"]["options"].as_array().is_some_and(|options| {
            options.iter().any(|option| option["optionId"] == "allow_once")
                && options.iter().filter(|option| option["kind"] == "allow_once").count() == 1
        });
        if self.config.mode == "full" && one_allow && !plan_exit {
            step.write.push(super::devin::decision(&value, true));
            return Ok(step);
        }
        let tool = self.tools.get(field(&value["params"]["toolCall"], "toolCallId"));
        let label = super::devin::approval_label(&value, tool);
        self.approval(value, label, &mut step);
        Ok(step)
    }
    fn acp_copilot_permissions(&mut self, step: &mut Step) -> Result<(), String> {
        let option = options(&self.acp_config, "allow_all")
            .ok_or("GitHub Copilot CLI does not advertise the Allow All setting required for PandaCode permissions. Update Copilot CLI, then retry.")?;
        let wanted = if self.config.mode == "full" {
            "on"
        } else {
            "off"
        };
        step.write
            .push(choice_request(&self.remote_id, 8, option, wanted)?);
        Ok(())
    }
    fn acp_model(&mut self, step: &mut Step) -> Result<(), String> {
        if self.config.provider == "devin" && !self.image_blocks.is_empty() && super::devin::rejects_images(&self.acp_config, &self.config.model) {
            return Err("This Devin model does not accept images. Choose another model, or remove the images and describe them.".into());
        }
        if self.config.model.is_empty() || self.config.model == "default" {
            return self.acp_effort(step);
        }
        if let Some(option) = options(&self.acp_config, "model") {
            if self.unchanged(option, &self.config.model) {
                return self.acp_effort(step);
            }
            step.write.push(choice_request(
                &self.remote_id,
                5,
                option,
                &self.config.model,
            )?);
        } else {
            // Legacy ACP servers expose availableModels + session/set_model.
            if !self.acp_config["models"]["availableModels"]
                .as_array()
                .is_some_and(|models| {
                    models
                        .iter()
                        .any(|model| model["modelId"] == self.config.model)
                })
            {
                if self.config.provider == "grok" {
                    // A resumed Grok session may not re-advertise options; the
                    // launch flags already selected the model.
                    return self.acp_effort(step);
                }
                return Err(
                    "This harness does not advertise the selected model. Refresh the model list."
                        .into(),
                );
            }
            step.write.push(json!({"jsonrpc":"2.0","id":5,"method":"session/set_model","params":{"sessionId":self.remote_id,"modelId":self.config.model}}));
        }
        Ok(())
    }
    /// OpenCode can open a session before the model's upstream provider
    /// rejects the prompt for missing credentials (#391).
    fn opencode_prompt_auth_error(&self) -> Option<String> {
        let model_option = options(&self.acp_config, "model");
        // An explicit choice was acknowledged before prompting. For Default,
        // use the concrete model OpenCode reported for this session.
        let model = [
            Some(self.config.model.as_str()),
            model_option.and_then(|option| option["currentValue"].as_str()),
            self.acp_config["models"]["currentModelId"].as_str(),
        ]
        .into_iter()
        .flatten()
        .find(|id| *id != "default" && !id.trim().is_empty() && valid_model_id(id))?;
        let credentials = match model.split_once('/') {
            Some((provider, _)) if !provider.is_empty() => format!("Add {provider} credentials"),
            _ => "Add its provider's credentials".to_owned(),
        };
        let free_model = model_option
            .into_iter()
            .flat_map(choices)
            .filter_map(|entry| entry["value"].as_str())
            .find(|id| id.starts_with("opencode/") && id.ends_with("-free") && valid_model_id(id));
        let free_hint = free_model.map_or_else(
            || " OpenCode's free models need no key.".to_owned(),
            |id| format!(" OpenCode's free models need no key, for example \"{id}\"."),
        );
        Some(format!(
            "{} cannot use the selected model \"{model}\": {credentials} or choose another model.{free_hint}",
            self.config.provider
        ))
    }

    fn acp_effort(&mut self, step: &mut Step) -> Result<(), String> {
        if let Some(effort) = &self.config.reasoning_effort {
            let option = if self.config.provider == "cursor" {
                super::cursor::effort_option(&self.acp_config, Some(effort))
            } else {
                effort_option(&self.config.provider, &self.acp_config)
            };
            match option {
                Some(option) if self.unchanged(option, effort) => self.kimi_prompt(step),
                Some(option) => step
                    .write
                    .push(choice_request(&self.remote_id, 6, option, effort)?),
                // Grok and Cline take the effort as a launch flag.
                None if matches!(self.config.provider.as_str(), "grok" | "cline") => self.kimi_prompt(step),
                None => return Err(format!("This model {NO_ADJUSTABLE_EFFORT}. Choose harness settings.")),
            }
        } else {
            self.kimi_prompt(step);
        }
        Ok(())
    }
}

/// Grok Build lists its models, context sizes and reasoning efforts in the
/// `initialize` result, so discovery never has to create a session.
pub(super) async fn grok_models(path: &Path) -> Result<Vec<ModelInfo>, String> {
    let mut command = super::provider_command("grok", path)?;
    command.args(["--no-auto-update", "agent", "stdio"]);
    let capabilities = handshake(command, &std::env::temp_dir()).await?;
    let models = parse_grok_models(&capabilities["_meta"]["modelState"]);
    if models.len() > 1 {
        return Ok(models);
    }
    let mut command = super::provider_command("grok", path)?;
    command.args(["--no-auto-update", "agent", "stdio"]);
    let (metadata, _) = inspect_with(command, &std::env::temp_dir(), false, true).await?;
    Ok(parse_models_for("grok", &metadata))
}

pub(super) fn parse_grok_models(state: &Value) -> Vec<ModelInfo> {
    let mut models = vec![ModelInfo::default_choice()];
    for entry in state["availableModels"].as_array().into_iter().flatten().take(MODEL_CATALOG_LIMIT) {
        let id = field(entry, "modelId");
        if !valid_model_id(id) {
            continue;
        }
        let meta = &entry["_meta"];
        let mut efforts: Vec<ReasoningEffortInfo> = meta["reasoningEfforts"]
            .as_array()
            .into_iter()
            .flatten()
            .take(16)
            .filter_map(|choice| {
                let id = choice["id"].as_str().or_else(|| choice["value"].as_str())?;
                super::validate_reasoning_effort("grok", Some(id)).ok()?;
                Some(ReasoningEffortInfo {
                    id: id.into(),
                    name: model_text(choice["label"].as_str().or_else(|| choice["name"].as_str()), id, 80),
                    description: model_text(choice["description"].as_str(), "", 500),
                })
            })
            .collect();
        // Grok lists efforts strongest first; the slider reads least to most, like the other harnesses.
        let rank = |id: &str| ["low", "medium", "high", "xhigh"].iter().position(|known| *known == id).unwrap_or(usize::MAX);
        efforts.sort_by_key(|effort| rank(&effort.id));
        let default_effort = meta["reasoningEfforts"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|choice| choice["default"] == true)
            .and_then(|choice| choice["id"].as_str().or_else(|| choice["value"].as_str()))
            .or_else(|| meta["reasoningEffort"].as_str())
            .filter(|id| efforts.iter().any(|effort| effort.id == *id))
            .map(str::to_owned);
        models.push(ModelInfo {
            speed_tiers: Vec::new(),
            id: id.into(),
            name: model_text(entry["name"].as_str(), id, 160),
            description: model_text(entry["description"].as_str(), "", 500),
            reasoning_efforts: efforts,
            default_reasoning_effort: default_effort,
            context_window: meta["totalContextTokens"].as_u64().filter(|value| *value > 0 && *value <= 1_000_000_000),
        });
    }
    models
}

/// Send `initialize` alone and return its result; the process is then stopped.
pub(crate) async fn handshake(command: Command, cwd: &Path) -> Result<Value, String> {
    let mut pipe = Pipe::spawn(command, cwd, DISCOVERY_STARTUP)
        .map_err(|_| "Could not start ACP metadata discovery")?;
    let result = async {
        pipe.send(&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"clientCapabilities":{},"clientInfo":{"name":"pandacode","version":"0.1.0"}}})).await.map_err(|_| transport_error(&pipe, "initialize"))?;
        loop {
            let frame = pipe.read().await.map_err(|_| transport_error(&pipe, "initialize"))?;
            if frame.get("method").is_some() && frame.get("id").is_some() {
                pipe.send(&json!({"jsonrpc":"2.0","id":frame["id"],"error":{"code":-32601,"message":"Metadata discovery does not execute requests"}})).await.map_err(|_| transport_error(&pipe, "initialize"))?;
            } else if frame["id"] == 1 {
                if frame.get("error").is_some() { return Err(rpc_error(&frame, "initialize")); }
                if frame["result"]["protocolVersion"] != 1 { return Err("This harness does not support ACP protocol v1.".into()); }
                return Ok(frame["result"].clone());
            }
        }
    }.await;
    pipe.finish().await;
    result.map_err(|error| super::diagnostics::failure(&error, pipe.diagnostic()))
}

/// Private empty working directory for ACP metadata discovery so servers never
/// scan or write into the shared system temp folder; removed on drop.
struct ScratchDir(PathBuf);
impl ScratchDir {
    fn new(prefix: &str) -> Result<Self, String> {
        let parent = crate::secret_store::dir()
            .ok_or("Could not create ACP scratch directory: secret store is not ready")?
            .join(super::AGENT_TEMP_DIR);
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder
            .create(&parent)
            .map_err(|e| format!("Could not create ACP scratch directory: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| format!("Could not create ACP scratch directory: {e}"))?;
        }
        super::AgentTemp::sweep_once(&parent);
        let dir = parent.join(format!("pandacode-{prefix}-{}", uuid::Uuid::new_v4()));
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut child = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut child, 0o700);
        child
            .create(&dir)
            .map_err(|e| format!("Could not create ACP scratch directory: {e}"))?;
        Ok(Self(dir))
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for ScratchDir {
    fn drop(&mut self) {
        let dir = std::mem::take(&mut self.0);
        if std::fs::remove_dir_all(&dir).is_ok() || !dir.exists() {
            return;
        }
        // Windows holds a killed process's files for a moment. Off the async workers.
        std::thread::spawn(move || {
            for _ in 0..5 {
                std::thread::sleep(Duration::from_secs(1));
                if std::fs::remove_dir_all(&dir).is_ok() || !dir.exists() {
                    return;
                }
            }
        });
    }
}

pub(super) async fn models(path: &Path) -> Result<Vec<ModelInfo>, String> {
    if let Some(models) = super::acp_catalog::get("antigravity", path) { return Ok(models); }
    let _refresh = super::acp_catalog::refresh_lock("antigravity", path).await;
    if let Some(models) = super::acp_catalog::get("antigravity", path) { return Ok(models); }
    let discovery = super::acp_catalog::begin("antigravity", path);
    let mut command = super::provider_command("antigravity", path)?;
    antigravity_args(&mut command);
    let _temp = super::AgentTemp::redirect(&mut command);
    let scratch = ScratchDir::new("acp-models")?;
    let (metadata, _) = inspect_antigravity(command, scratch.path(), false).await?;
    super::acp_catalog::store(discovery, &metadata);
    Ok(parse_models_for("antigravity", &metadata))
}
/// The Antigravity model list; only tests call it directly, discovery goes through `parse_models_for`.
#[cfg(test)]
pub(crate) fn parse_models(metadata: &Value) -> Vec<ModelInfo> {
    parse_models_for("antigravity", metadata)
}

pub(crate) fn parse_models_for(provider: &str, metadata: &Value) -> Vec<ModelInfo> {
    let mut models = vec![ModelInfo::default_choice()];
    let has_model_option = options(metadata, "model").is_some();
    if let Some(option) = options(metadata, "model") {
        for choice in choices(option) {
            let id = field(choice, "value");
            if !valid_model_id(id) {
                continue;
            }
            models.push(ModelInfo {
                speed_tiers: Vec::new(),
                id: id.into(),
                name: model_text(choice["name"].as_str(), id, 160),
                description: model_text(choice["description"].as_str(), "", 500),
                reasoning_efforts: Vec::new(),
                default_reasoning_effort: None,
                context_window: None,
            });
        }
    } else if let Some(available) = metadata["models"]["availableModels"].as_array() {
        for entry in available.iter().take(MODEL_CATALOG_LIMIT) {
            let id = field(entry, "modelId");
            if !valid_model_id(id) {
                continue;
            }
            models.push(ModelInfo {
                speed_tiers: Vec::new(),
                id: id.into(),
                name: model_text(entry["name"].as_str(), id, 160),
                description: model_text(entry["description"].as_str(), "", 500),
                reasoning_efforts: Vec::new(),
                default_reasoning_effort: None,
                context_window: None,
            });
        }
    }
    // dsh shares its effort option across models. Other ACP harnesses report
    // choices for the current model only.
    let current = options(metadata, "model")
        .map(|option| field(option, "currentValue"))
        .unwrap_or_else(|| field(&metadata["models"], "currentModelId"));
    // A harness may report no model list but a current model (Qwen Code with
    // OpenAI-compatible auth); still offer that model so it can be picked
    // explicitly and carry its reported effort choices.
    if models.len() == 1 && valid_model_id(current) && current != "default" {
        models.push(ModelInfo {
            speed_tiers: Vec::new(),
            id: current.into(),
            name: model_text(None, current, 160),
            description: String::new(),
            reasoning_efforts: Vec::new(),
            default_reasoning_effort: None,
            context_window: None,
        });
    }
    let effort_option = effort_option(provider, metadata);
    let mut advertised_effort_meta: HashMap<String, (Option<String>, Option<String>)> = HashMap::new();
    if let Some(effort) = effort_option {
        for choice in choices(effort) {
            let id = field(choice, "value");
            if super::validate_reasoning_effort(provider, Some(id)).is_ok() {
                let name = choice["name"]
                    .as_str()
                    .filter(|name| !name.trim().is_empty())
                    .map(|name| model_text(Some(name), id, 80));
                let description = choice["description"]
                    .as_str()
                    .filter(|desc| !desc.trim().is_empty())
                    .map(|desc| model_text(Some(desc), "", 500));
                advertised_effort_meta.insert(id.into(), (name, description));
            }
        }
        for model in models.iter_mut().filter(|model| {
            model.id == current
                || (provider == "vibe" && model.id == "default" && !current.is_empty())
                || (provider == "deepseek" && model.id != "default")
        }) {
            model.reasoning_efforts = choices(effort)
                .into_iter()
                .filter_map(|choice| {
                    let id = field(choice, "value");
                    super::validate_reasoning_effort(provider, Some(id)).ok()?;
                    let mut info = effort_info(id, choice["description"].as_str());
                    if let Some(name) = choice["name"].as_str().filter(|name| !name.trim().is_empty()) {
                        info.name = model_text(Some(name), &info.name, 80);
                    }
                    Some(info)
                })
                .collect();
            model.default_reasoning_effort = effort["currentValue"]
                .as_str()
                .filter(|id| {
                    model
                        .reasoning_efforts
                        .iter()
                        .any(|effort| effort.id == *id)
                })
                .map(str::to_owned);
        }
    }
    // Antigravity advertises base models in `configOptions["model"]` and full
    // `{base_id}-{level}` variants in `models.availableModels`. Keep the current
    // model's `thought_level` authoritative, and derive efforts for every other
    // base model from matching variant suffixes.
    if provider == "antigravity" && has_model_option {
        if let Some(available) = metadata["models"]["availableModels"].as_array() {
            let base_ids: HashSet<String> = models
                .iter()
                .filter(|model| model.id != "default")
                .map(|model| model.id.clone())
                .collect();
            let available_ids: HashSet<&str> = available
                .iter()
                .take(MODEL_CATALOG_LIMIT)
                .filter_map(|entry| entry["modelId"].as_str())
                .collect();
            const LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
            for model in models.iter_mut().filter(|model| {
                model.id != "default"
                    && model.reasoning_efforts.is_empty()
                    && !(effort_option.is_some() && model.id == current)
            }) {
                let mut derived = Vec::new();
                for level in LEVELS {
                    let variant = format!("{}-{level}", model.id);
                    if available_ids.contains(variant.as_str())
                        && !base_ids.contains(variant.as_str())
                        && super::validate_reasoning_effort("antigravity", Some(level)).is_ok()
                    {
                        let meta = advertised_effort_meta.get(level);
                        let mut info = effort_info(level, meta.and_then(|(_, desc)| desc.as_deref()));
                        if let Some(name) = meta.and_then(|(name, _)| name.as_deref()) {
                            info.name = name.to_owned();
                        }
                        derived.push(info);
                    }
                }
                if !derived.is_empty() {
                    model.default_reasoning_effort = if derived.iter().any(|e| e.id == "high") {
                        Some("high".into())
                    } else if derived.iter().any(|e| e.id == "medium") {
                        Some("medium".into())
                    } else {
                        derived.first().map(|e| e.id.clone())
                    };
                    model.reasoning_efforts = derived;
                }
            }
        }
    }
    models
}

pub(crate) async fn inspect(
    command: Command,
    cwd: &Path,
    wait_commands: bool,
) -> Result<(Value, Option<Value>), String> {
    inspect_with(command, cwd, wait_commands, false).await
}

/// `authenticate` runs between `initialize` and `session/new` when the server
/// advertises cached credentials (Grok Build refuses sessions without it).
pub(crate) async fn inspect_with(
    command: Command,
    cwd: &Path,
    wait_commands: bool,
    authenticate: bool,
) -> Result<(Value, Option<Value>), String> {
    inspect_state(command, cwd, wait_commands, authenticate, false, DISCOVERY_STARTUP, COMMAND_GRACE)
        .await.map_err(|failure| failure.message)
}

/// Antigravity discovery, whichever executable starts it (the `agy` CLI or the
/// standalone server): a -32000 quota, credit or 429 error is a limit, not a sign-in.
pub(crate) async fn inspect_antigravity(
    command: Command,
    cwd: &Path,
    wait_commands: bool,
) -> Result<(Value, Option<Value>), String> {
    inspect_state(command, cwd, wait_commands, false, true, DISCOVERY_STARTUP, COMMAND_GRACE)
        .await.map_err(|failure| failure.message)
}

#[derive(Debug)]
struct DiscoveryFailure {
    acp_ready: bool,
    authentication_required: bool,
    message: String,
}

/// `antigravity` comes from the caller that knows the harness; the program name
/// does not tell the `agy` CLI from the standalone server.
async fn inspect_state(
    command: Command,
    cwd: &Path,
    wait_commands: bool,
    authenticate: bool,
    antigravity: bool,
    startup_timeout: Duration,
    command_grace: Duration,
) -> Result<(Value, Option<Value>), DiscoveryFailure> {
    if is_agy_cli(Path::new(command.as_std().get_program())) {
        super::antigravity_spawn_gate().await;
    }
    let mut pipe = Pipe::spawn(command, cwd, startup_timeout)
        .map_err(|_| DiscoveryFailure { acp_ready: false, authentication_required: false, message: "Could not start ACP metadata discovery. Check the selected executable.".into() })?;
    let mut acp_ready = false;
    let mut authentication_required = false;
    let mut can_close = false;
    let mut session_id: Option<String> = None;
    let mut stage = "initialize";
    let result: Result<(Value, Option<Value>), String> = async {
        pipe.send(&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"clientCapabilities":{},"clientInfo":{"name":"pandacode","version":"0.1.0"}}})).await.map_err(|_| transport_error(&pipe, stage))?;
        let mut metadata = None;
        let mut commands = None;
        let session = json!({"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":launch::external_path(cwd),"mcpServers":[]}});
        loop {
            let frame = match pipe.read().await {
                Ok(frame) => frame,
                // A command notification is optional. Once session creation
                // succeeded, neither silence nor exit can erase its models.
                Err(()) if metadata.is_some() => return Ok((metadata.unwrap(), commands)),
                Err(()) => return Err(transport_error(&pipe, stage)),
            };
            if frame.get("method").is_some() && frame.get("id").is_some() {
                pipe.send(&json!({"jsonrpc":"2.0","id":frame["id"],"error":{"code":-32601,"message":"Metadata discovery does not execute requests"}})).await.map_err(|_| transport_error(&pipe, stage))?;
            } else if matches!(frame["id"].as_u64(), Some(1 | 2 | 7)) && frame.get("error").is_some() {
                let error = rpc_error(&frame, stage);
                // Antigravity answers -32000 for an exhausted quota or a 429 as
                // well as for sign-in: only the latter asks for a login.
                if antigravity && super::limits::antigravity_rpc_limited(&frame, super::limits::now_epoch_ms()).is_some() {
                    return Err(format!("The Antigravity account has reached its quota, is out of credits or is rate limited. Wait for the quota to reset or add credits, then check again.\n{error}"));
                }
                // Its context window is a per-conversation limit: the server's own error, not a login.
                let context_window = antigravity && frame["error"]["code"] == -32000 && antigravity_context_error(&frame);
                authentication_required = !context_window && (frame["error"]["code"] == -32000 || frame["id"] == 7);
                return Err(if authentication_required {
                    format!("Authentication is required by the ACP server. Sign in using its CLI (such as `agy acp --login`) or official extension, then check again.\n{error}")
                } else { error });
            } else if frame["id"] == 1 {
                if frame["result"]["protocolVersion"] != 1 { return Err("This harness does not support ACP protocol v1.".into()); }
                acp_ready = true;
                can_close = session_capability(&frame["result"]["agentCapabilities"], "close");
                match cached_auth_method(&frame["result"]).filter(|_| authenticate) {
                    Some(method) => {
                        stage = "authenticate";
                        pipe.send(&json!({"jsonrpc":"2.0","id":7,"method":"authenticate","params":{"methodId":method}})).await.map_err(|_| transport_error(&pipe, stage))?;
                    }
                    None => {
                        stage = "session/new";
                        pipe.send(&session).await.map_err(|_| transport_error(&pipe, stage))?;
                    }
                }
            } else if frame["id"] == 7 {
                stage = "session/new";
                pipe.send(&session).await.map_err(|_| transport_error(&pipe, stage))?;
            } else if frame["id"] == 2 {
                let Some(id) = frame["result"]["sessionId"]
                    .as_str()
                    .filter(|id| !id.is_empty() && id.len() <= 256)
                else {
                    return Err("ACP session/new did not return a valid session ID.".into());
                };
                session_id = Some(id.to_owned());
                metadata = Some(frame["result"].clone());
                pipe.set_deadline_after(command_grace);
            } else if frame["method"] == "session/update" && frame["params"]["update"]["sessionUpdate"] == "available_commands_update" {
                commands = Some(frame);
            }
            if let Some(metadata) = &metadata {
                if commands.as_ref().is_some_and(|frame| frame["params"]["sessionId"] != metadata["sessionId"]) { commands = None; }
                if !wait_commands || commands.is_some() { return Ok((metadata.clone(),commands)); }
            }
        }
    }.await;
    if can_close {
        if let Some(id) = session_id {
            pipe.set_deadline_after(Duration::from_secs(2));
            if pipe
                .send(&json!({"jsonrpc":"2.0","id":9,"method":"session/close","params":{"sessionId":id}}))
                .await
                .is_ok()
            {
                for _ in 0..64 {
                    match pipe.read().await {
                        Ok(frame) if frame.get("method").is_some() && frame.get("id").is_some() => {
                            if pipe
                                .send(&json!({"jsonrpc":"2.0","id":frame["id"],"error":{"code":-32601,"message":"Metadata discovery does not execute requests"}}))
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                        Ok(frame) if frame["id"] == 9 && frame.get("method").is_none() => break,
                        Ok(_) => continue,
                        Err(()) => break,
                    }
                }
            }
        }
    }
    pipe.finish().await;
    result.map_err(|error| DiscoveryFailure {
        acp_ready,
        authentication_required,
        message: super::diagnostics::failure(&error, pipe.diagnostic()),
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionStatus {
    installed: bool,
    acp_ready: bool,
    session_ready: bool,
    state: &'static str,
    message: String,
}

/// The readiness check's wording when the server advertises no `default` mode.
const ANTIGRAVITY_CHECK_MODE_UNADVERTISED: &str = "This Antigravity server does not advertise the default approval mode, so tasks will not start; they would run in agy's own default mode. Run `agy update` in a terminal outside PandaCode (or use its official installer), or select the agy CLI instead of the standalone ACP server, then retry.";

/// Whether the server offers the `default` mode: Standard requires it, and Accept
/// edits and Full access fall back to it, so without it tasks refuse to start.
fn antigravity_advertises_mode(metadata: &Value) -> bool {
    let known = |id: &Value| id.as_str() == Some("default");
    let config_choice = options(metadata, "mode")
        .is_some_and(|option| choices(option).into_iter().any(|choice| known(&choice["value"])));
    let session_mode = metadata["modes"]["availableModes"]
        .as_array()
        .is_some_and(|modes| modes.iter().any(|mode| known(&mode["id"])));
    config_choice || session_mode
}

fn connection_status(result: Result<(Value, Option<Value>), DiscoveryFailure>) -> ConnectionStatus {
    match result {
        Ok((metadata, _)) if !antigravity_advertises_mode(&metadata) => ConnectionStatus { installed: true, acp_ready: true, session_ready: false, state: "sessionFailed", message: ANTIGRAVITY_CHECK_MODE_UNADVERTISED.into() },
        Ok(_) => ConnectionStatus { installed: true, acp_ready: true, session_ready: true, state: "ready", message: "Antigravity ACP initialized and opened a session. No prompt was sent; model access and quota are checked when you send. A named connection is checked when a task that uses it runs.".into() },
        Err(failure) => ConnectionStatus { installed: true, acp_ready: failure.acp_ready, session_ready: false,
            state: if failure.authentication_required { "authenticationRequired" } else if failure.acp_ready { "sessionFailed" } else { "startupFailed" },
            message: failure.message },
    }
}

/// Explicit Settings check. Never authenticates, sends a prompt, or accepts an
/// agent request. The official ACP server owns its sign-in; finding its binary
/// alone does not establish that its account can open a session.
#[tauri::command]
pub async fn provider_check_connection(provider: String) -> Result<ConnectionStatus, String> {
    if provider != "antigravity" { return Err("Connection checks are supported for Antigravity ACP.".into()); }
    let Some(path) = super::executable(&provider).filter(|path| path.is_file()) else {
        return Ok(ConnectionStatus { installed: false, acp_ready: false, session_ready: false, state: "missing", message: "Install the agy CLI or select the official Antigravity ACP server executable.".into() });
    };
    let command = match super::provider_command(&provider, &path) {
        Ok(command) => command,
        Err(message) => return Ok(connection_status(Err(DiscoveryFailure { acp_ready: false, authentication_required: false, message }))),
    };
    let mut command = command;
    antigravity_args(&mut command);
    let discovery = super::acp_catalog::begin("antigravity", &path);
    let _temp = super::AgentTemp::redirect(&mut command);
    let scratch = match ScratchDir::new("acp-check") {
        Ok(dir) => dir,
        Err(message) => {
            return Ok(connection_status(Err(DiscoveryFailure {
                acp_ready: false,
                authentication_required: false,
                message,
            })));
        }
    };
    let result = inspect_state(command, scratch.path(), false, false, true, DISCOVERY_STARTUP, COMMAND_GRACE).await;
    if let Ok((metadata, _)) = &result { super::acp_catalog::store(discovery, metadata); }
    Ok(connection_status(result))
}

const MAX_STEERS: usize = 16;
/// Request ids for live steering prompts, clear of startup (1-7), cancel (900) and goals (10000+).
const STEER_IDS: std::ops::Range<u64> = 2000..9000;

/// Steering for ACP runs. OpenCode and Devin fold a second `session/prompt` into the
/// running loop at its next step (both requests answer at turn end), so they steer live.
/// Kimi rejects a busy prompt and Grok only queues one natively as a later turn,
/// so for every other agent the text waits here and goes out as the next
/// `session/prompt` on the same session when the current one ends.
#[derive(Default)]
pub(super) struct Steers {
    held: Vec<(String, String)>,
    live: Vec<(u64, String, String)>,
    next: u64,
    /// The opening prompt answered while live steers were still outstanding.
    turn_over: bool,
}

impl Steers {
    /// True when `id` is a live steer request still waiting for a reply.
    pub(super) fn has_live(&self, id: u64) -> bool {
        self.live.iter().any(|(live_id, _, _)| *live_id == id)
    }
}

impl Protocol {
    pub(super) fn steer_event(&self, id: &str, text: &str, status: &str, mode: &str) -> AgentEvent {
        // `event()` keeps only generic metadata keys; a steer needs its mode too.
        let mut event = self.event("steer", text, None);
        event.data = Some(json!({"id":id,"status":status,"mode":mode}));
        event
    }

    pub(super) fn acp_steer(&mut self, id: String, text: String, reply: super::goals::RpcReply) -> Step {
        let mut step = Step::default();
        let text = text.trim().to_owned();
        if text.is_empty() || text.len() > crate::MESSAGE_LIMIT {
            let _ = reply.send(Err("Write a steering message under 16 MiB.".into()));
            return step;
        }
        let steers = &mut self.acp_steers;
        if steers.held.len() + steers.live.len() >= MAX_STEERS {
            let _ = reply.send(Err("Too many steering messages are waiting; the message stays queued.".into()));
            return step;
        }
        let live = matches!(self.config.provider.as_str(), "opencode" | "devin") && self.phase == 1 && !steers.turn_over && !self.remote_id.is_empty();
        let mode = if live { "live" } else { "next-turn" };
        step.events.push(self.steer_event(&id, &text, "pending", mode));
        if live {
            let steers = &mut self.acp_steers;
            let request = STEER_IDS.start + steers.next % (STEER_IDS.end - STEER_IDS.start);
            steers.next += 1;
            step.write.push(json!({"jsonrpc":"2.0","id":request,"method":"session/prompt","params":{"sessionId":self.remote_id,"prompt":[{"type":"text","text":text}]}}));
            step.events.push(self.steer_event(&id, &text, "delivered", mode));
            self.acp_steers.live.push((request, id.clone(), text));
        } else {
            self.acp_steers.held.push((id.clone(), text));
        }
        let _ = reply.send(Ok(json!({"steered":true,"id":id,"mode":mode})));
        step
    }

    /// Steers that will never reach the agent (stop, error, process exit).
    pub(super) fn acp_steers_failed(&mut self) -> Step {
        let mut step = Step::default();
        for (id, text) in std::mem::take(&mut self.acp_steers.held) {
            step.events.push(self.steer_event(&id, &text, "failed", "next-turn"));
        }
        self.acp_steers.live.clear();
        step
    }

    /// The running `session/prompt` answered: send held steers as the next turn, or finish.
    fn acp_turn_end(&mut self, result: &Value, step: &mut Step) -> Result<(), String> {
        if result["stopReason"] == "cancelled" {
            let mut failed = self.acp_steers_failed();
            step.events.append(&mut failed.events);
            step.done = true;
            return Ok(());
        }
        if self.config.provider == "antigravity" {
            if let Some(soft) = super::limits::antigravity_soft_error(
                &self.acp_turn_text,
                super::limits::now_epoch_ms(),
            ) {
                let mut failed = self.acp_steers_failed();
                step.events.append(&mut failed.events);
                if soft.limited {
                    step.events.push(self.limited_event(soft.resets_at, None));
                    step.failure = Some(soft.message);
                    return Ok(());
                }
                if !step.events.is_empty() {
                    step.failure = Some(soft.message);
                    return Ok(());
                }
                return Err(soft.message);
            }
        }
        if !self.acp_steers.live.is_empty() {
            self.acp_steers.turn_over = true;
            return Ok(());
        }
        self.acp_steers.turn_over = false;
        let held = std::mem::take(&mut self.acp_steers.held);
        if held.is_empty() {
            step.done = true;
            return Ok(());
        }
        self.config.prompt = held.iter().map(|(_, text)| text.as_str()).collect::<Vec<_>>().join("\n\n");
        self.kimi_prompt(step);
        for (id, text) in held {
            step.events.push(self.steer_event(&id, &text, "delivered", "next-turn"));
        }
        Ok(())
    }

    /// Kimi's ACP frames, with its turn end routed through held steers.
    pub(super) fn kimi_steered(&mut self, value: Value) -> Result<Step, String> {
        let result = (value["id"] == 3).then(|| value["result"].clone()).filter(|result| !result.is_null());
        let mut step = self.kimi(value)?;
        if let Some(result) = result.filter(|_| step.done) {
            step.done = false;
            self.acp_turn_end(&result, &mut step)?;
        }
        Ok(step)
    }

    /// A live steer request answered. Returns false when the id is not one.
    fn acp_live_answered(&mut self, value: &Value, step: &mut Step) -> Result<bool, String> {
        let Some(index) = value["id"].as_u64().and_then(|id| self.acp_steers.live.iter().position(|(request, ..)| *request == id)) else {
            return Ok(false);
        };
        let (_, id, text) = self.acp_steers.live.remove(index);
        if value.get("error").is_some() {
            // Refused mid-turn: carry it into the next turn instead of failing the run.
            self.acp_steers.held.push((id, text));
        }
        if self.acp_steers.turn_over && self.acp_steers.live.is_empty() {
            self.acp_turn_end(&value["result"], step)?;
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests;
