//! Muse Code (`muse serve`) over MSP, its JSON-RPC session protocol on stdio.
//! Muse has no ACP mode. Approval mode is selected on the wire; sandbox posture is
//! fixed by process flags, so each PandaCode mode maps onto both.
use super::goals::RpcReply;
use super::*;

/// Shown when Muse reports `authRequired`.
pub(super) const SIGN_IN: &str =
    "Muse Code is not signed in. Run `muse login` in a terminal, then send again.";

/// Shown instead of [`SIGN_IN`] when Muse's stderr says the macOS Keychain timed out
/// while reading the saved login: the login is still saved, so retrying the turn is
/// the fix and running `muse login` again changes nothing.
pub(super) const KEYCHAIN_RETRY: &str =
    "Muse Code couldn't read your saved login because the macOS Keychain didn't answer. Your login is still saved; send this turn again.";

/// Longest Muse auth reason kept next to the sign-in hint.
const AUTH_REASON_LIMIT: usize = 400;

/// Muse reports a Keychain read timeout only on stderr, never in its `authRequired`
/// message, so the caller promotes it into the shown reason. Bounded like any other
/// Muse auth reason; `None` keeps the genuine not-logged-in wording.
pub(super) fn keychain_timeout(diagnostic: &str) -> Option<String> {
    diagnostic
        .lines()
        .map(str::trim)
        .find(|line| line.contains("Keychain didn't answer within"))
        .map(|line| limited(line, AUTH_REASON_LIMIT))
}

// Lifecycle request IDs. Steers, decisions and answers use IDs from `FIRST_COMMAND`.
const INITIALIZE: u64 = 1;
const SESSION: u64 = 2;
const APPROVAL_MODE: u64 = 3;
const MODEL: u64 = 4;
const SKILLS: u64 = 5;
const TURN: u64 = 6;
const MODELS: u64 = 7;
const FIRST_COMMAND: u64 = 100;
const EFFORTS: [&str; 8] = ["none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra"];

/// MSP permission profile that lifts Muse's own restrictions on the wire, where
/// the `--disable-sandbox` process flag alone does not reach Muse's default
/// profile. Full access sends it on every session request; a Muse that does not
/// know the profile refuses it (error `-32030`, `permission_profile_*`) and the
/// request retries once without the member.
const UNRESTRICTED_PROFILE: &str = ":unrestricted";

/// MSP commands carry a client-minted UUIDv7; Muse refuses any other version.
fn command_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

pub(super) fn valid_effort(effort: &str) -> bool {
    EFFORTS.contains(&effort)
}

pub(super) fn configure(command: &mut Command, config: &RunConfig) {
    command.arg("serve").args(super::privacy::muse_arguments());
    // The launcher may start a device login when its update check is denied;
    // it must never wait for one on PandaCode's pipes.
    command.env("MUSE_LOGIN", "0");
    command.args(sandbox_args(&config.mode));
}

/// Process flags for each mode. Plan is read-only: no file writes and no shell.
pub(super) fn sandbox_args(mode: &str) -> &'static [&'static str] {
    match mode {
        "plan" => &["--disable-write", "--disable-shell"],
        "full" => &["--disable-sandbox"],
        _ => &[],
    }
}

/// MSP approval modes: Standard prompts for anything Muse's rules do not match;
/// Accept edits runs sandboxed work and prompts only to leave the sandbox.
pub(super) fn approval_mode(mode: &str) -> &'static str {
    match mode {
        "auto" => "onRequest",
        "plan" => "denyUnmatched",
        "full" => "allowAll",
        _ => "promptUnmatched",
    }
}

#[derive(Default)]
pub(super) struct State {
    next_id: u64,
    /// Unanswered `turn/steer` requests: RPC id → (steer id, text, MSP command id, reply).
    steers: HashMap<u64, (String, String, String, RpcReply)>,
    /// Accepted live steers not yet taken, by MSP command id → steer id. Muse may
    /// take one into the running turn or run it as its own following turn.
    live: HashMap<String, String>,
    /// Steers Muse took before their acknowledgement arrived.
    consumed_steers: HashSet<String>,
    /// The run's turn completed while a steer or a running item was unresolved.
    turn_finished: bool,
    /// Muse subagents (a Workflow's background work) still running, by item ID.
    /// `turn/completed` may arrive while they run; the run stays open until this
    /// is empty, so the process is never closed under them. Only subagents hold
    /// the run: a tool call Muse never settles must not keep it open forever.
    running: HashSet<String>,
    /// The model this run pins, resolved against the live `model/list` catalog:
    /// a concrete ID, or none to let Muse pick its default (no `modelId`).
    model: Option<String>,
    /// PandaCode's session MCP config, built once `initialize` grants `sessionMcp`,
    /// so the fresh-session fallback re-attaches the same tools.
    session_mcp: Option<Value>,
    /// The `:unrestricted` profile was refused once; session requests go without it.
    permission_tried: bool,
    skills: Option<Vec<String>>,
}

pub(super) fn parse_models(result: &Value) -> Result<Vec<ModelInfo>, String> {
    let entries = result["models"]
        .as_array()
        .filter(|v| v.len() <= MODEL_CATALOG_LIMIT)
        .ok_or("Invalid Muse model catalog")?;
    let mut models = vec![ModelInfo::default_choice()];
    let mut seen = HashSet::new();
    for entry in entries {
        let id = field(entry, "modelId");
        if !valid_model_id(id) {
            return Err("Invalid Muse model ID".into());
        }
        if !seen.insert(id.to_owned()) {
            continue;
        }
        let efforts: Vec<_> = entry["variants"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|effort| valid_effort(effort))
            .map(|effort| effort_info(effort, None))
            .collect();
        let default = entry["defaultReasoningEffort"]
            .as_str()
            .filter(|effort| efforts.iter().any(|option| option.id == *effort))
            .map(str::to_owned);
        models.push(ModelInfo {
            local: None,
            max_output_tokens: None,
            speed_tiers: Vec::new(),
            name: model_text(entry["displayLabel"].as_str(), id, 160),
            description: model_text(entry["description"].as_str(), "", 200),
            id: id.into(),
            reasoning_efforts: efforts,
            default_reasoning_effort: default,
            context_window: entry["contextLimit"]
                .as_u64()
                .filter(|n| *n > 0 && *n <= 1_000_000_000),
            ..ModelInfo::default()
        });
    }
    Ok(models)
}

/// The live catalog's model IDs and its `isDefault` entries, from a `model/list`
/// result read on the session's own host. `None` when the result is not a catalog
/// PandaCode can read (same validity rules as `parse_models`), so the caller runs
/// with the configured model exactly as before the catalog was asked for.
fn muse_catalog(result: &Value) -> Option<(HashSet<String>, Vec<String>)> {
    let entries = result["models"]
        .as_array()
        .filter(|v| v.len() <= MODEL_CATALOG_LIMIT)?;
    let mut ids = HashSet::new();
    let mut defaults = Vec::new();
    for entry in entries {
        let id = field(entry, "modelId");
        if !valid_model_id(id) {
            return None;
        }
        ids.insert(id.to_owned());
        if entry["isDefault"] == true {
            defaults.push(id.to_owned());
        }
    }
    Some((ids, defaults))
}

fn initialize() -> Value {
    json!({"jsonrpc":"2.0","id":INITIALIZE,"method":"initialize","params":{
        "clientInfo":{"name":"pandacode","title":"PandaCode","version":env!("CARGO_PKG_VERSION")},
        "capabilities":{"requestedCapabilities":["sessionMcp"]}
    }})
}

/// Reads the model catalog from a memory-only host. No session and no prompt.
pub(super) async fn models(path: &Path) -> Result<Vec<ModelInfo>, String> {
    let mut command = super::provider_command("muse", path, true)?;
    command.args(["serve", "--no-session-log"]).args(super::privacy::muse_arguments()).env("MUSE_LOGIN", "0");
    command
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command
        .spawn()
        .map_err(|e| format!("Could not start Muse Code: {e}"))?;
    let group = ProcessGroup::register(child.id());
    let result = tokio::time::timeout(Duration::from_secs(20), async {
        use tokio::io::AsyncBufReadExt;
        let mut stdin = child.stdin.take().ok_or("Muse stdin unavailable")?;
        let mut stdout =
            tokio::io::BufReader::new(child.stdout.take().ok_or("Muse stdout unavailable")?)
                .take(4 * 1024 * 1024 + 1);
        write_json(&mut stdin, &initialize()).await?;
        let mut total = 0;
        loop {
            let mut line = Vec::new();
            let count = stdout.read_until(b'\n', &mut line).await.map_err(|e| e.to_string())?;
            total += count;
            if total > 4 * 1024 * 1024 {
                return Err("Muse model catalog exceeded its output limit".into());
            }
            if count == 0 {
                return Err("Muse Code exited before returning models".into());
            }
            let value: Value =
                serde_json::from_slice(&line).map_err(|_| "Invalid Muse discovery JSON")?;
            if value.get("error").is_some() {
                return Err(format!("Muse Code could not list models: {}", short(field(&value["error"], "message"))));
            }
            match value["id"].as_u64() {
                Some(INITIALIZE) => {
                    write_json(&mut stdin, &json!({"jsonrpc":"2.0","method":"initialized"})).await?;
                    write_json(&mut stdin, &json!({"jsonrpc":"2.0","id":2,"method":"model/list","params":{}})).await?;
                }
                Some(2) => return parse_models(&value["result"]),
                _ => {}
            }
        }
    })
    .await
    .unwrap_or_else(|_| Err("Muse model discovery timed out".into()));
    drop(group);
    let _ = child.start_kill();
    let _ = tokio::time::timeout(Duration::from_secs(1), child.wait()).await;
    result
}

/// MSP `mcpServers` entry for PandaCode's per-run tool server.
fn mcp_servers(server: &Value) -> Value {
    let headers: serde_json::Map<String, Value> = server["headers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|header| Some((header["name"].as_str()?.to_owned(), header["value"].clone())))
        .collect();
    json!({field(server, "name"): {"transport":"streamableHttp","url":server["url"],"headers":headers}})
}

/// MSP stdio `mcpServers` entry from an ACP `McpServerStdio` (an extra server such
/// as Colab's). Optional, so a server that fails to start never blocks the session.
fn stdio_mcp_server(server: &Value) -> Value {
    let mut entry = json!({"transport":"stdio","command":server["command"],"args":server["args"],"mode":"optional"});
    let env: serde_json::Map<String, Value> = server["env"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|var| Some((var["name"].as_str()?.to_owned(), var["value"].clone())))
        .collect();
    if !env.is_empty() {
        entry["env"] = Value::Object(env);
    }
    entry
}

fn tool_status(status: &str) -> &'static str {
    match status {
        "inProgress" => "running",
        "completed" => "completed",
        _ => "failed",
    }
}

/// Paths a Muse file tool writes, from its JSON arguments.
fn write_paths(tool: &str, args: &Value) -> Option<Vec<String>> {
    match tool {
        "bash" | "shell" => Some(vec![]),
        "apply_patch" => Some(
            field(args, "input")
                .lines()
                .chain(field(args, "patch").lines())
                .filter_map(|line| {
                    ["*** Add File: ", "*** Update File: ", "*** Delete File: ", "*** Move to: "]
                        .iter()
                        .find_map(|prefix| line.strip_prefix(prefix))
                })
                .map(|path| path.trim().to_owned())
                .collect(),
        ),
        _ if tool.contains("write") || tool.contains("edit") => Some(
            ["path", "file_path"]
                .iter()
                .filter_map(|key| args[key].as_str())
                .filter(|path| path.len() <= 4096)
                .map(str::to_owned)
                .collect(),
        ),
        _ => None,
    }
}

impl Protocol {
    pub(super) fn muse_initial(&self) -> Value {
        initialize()
    }

    fn muse_request(&mut self, method: &str, params: Value) -> (u64, Value) {
        let id = FIRST_COMMAND + self.muse.next_id;
        self.muse.next_id += 1;
        (id, json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
    }

    pub(super) fn muse(&mut self, value: Value) -> Result<Step, String> {
        let mut step = Step::default();
        let method = field(&value, "method").to_owned();
        if method.is_empty() {
            self.muse_response(value, &mut step)?;
            return Ok(step);
        }
        let params = &value["params"];
        if value.get("id").is_some() {
            // Server requests: acknowledge presentation, then decide with a command.
            match method.as_str() {
                "approval/request" | "userInput/request" if field(params, "sessionId") == self.remote_id => {
                    step.write.push(json!({"jsonrpc":"2.0","id":value["id"],"result":{}}));
                    if method == "approval/request" {
                        self.muse_approval(value, &mut step)?;
                    } else {
                        self.muse_question(&value, &mut step);
                    }
                }
                _ => step.write.push(json!({"jsonrpc":"2.0","id":value["id"],"error":{"code":-32601,"message":"This client does not support this request"}})),
            }
            return Ok(step);
        }
        if params.get("sessionId").is_some() && field(params, "sessionId") != self.remote_id {
            return Ok(step);
        }
        match method.as_str() {
            "turn/started" => {
                let turn = field(params, "turnId");
                if self.muse_steer_seen(turn, &mut step) || self.muse.turn_finished {
                    // A late steer runs as its own turn; so does a background wake
                    // (Muse starting a turn after this run's turn completed, say
                    // from a Workflow settling). Either way the run follows it.
                    self.turn_id = turn.into();
                    self.muse.turn_finished = false;
                }
            }
            "item/started" | "item/updated" | "item/completed" => {
                self.muse_item(&params["item"], method == "item/completed", &mut step)
            }
            "item/delta" => {
                let id = field(params, "itemId");
                let delta = field(params, "delta");
                if let Some(tool) = self.tools.get(id) {
                    let mut output = tool.output.clone();
                    append_preview(&mut output, delta, TOOL_OUTPUT_LIMIT);
                    self.tool_update(id, None, None, None, Some(output), &mut step);
                } else if field(params, "field") == "text" {
                    self.text_delta(id, None, delta, &mut step);
                }
            }
            "session/contextUsage" => {
                if let Some(used) = params["usedTokens"].as_u64() {
                    self.usage(used, params["windowTokens"].as_u64(), &mut step);
                }
            }
            "approval/resolved" => {
                // Muse's own judge, a rule, or another client decided it first.
                let approval = field(params, "approvalId");
                let ids: Vec<_> = self
                    .pending
                    .iter()
                    .filter(|(_, request)| field(&request["params"], "approvalId") == approval)
                    .map(|(id, _)| id.clone())
                    .collect();
                for id in ids {
                    self.pending.remove(&id);
                    let mut event = self.event("approval_cancelled", "", None);
                    event.request_id = Some(id);
                    step.events.push(event);
                }
            }
            "userInput/settled" => self.resolved_request(&params["userInputId"], &mut step),
            "turn/retryScheduled" => step.events.push(self.event("status", "Provider is retrying", None)),
            "turn/completed" if field(params, "turnId") == self.turn_id => self.muse_completed(params, &mut step)?,
            "session/closed" => return Err("Muse Code closed the session".into()),
            _ => {}
        }
        Ok(step)
    }

    fn muse_response(&mut self, value: Value, step: &mut Step) -> Result<(), String> {
        let Some(id) = value["id"].as_u64() else { return Ok(()) };
        let error = value.get("error").map(|error| short(field(error, "message")));
        if let Some((steer, text, command, reply)) = self.muse.steers.remove(&id) {
            // The echo may precede this acknowledgement, so a taken steer is delivered at once.
            let consumed = self.muse.consumed_steers.remove(&command);
            if error.is_some() {
                // Refused (usually the turn ended first): it becomes the next turn instead.
                self.accept(steer, text, "next-turn", reply, step);
            } else {
                self.accept(steer.clone(), text, "live", reply, step);
                if consumed {
                    self.steer_delivered(&steer, step);
                } else {
                    self.muse.live.insert(command, steer);
                }
            }
            if self.muse.turn_finished {
                self.muse_turn_over(step);
            }
            return Ok(());
        }
        if id >= FIRST_COMMAND {
            // A refused decision or answer leaves the request pending in Muse; never fail the run.
            if let Some(error) = error {
                step.events.push(self.event("status", format!("Muse Code refused the response: {error}"), None));
            }
            return Ok(());
        }
        if let Some(error) = error {
            if id == MODELS {
                // The catalog is advisory: a refused or unreadable list runs the
                // configured model exactly as before the catalog was asked for.
                self.muse.model = self.muse_explicit_model();
                let resume = self.config.resume_id.as_deref();
                step.write.push(self.muse_session_request(resume, self.muse_permission()));
                return Ok(());
            }
            if id == SESSION {
                return self.muse_session_error(&value, &error, step);
            }
            return Err(error);
        }
        let result = &value["result"];
        match id {
            INITIALIZE => {
                step.write.push(json!({"jsonrpc":"2.0","method":"initialized"}));
                if self.mcp_server.is_some() || !self.extra_mcp_servers.is_empty() {
                    let granted = result["grantedCapabilities"].as_array().is_some_and(|c| c.iter().any(|c| c == "sessionMcp"));
                    if granted {
                        let mut servers = self.mcp_server.as_ref().map(mcp_servers).unwrap_or_else(|| json!({}));
                        for extra in &self.extra_mcp_servers {
                            servers[field(extra, "name")] = stdio_mcp_server(extra);
                        }
                        self.muse.session_mcp = Some(json!({"mcpServers":servers}));
                    } else if self.mcp_server.is_some() && self.mcp_required {
                        return Err("This Muse Code version cannot attach PandaCode's agent tools. Update Muse Code and retry.".into());
                    } else {
                        self.mcp_server = None;
                        self.mcp_tool_names.clear();
                    }
                }
                // The live catalog is read on this same host before the session
                // asks for a model, so a saved choice Muse no longer offers falls
                // back instead of failing the session.
                step.write.push(json!({"jsonrpc":"2.0","id":MODELS,"method":"model/list","params":{}}));
            }
            MODELS => {
                self.muse.model = self.muse_resolved_model(result, step);
                let resume = self.config.resume_id.as_deref();
                step.write.push(self.muse_session_request(resume, self.muse_permission()));
            }
            SESSION => {
                self.remote_id = string(&result["session"], "sessionId");
                if self.remote_id.is_empty() {
                    return Err("Muse Code did not return a session ID".into());
                }
                step.events.push(self.event("session", self.remote_id.clone(), None));
                if self.config.resume_id.is_some() {
                    // A resumed session keeps its last mode; always apply this task's.
                    let params = json!({"commandId":command_id(),"sessionId":self.remote_id,"mode":approval_mode(&self.config.mode)});
                    step.write.push(json!({"jsonrpc":"2.0","id":APPROVAL_MODE,"method":"session/setApprovalMode","params":params}));
                } else {
                    self.muse_ready(step);
                }
            }
            APPROVAL_MODE => {
                if let Some(model) = &self.muse.model {
                    let params = json!({"commandId":command_id(),"sessionId":self.remote_id,"model":{"modelId":model}});
                    step.write.push(json!({"jsonrpc":"2.0","id":MODEL,"method":"session/setModel","params":params}));
                } else {
                    self.muse_ready(step);
                }
            }
            MODEL => self.muse_ready(step),
            SKILLS => {
                self.muse.skills = Some(
                    result["skills"].as_array().into_iter().flatten().take(1000)
                        .filter_map(|skill| skill["selector"].as_str().map(str::to_owned))
                        .collect(),
                );
                self.muse_turn(step);
            }
            TURN => {
                self.turn_id = string(result, "turnId");
                if self.turn_id.is_empty() {
                    return Err("Muse Code did not start a turn".into());
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The configured model when the task names one; `default` or empty means
    /// Muse picks, and there is nothing explicit to check a catalog against.
    fn muse_explicit_model(&self) -> Option<String> {
        (self.config.model != "default" && !self.config.model.is_empty())
            .then(|| self.config.model.clone())
    }

    /// Whether session requests still carry the `:unrestricted` profile: full
    /// access asks for it until Muse refuses it once.
    fn muse_permission(&self) -> bool {
        self.config.mode == "full" && !self.muse.permission_tried
    }

    /// The model this run pins, from the live `model/list` catalog: an explicit
    /// choice is kept only if Muse still offers it, `default` pins the catalog's
    /// own default so Muse's internal resolution is not trusted blindly, and a
    /// model the catalog no longer lists falls back with a status note. `None`
    /// omits `modelId` and lets Muse resolve its default.
    fn muse_resolved_model(&mut self, result: &Value, step: &mut Step) -> Option<String> {
        let wanted = self.muse_explicit_model();
        let Some((ids, defaults)) = muse_catalog(result) else {
            return wanted;
        };
        let fallback = if defaults.len() == 1 { defaults.into_iter().next() } else { None };
        match wanted {
            Some(model) if ids.contains(&model) => Some(model),
            Some(model) => {
                let note = match &fallback {
                    Some(fallback) => format!("Muse Code does not offer the model `{model}`; using `{fallback}`"),
                    None => format!("Muse Code does not offer the model `{model}`; using Muse's default"),
                };
                step.events.push(self.event("status", note, None));
                fallback
            }
            None => fallback,
        }
    }

    /// The `session/start` or `session/resume` request for this run: workspace
    /// and wire approval mode (fresh), the model resolved against the live
    /// catalog, and PandaCode's tool server when `initialize` granted
    /// `sessionMcp`. Full access also asks for the `:unrestricted` permission
    /// profile. Shared by the handshake and the fresh-session fallback, so a
    /// fallback asks for exactly the session a start would have.
    fn muse_session_request(&self, resume: Option<&str>, permission: bool) -> Value {
        let mut params = json!({"commandId":command_id()});
        let method = if let Some(session) = resume {
            params["sessionId"] = json!(session);
            params["excludeItems"] = json!(true);
            "session/resume"
        } else {
            params["workspaceRoot"] = json!(self.config.cwd);
            params["approvalMode"] = json!(approval_mode(&self.config.mode));
            if let Some(model) = &self.muse.model {
                params["modelId"] = json!(model);
            }
            "session/start"
        };
        if permission {
            params["permissionProfile"] = json!(UNRESTRICTED_PROFILE);
        }
        if let Some(config) = &self.muse.session_mcp {
            params["config"] = config.clone();
        }
        json!({"jsonrpc":"2.0","id":SESSION,"method":method,"params":params})
    }

    /// The session request was refused. A permission-profile refusal (error
    /// `-32030`, `permission_profile_*`) retries the same request once without
    /// the member; a refused resume falls back to a fresh session (like ACP's)
    /// with a note, and the fresh session's own refusal fails the run.
    fn muse_session_error(&mut self, value: &Value, error: &str, step: &mut Step) -> Result<(), String> {
        let permission_refused =
            value["error"]["code"].as_i64() == Some(-32030) || error.contains("permission_profile");
        if self.muse_permission() && permission_refused {
            self.muse.permission_tried = true;
            let resume = self.config.resume_id.as_deref();
            step.write.push(self.muse_session_request(resume, false));
            return Ok(());
        }
        // Account-pool rotation already rewrote the prompt as a resume; a fresh
        // session would treat that text as a new task.
        if !self.config.no_fresh_resume_fallback && self.config.resume_id.take().is_some() {
            step.events.push(self.event(
                "note",
                "Saved session could not be resumed; started a fresh session.",
                None,
            ));
            step.write.push(self.muse_session_request(None, self.muse_permission()));
            return Ok(());
        }
        Err(error.to_owned())
    }

    /// The session is configured. A leading `/name` may be a Muse skill, which
    /// travels as a skill part, so the catalog is read first.
    fn muse_ready(&mut self, step: &mut Step) {
        if self.config.prompt.trim_start().starts_with('/') {
            step.write.push(json!({"jsonrpc":"2.0","id":SKILLS,"method":"skill/list","params":{"sessionId":self.remote_id}}));
        } else {
            self.muse_turn(step);
        }
    }

    pub(super) fn muse_turn(&mut self, step: &mut Step) {
        let prompt = self.config.prompt.trim_start();
        let skill = prompt
            .strip_prefix('/')
            .map(|rest| rest.split_once(char::is_whitespace).unwrap_or((rest, "")))
            .filter(|(name, _)| self.muse.skills.iter().flatten().any(|skill| skill == name))
            .map(|(name, arguments)| (name.to_owned(), arguments.trim().to_owned()));
        let input = if let Some((selector, arguments)) = skill {
            self.config.prompt.clear();
            let mut input = self.prompt_content();
            let mut part = json!({"type":"skill","selector":selector});
            if !arguments.is_empty() {
                part["arguments"] = json!(arguments);
            }
            input.push(part);
            input
        } else {
            self.prompt_content()
        };
        let mut params = json!({"commandId":command_id(),"sessionId":self.remote_id,"input":input});
        if let Some(effort) = &self.config.reasoning_effort {
            params["reasoningEffort"] = json!(effort);
        }
        step.write.push(json!({"jsonrpc":"2.0","id":TURN,"method":"turn/start","params":params}));
        self.phase = 1;
    }

    fn muse_item(&mut self, item: &Value, completed: bool, step: &mut Step) {
        let id = field(item, "itemId");
        match field(item, "kind") {
            "agentMessage" => {
                let phase = match field(item, "messagePhase") {
                    "finalAnswer" => Some("final_answer"),
                    "commentary" => Some("commentary"),
                    _ => None,
                };
                if completed {
                    self.text_snapshot(id, phase, field(item, "text"), step);
                } else {
                    self.remember_text_phase(id, phase);
                }
            }
            "reasoning" if !completed => step.events.push(self.event("status", "Reasoning", None)),
            "reasoning" => self.thinking(field(item, "text"), step),
            "userMessage" if item["steered"] == true || item.get("commandId").is_some() => {
                // A steer taken into the running turn.
                if !self.muse_steer_seen(field(item, "commandId"), step) && item["steered"] == true && item.get("commandId").is_none() {
                    for (_, steer) in std::mem::take(&mut self.muse.live) {
                        self.steer_delivered(&steer, step);
                    }
                }
            }
            "toolCall" | "webSearch" | "subagent" | "userShell" => {
                let kind = field(item, "kind");
                let name = match kind {
                    "toolCall" => field(item, "tool"),
                    "webSearch" => "Web search",
                    "subagent" => "Subagent",
                    _ => "Shell",
                };
                let input = item["args"].as_str().or(item["commandText"].as_str()).or(item["objective"].as_str());
                let output = item["visibleOutput"].as_str().or(item["finalSummary"].as_str());
                let status = tool_status(field(item, "status"));
                self.tool_update(
                    id,
                    Some(name),
                    Some(status),
                    input.map(|text| limited(text, TOOL_INPUT_LIMIT)),
                    output.map(|text| limited(text, TOOL_OUTPUT_LIMIT)),
                    step,
                );
                if kind == "toolCall" {
                    let args = serde_json::from_str(field(item, "args")).unwrap_or(Value::Null);
                    self.tool_paths(id, write_paths(name, &args), step);
                }
                if status == "running" {
                    if !id.is_empty() && kind == "subagent" {
                        self.muse.running.insert(id.to_owned());
                    }
                } else if !id.is_empty()
                    && self.muse.running.remove(id)
                    && self.muse.turn_finished
                {
                    // The turn ended while background items still ran; the last
                    // one settling releases the run.
                    self.muse_turn_over(step);
                }
            }
            "compaction" => step.events.push(self.event(
                "status",
                if completed { "Context compacted" } else { "Compacting context" },
                None,
            )),
            _ => {}
        }
    }

    fn muse_completed(&mut self, params: &Value, step: &mut Step) -> Result<(), String> {
        match field(params, "terminal") {
            "completed" => {
                self.muse.turn_finished = true;
                self.muse_turn_over(step);
                Ok(())
            }
            "cancelled" => Err("Muse Code cancelled the turn".into()),
            _ => {
                let error = &params["error"];
                let message = error["message"].as_str().or(params["reason"].as_str()).unwrap_or("Muse Code could not finish the turn");
                if error["kind"] == "authRequired" {
                    // Keep Muse's own (bounded) reason next to the sign-in hint: an
                    // upstream auth failure is not always a missing login.
                    return Err(match error["message"].as_str().or(params["reason"].as_str()).map(str::trim) {
                        Some(reason) if !reason.is_empty() => format!("{SIGN_IN}\nMuse Code said: {}", limited(reason, AUTH_REASON_LIMIT)),
                        _ => SIGN_IN.into(),
                    });
                }
                if let Some(resets) = error["quota"]["resetsAtMs"].as_i64() {
                    step.events.push(self.limited_event(Some(resets), None));
                    step.failure = Some(short(message));
                    return Ok(());
                }
                Err(short(message))
            }
        }
    }

    fn muse_approval(&mut self, value: Value, step: &mut Step) -> Result<(), String> {
        let params = &value["params"];
        // Full access already granted everything on the wire (`allowAll`) and runs
        // without a sandbox, so a prompt that still arrives (a recorded sandbox
        // escalation, say) takes the offered one-time approval instead of asking.
        // Tools PandaCode always asks about — however Muse words the call — still
        // prompt, and so does a request with no approve choice to take.
        if self.config.mode == "full" {
            let args = serde_json::from_str(field(params, "rawArgs")).unwrap_or(json!({}));
            if crate::cloud::deploy::always_ask_as(bare_tool(field(params, "toolName")), &args).is_none() {
                if let Some(decide) = self.muse_decide(&value, true) {
                    step.write.push(decide);
                    return Ok(());
                }
            }
        }
        let subject = &params["subject"];
        if self.config.mode == "plan"
            && subject.get("command").is_none_or(Value::is_null)
            && subject.get("path").is_none_or(Value::is_null)
            && self
                .verified_host_tool_name(field(params, "toolName"))
                .is_some_and(|tool| acp::is_plan_delegated_host_tool(&tool))
        {
            if let Some(decision) = self.muse_decide(&value, true) {
                step.write.push(decision);
                return Ok(());
            }
        }
        let label = subject["command"]
            .as_str()
            .map(|command| format!("Run `{command}`"))
            .or_else(|| subject["path"].as_str().map(|path| format!("{} {path}", field(params, "toolName"))))
            .unwrap_or_else(|| format!("Allow {}?", field(params, "toolName")));
        // Which decisions Muse offers, so a team worker's auto-approval can decline
        // (and keep going) when there is no approve choice, instead of waiting.
        let choices = json!({"approve": muse_choice(params, true).is_some(), "deny": muse_choice(params, false).is_some()});
        self.approval(value, label, step);
        if let Some(event) = step.events.last_mut().filter(|event| event.kind == "approval") {
            let data = event.data.get_or_insert_with(|| json!({}));
            if let Some(data) = data.as_object_mut() {
                data.insert("museChoices".into(), choices);
            }
        }
        Ok(())
    }

    /// MSP questions become the shared structured-input form. `isOther` lets the
    /// user type an answer, which Muse takes as free text.
    fn muse_question(&mut self, value: &Value, step: &mut Step) {
        let params = &value["params"];
        let questions: Vec<_> = params["questions"].as_array().into_iter().flatten().map(|q| json!({
            "id":q["id"],"header":q["header"],"question":q["question"],"isOther":true,"isSecret":false,"options":q["options"].as_array().map(|options| options.iter().map(|o| json!({"label":o["label"],"description":o["description"].as_str().unwrap_or("")})).collect::<Vec<_>>())
        })).collect();
        let request = json!({"id":params["userInputId"],"method":"item/tool/requestUserInput","params":{"questions":questions}});
        self.input_request(request, step);
        // The shared form validates text and options; selection mode is Muse's own.
        let selections: HashMap<String, Value> = params["questions"].as_array().into_iter().flatten()
            .filter(|q| q["selection"]["mode"] == "multiple")
            .filter_map(|q| Some((q["id"].as_str()?.to_owned(), q["selection"].clone())))
            .collect();
        if let Some(event) = step.events.last_mut().filter(|e| e.kind == "input_request") {
            let id = event.request_id.clone().unwrap_or_default();
            let mark = |questions: &mut Value| {
                for question in questions.as_array_mut().into_iter().flatten() {
                    if let Some(selection) = question["id"].as_str().and_then(|id| selections.get(id)) {
                        question["multiSelect"] = json!(true);
                        question["minSelections"] = selection["minSelections"].clone();
                        question["maxSelections"] = selection["maxSelections"].clone();
                    }
                }
            };
            if let Some(data) = event.data.as_mut() {
                mark(&mut data["questions"]);
            }
            if let Some(stored) = self.inputs.get_mut(&id) {
                mark(&mut stored["params"]["questions"]);
            }
        }
        if step.write.last().is_some_and(|frame| frame["error"].is_object()) {
            // The form was refused; answer Muse so the turn does not wait forever.
            step.write.pop();
            let (_, cancel) = self.muse_request("userInput/cancel", json!({"commandId":command_id(),"sessionId":self.remote_id,"userInputId":params["userInputId"]}));
            step.write.push(cancel);
        }
    }

    /// Validates the form response `{answers:{id:[text, …]}}` against the stored
    /// questions and sends `userInput/answer`: offered labels as `selectedLabel(s)`,
    /// the typed answer as `freeText`. An empty response cancels the question.
    pub(super) fn muse_user_input(&mut self, id: &str, response: Value) -> Result<Step, String> {
        let request = self.inputs.get(id).ok_or("This input request is no longer active")?;
        let answers = response.as_object()
            .filter(|object| object.len() == 1)
            .and_then(|object| object.get("answers")?.as_object())
            .ok_or("Invalid answer format")?;
        let questions = request["params"]["questions"].as_array().cloned().unwrap_or_default();
        if !answers.is_empty() && answers.len() != questions.len() {
            return Err("Answer every question before continuing".into());
        }
        let mut output = Vec::with_capacity(answers.len());
        for (question_id, values) in answers {
            let question = questions.iter().find(|q| q["id"] == question_id.as_str()).ok_or("Response contains an unknown question")?;
            let multiple = question["multiSelect"] == true;
            let values: Vec<&str> = values.as_array().ok_or("Invalid answer format")?.iter()
                .map(|value| value.as_str().filter(|text| !text.trim().is_empty() && text.len() <= 8192).ok_or("Invalid answer"))
                .collect::<Result<_, _>>()?;
            let min = if multiple { question["minSelections"].as_u64().unwrap_or(1).max(1) } else { 1 } as usize;
            let max = if multiple { question["maxSelections"].as_u64().map_or(usize::MAX, |n| n as usize) } else { 1 };
            if values.len() < min || values.len() > max {
                return Err(format!("Choose the requested number of answers for “{}”", field(question, "header")));
            }
            let offered: Vec<&str> = question["options"].as_array().into_iter().flatten().filter_map(|o| o["label"].as_str()).collect();
            let (labels, typed): (Vec<&str>, Vec<&str>) = values.iter().partition(|value| offered.contains(value));
            if typed.len() > 1 {
                return Err("Give at most one typed answer".into());
            }
            let mut answer = json!({"questionId":question_id});
            if multiple {
                if !labels.is_empty() {
                    answer["selectedLabels"] = json!(labels);
                }
            } else if let Some(label) = labels.first() {
                answer["selectedLabel"] = json!(label);
            }
            if let Some(text) = typed.first() {
                answer["freeText"] = json!(text);
            }
            output.push(answer);
        }
        let request = self.inputs.remove(id).unwrap();
        let frame = if output.is_empty() {
            self.muse_answer(&request, &json!({"answers":{}}))
        } else {
            self.muse_request("userInput/answer", json!({"commandId":command_id(),"sessionId":self.remote_id,"userInputId":request["id"],"answers":output})).1
        };
        let mut event = self.event("input_cancelled", "", None);
        event.request_id = Some(id.into());
        Ok(Step { write: vec![frame], events: vec![event], ..Step::default() })
    }

    /// `userInput/answer` for a validated form result `{answers:{id:{answers:[text]}}}`.
    pub(super) fn muse_answer(&mut self, request: &Value, result: &Value) -> Value {
        let options = |id: &str| -> Vec<String> {
            request["params"]["questions"].as_array().into_iter().flatten()
                .filter(|q| q["id"] == id)
                .flat_map(|q| q["options"].as_array().into_iter().flatten())
                .filter_map(|o| o["label"].as_str().map(str::to_owned))
                .collect()
        };
        let empty = serde_json::Map::new();
        let answers: Vec<_> = result["answers"].as_object().unwrap_or(&empty).iter().map(|(id, value)| {
            let text = value["answers"][0].as_str().unwrap_or_default();
            if options(id).iter().any(|label| label == text) {
                json!({"questionId":id,"selectedLabel":text})
            } else {
                json!({"questionId":id,"freeText":text})
            }
        }).collect();
        let (method, params) = if answers.is_empty() {
            ("userInput/cancel", json!({"commandId":command_id(),"sessionId":self.remote_id,"userInputId":request["id"]}))
        } else {
            ("userInput/answer", json!({"commandId":command_id(),"sessionId":self.remote_id,"userInputId":request["id"],"answers":answers}))
        };
        self.muse_request(method, params).1
    }

    /// `approval/decide` with an offered choice. Approve picks the narrowest grant
    /// (this call, then this session); decline picks a plain rejection, then `abort`
    /// (reject and stop the call). Choices that write a lasting rule are never picked
    /// for a one-time PandaCode decision. `None` when Muse offered no such choice, so
    /// the prompt stays open instead of sending an ID Muse would refuse.
    pub(super) fn muse_decide(&mut self, request: &Value, approved: bool) -> Option<Value> {
        let params = &request["params"];
        let choice = muse_choice(params, approved)?;
        Some(self.muse_request("approval/decide", json!({
            "commandId":command_id(),"sessionId":params["sessionId"],"approvalId":params["approvalId"],
            "choiceId":choice["choiceId"],"requirementId":params["currentRequirementId"]
        })).1)
    }

    /// Marks a steer as taken (echoed or started as its own turn), in either order
    /// relative to its acknowledgement. Returns whether `command` was a steer.
    fn muse_steer_seen(&mut self, command: &str, step: &mut Step) -> bool {
        if let Some(steer) = self.muse.live.remove(command) {
            self.steer_delivered(&steer, step);
            return true;
        }
        if self.muse.steers.values().any(|(_, _, id, _)| id == command) {
            self.muse.consumed_steers.insert(command.to_owned());
            return true;
        }
        false
    }

    /// The run's turn completed. An unanswered steer decides what follows; an
    /// accepted one Muse has not taken runs as its own turn next; held steers
    /// become the next `turn/start` of this session; otherwise the run is done —
    /// but not while a Muse item (a Workflow's subagents) is still running, so
    /// the process is never closed under background work. It ends when the last
    /// item settles or Muse's background work starts its own followed turn.
    fn muse_turn_over(&mut self, step: &mut Step) {
        if !self.muse.steers.is_empty() || !self.muse.live.is_empty() {
            return;
        }
        if !self.muse.running.is_empty() {
            return;
        }
        self.muse.turn_finished = false;
        self.next_steered_turn(step);
    }

    pub(super) fn muse_steer_count(&self) -> usize {
        self.muse.steers.len()
    }

    /// `turn/steer` into the running turn; with no turn to take it (startup or
    /// between turns), the steer is held for the next turn of this session.
    pub(super) fn muse_steer(&mut self, id: String, text: String, reply: RpcReply) -> Step {
        let mut step = Step::default();
        if self.remote_id.is_empty() || self.turn_id.is_empty() || self.muse.turn_finished {
            self.accept(id, text, "next-turn", reply, &mut step);
            return step;
        }
        let command = command_id();
        let mut params = json!({"commandId":command,"sessionId":self.remote_id,"expectedTurnId":self.turn_id,"input":[{"type":"text","text":text}]});
        if let Some(effort) = &self.config.reasoning_effort {
            params["reasoningEffort"] = json!(effort);
        }
        let (request_id, request) = self.muse_request("turn/steer", params);
        self.muse.steers.insert(request_id, (id, text, command, reply));
        step.write.push(request);
        step
    }

    pub(super) fn muse_cancel(&self) -> Value {
        let mut params = json!({"commandId":command_id(),"sessionId":self.remote_id});
        if !self.turn_id.is_empty() {
            params["turnId"] = json!(self.turn_id);
        }
        json!({"jsonrpc":"2.0","id":900,"method":"turn/interrupt","params":params})
    }
}

/// The offered one-time choice for approving or denying, if any.
fn muse_choice(params: &Value, approved: bool) -> Option<&Value> {
    let wanted: &[&str] = if approved { &["approved", "approvedForSession"] } else { &["denied", "abort"] };
    wanted.iter().find_map(|decision| {
        params["availableChoices"].as_array().into_iter().flatten()
            .find(|c| c["decision"] == *decision && c["choiceId"].as_str().is_some_and(|id| !id.is_empty()))
    })
}

/// A tool name without the `mcp__<server>__` host prefix, so PandaCode's rules
/// about a tool recognize it however Muse words the session call.
fn bare_tool(name: &str) -> &str {
    name.strip_prefix("mcp__")
        .and_then(|rest| rest.split_once("__"))
        .map(|(_, tool)| tool)
        .unwrap_or(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SESSION_ID: &str = "01a16681-4036-7383-ab96-9dd8865524d8";
    const TURN_ID: &str = "01a16681-41b4-771e-a65f-9bffe29d423d";

    /// Recorded from `muse serve` 1.4.12: the `initialize` result.
    fn initialized() -> Value {
        json!({"jsonrpc":"2.0","id":1,"result":{"serverInfo":{"name":"muse","version":"1.4.12"},"userAgent":"muse-build/1.4.12 (serve; macos-aarch64)","museHome":"/Users/sample/.local/share/muse","platformFamily":"unix","platformOs":"macos","schema":{"version":1,"fingerprint":"sha256:cfdb"},"grantedCapabilities":["sessionMcp"],"experimentalApi":false,"sessionDurability":"durable","sandboxAvailability":"available"}})
    }

    /// Recorded from `muse serve` 1.4.25: the pre-session `model/list` catalog
    /// (PandaCode reads it on the session's own host before `session/start`).
    fn model_list() -> Value {
        json!({"jsonrpc":"2.0","id":MODELS,"result":{"providerId":"meta","profileId":"tbh","source":"providerCatalog","models":[
            {"modelId":"muse-wonder-1.0","displayLabel":"muse-wonder-1.0","providerId":"meta","profileId":"tbh","releaseDate":"2026-10-12","description":null,"contextLimit":1007997,"outputLimit":128000,"cost":null,"isActive":false,"isDefault":true,"variants":["minimal","low","medium","high","xhigh","max"],"reasoningEffortVariants":[],"defaultReasoningEffort":"high"},
            {"modelId":"muse-wonder-full-1.0","displayLabel":"muse-wonder-full-1.0","providerId":"meta","profileId":"tbh","releaseDate":"2026-10-12","description":null,"contextLimit":1007997,"outputLimit":128000,"cost":null,"isActive":false,"isDefault":false,"variants":["minimal","low","medium","high","xhigh","max"],"reasoningEffortVariants":[],"defaultReasoningEffort":"high"},
            {"modelId":"muse-ember-1.0","displayLabel":"muse-ember-1.0","providerId":"meta","profileId":"tbh","releaseDate":"2026-10-01","description":null,"contextLimit":1007997,"outputLimit":128000,"cost":null,"isActive":false,"isDefault":false,"variants":["minimal","low","medium","high","xhigh","max"],"reasoningEffortVariants":[],"defaultReasoningEffort":"high"},
            {"modelId":"muse-spark-1.3","displayLabel":"muse-spark-1.3","providerId":"meta","profileId":"tbh","releaseDate":"2026-09-02","description":null,"contextLimit":1007997,"outputLimit":128000,"cost":null,"isActive":false,"isDefault":false,"variants":["minimal","low","medium","high","xhigh","max"],"reasoningEffortVariants":[],"defaultReasoningEffort":"max"},
            {"modelId":"muse-spark-1.2","displayLabel":"muse-spark-1.2","providerId":"meta","profileId":"tbh","releaseDate":"2026-08-05","description":null,"contextLimit":1007997,"outputLimit":128000,"cost":null,"isActive":false,"isDefault":false,"variants":["minimal","low","medium","high","xhigh"],"reasoningEffortVariants":[{"tier":"xhigh","description":"Use this for deepest analysis and complex fixes."}],"defaultReasoningEffort":"high"}
        ]}})
    }

    fn session_result() -> Value {
        json!({"jsonrpc":"2.0","id":2,"result":{"session":{"sessionId":SESSION_ID,"path":"/s/session.jsonl","status":"idle","activeTurnId":null,"createdAt":"2026-10-23T02:05:09.072691Z","updatedAt":"2026-10-23T02:05:09.082737Z","workspaceRoot":"/tmp","providerId":"meta","modelId":"muse-spark-1.3","turnCount":0,"forkedFrom":null,"sideFrom":null,"approvalMode":{"mode":"promptUnmatched","source":"startup","lastCommandId":null},"kind":"root"},"viewCursor":format!("v4:{SESSION_ID}:1")}})
    }

    fn turn_result() -> Value {
        json!({"jsonrpc":"2.0","id":6,"result":{"commandId":TURN_ID,"status":"accepted","turnId":TURN_ID,"startedNewTurn":true,"disposition":"started"}})
    }

    fn started(mode: &str, model: &str, resume: bool) -> (Protocol, Vec<Value>) {
        let mut cfg = super::super::tests::config("muse");
        cfg.mode = mode.into();
        cfg.model = model.into();
        cfg.reasoning_effort = Some("low".into());
        if resume {
            cfg.resume_id = Some(SESSION_ID.into());
        }
        let mut p = Protocol::new(cfg);
        let mut writes = vec![p.initial()];
        writes.extend(p.receive(initialized()).unwrap().write);
        writes.extend(p.receive(model_list()).unwrap().write);
        let step = p.receive(session_result()).unwrap();
        assert_eq!(step.events[0].kind, "session");
        assert_eq!(step.events[0].text, SESSION_ID);
        writes.extend(step.write);
        if resume {
            writes.extend(p.receive(json!({"jsonrpc":"2.0","id":APPROVAL_MODE,"result":{"commandId":"c","status":"accepted","applyOutcome":"completed"}})).unwrap().write);
            // A resumed session pins the resolved model through `session/setModel`.
            if p.muse.model.is_some() {
                writes.extend(p.receive(json!({"jsonrpc":"2.0","id":MODEL,"result":{"commandId":"c","status":"accepted"}})).unwrap().write);
            }
        }
        p.receive(turn_result()).unwrap();
        (p, writes)
    }

    fn is_v7(id: &Value) -> bool {
        uuid::Uuid::parse_str(id.as_str().unwrap()).unwrap().get_version_num() == 7
    }

    fn frame(method: &str, params: Value) -> Value {
        let mut params = params;
        params["sessionId"] = json!(SESSION_ID);
        json!({"jsonrpc":"2.0","method":method,"params":params})
    }

    #[test]
    fn completed_reasoning_items_surface_as_thinking_events() {
        let (mut p, _) = started("ask", "default", false);
        let step = p.receive(frame("item/completed", json!({"item":{"itemId":"r","kind":"reasoning","turnId":TURN_ID,"status":"completed","text":"Weighing options"}}))).unwrap();
        assert!(step.events.iter().any(|e| e.kind == "thinking" && e.text == "Weighing options"));
    }

    #[test]
    fn modes_map_to_wire_approval_modes_and_process_sandbox_flags() {
        assert_eq!(approval_mode("ask"), "promptUnmatched");
        assert_eq!(approval_mode("auto"), "onRequest");
        assert_eq!(approval_mode("plan"), "denyUnmatched");
        assert_eq!(approval_mode("full"), "allowAll");
        assert_eq!(sandbox_args("plan"), ["--disable-write", "--disable-shell"]);
        assert_eq!(sandbox_args("full"), ["--disable-sandbox"]);
        assert!(sandbox_args("ask").is_empty() && sandbox_args("auto").is_empty());
        let mut command = Command::new("muse");
        let mut cfg = super::super::tests::config("muse");
        cfg.mode = "full".into();
        configure(&mut command, &cfg);
        let args: Vec<_> = command.as_std().get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args, ["serve", "--disable-sandbox"]);
        // With telemetry off, the opt-out follows `serve`: Muse refuses root options before it.
        super::super::privacy::FORCE.with(|force| force.set(Some(true)));
        let mut command = Command::new("muse");
        configure(&mut command, &cfg);
        super::super::privacy::FORCE.with(|force| force.set(None));
        let args: Vec<_> = command.as_std().get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args, ["serve", "-c", "telemetry.enabled=false", "--disable-sandbox"]);
    }

    #[test]
    fn new_session_starts_with_mode_model_and_tools_then_streams_the_turn() {
        let mut cfg = super::super::tests::config("muse");
        cfg.model = "muse-spark-1.3".into();
        cfg.reasoning_effort = Some("low".into());
        let mut p = Protocol::new(cfg);
        p.mcp_server = Some(json!({"type":"http","name":"pandacode_architect","url":"http://127.0.0.1:9/mcp","headers":[{"name":"Authorization","value":"Bearer t"}]}));
        assert_eq!(p.initial()["params"]["capabilities"]["requestedCapabilities"][0], "sessionMcp");
        let writes = p.receive(initialized()).unwrap().write;
        assert_eq!(writes[0]["method"], "initialized");
        assert_eq!(writes[1]["method"], "model/list");
        let start = p.receive(model_list()).unwrap().write.remove(0);
        assert_eq!(start["method"], "session/start");
        assert!(is_v7(&start["params"]["commandId"]));
        assert_eq!(start["params"]["approvalMode"], "promptUnmatched");
        assert_eq!(start["params"]["modelId"], "muse-spark-1.3");
        assert_eq!(start["params"]["workspaceRoot"], "/tmp");
        assert!(start["params"].get("permissionProfile").is_none(), "only full access sends the profile");
        let server = &start["params"]["config"]["mcpServers"]["pandacode_architect"];
        assert_eq!(server["transport"], "streamableHttp");
        assert_eq!(server["headers"]["Authorization"], "Bearer t");
        let turn = p.receive(session_result()).unwrap().write;
        assert_eq!(turn[0]["method"], "turn/start");
        assert_eq!(turn[0]["params"]["sessionId"], SESSION_ID);
        assert_eq!(turn[0]["params"]["reasoningEffort"], "low");
        assert_eq!(turn[0]["params"]["input"], json!([{"type":"text","text":"Explain this project"}]));
        p.receive(turn_result()).unwrap();

        // Recorded frames of a turn answering "hi".
        let item = "ee208876-6212-48ea-85ee-148fbff061a4";
        p.receive(frame("turn/started", json!({"turnId":TURN_ID,"commandId":TURN_ID}))).unwrap();
        p.receive(frame("item/started", json!({"item":{"itemId":"r","kind":"reminderChild","turnId":TURN_ID,"revision":1,"status":"inProgress","fallbackText":"Reminder child session"}}))).unwrap();
        p.receive(frame("item/started", json!({"item":{"itemId":item,"kind":"agentMessage","turnId":TURN_ID,"revision":1,"status":"inProgress","text":""}}))).unwrap();
        let step = p.receive(frame("item/delta", json!({"itemId":item,"field":"text","delta":"hi"}))).unwrap();
        assert!(step.events.iter().any(|e| e.kind == "text" && e.text == "hi"));
        let step = p.receive(frame("item/completed", json!({"item":{"itemId":item,"kind":"agentMessage","turnId":TURN_ID,"revision":2,"status":"completed","text":"hi","messagePhase":"finalAnswer"}}))).unwrap();
        assert!(!step.events.iter().any(|e| e.kind == "text"), "the snapshot does not repeat streamed text");
        let step = p.receive(frame("session/contextUsage", json!({"windowTokens":1007997,"usedTokens":31669,"pressure":"normal"}))).unwrap();
        assert_eq!(step.events[0].kind, "usage");
        assert_eq!(step.events[0].data.as_ref().unwrap()["usedTokens"], 31669);
        let step = p.receive(frame("turn/foregroundCompleted", json!({"turnId":TURN_ID,"blockingAgents":["goal-reminder"]}))).unwrap();
        assert!(!step.done, "blocking reminders still run");
        let step = p.receive(frame("turn/completed", json!({"turnId":TURN_ID,"terminal":"completed","durationMs":10826}))).unwrap();
        assert!(step.done);
    }

    #[test]
    fn resume_applies_mode_and_model_before_the_turn() {
        let (_, writes) = started("plan", "muse-wonder-1.0", true);
        let methods: Vec<_> = writes.iter().filter_map(|w| w["method"].as_str()).collect();
        assert_eq!(methods, ["initialize", "initialized", "model/list", "session/resume", "session/setApprovalMode", "session/setModel", "turn/start"]);
        assert_eq!(writes[3]["params"]["sessionId"], SESSION_ID);
        assert!(writes[3]["params"].get("permissionProfile").is_none(), "only full access sends the profile");
        assert_eq!(writes[4]["params"]["mode"], "denyUnmatched");
        assert_eq!(writes[5]["params"]["model"]["modelId"], "muse-wonder-1.0");
        // Plan mode also tells the model to stay read-only.
        assert!(writes[6]["params"]["input"][0]["text"].as_str().unwrap().starts_with(acp::READ_ONLY_PLAN_PREFIX));
    }

    #[test]
    fn default_pins_the_catalog_default_instead_of_trusting_muses_resolution() {
        // Muse's internal default selection produced an invalid model once; the
        // catalog's own `isDefault` entry is pinned explicitly instead.
        let (_, writes) = started("ask", "default", false);
        let start = &writes[3];
        assert_eq!(start["method"], "session/start");
        assert_eq!(start["params"]["modelId"], "muse-wonder-1.0");
        // A resumed session pins the same model through `session/setModel`.
        let (_, writes) = started("ask", "default", true);
        assert_eq!(writes[3]["method"], "session/resume");
        assert!(writes[3]["params"].get("modelId").is_none(), "resume pins via setModel");
        assert_eq!(writes[5]["params"]["model"]["modelId"], "muse-wonder-1.0");
    }

    #[test]
    fn a_model_the_catalog_no_longer_lists_falls_back_with_a_note() {
        let run = |catalog: Value, model: &str| {
            let mut cfg = super::super::tests::config("muse");
            cfg.model = model.into();
            let mut p = Protocol::new(cfg);
            p.receive(initialized()).unwrap();
            p.receive(catalog).unwrap()
        };
        // A retired model (not in the recorded 1.4.25 catalog) falls back to the
        // catalog's default with a status note.
        let step = run(model_list(), "muse-spark-1.1");
        assert_eq!(step.events[0].kind, "status");
        assert_eq!(step.events[0].text, "Muse Code does not offer the model `muse-spark-1.1`; using `muse-wonder-1.0`");
        let start = &step.write[0];
        assert_eq!(start["params"]["modelId"], "muse-wonder-1.0");
        // With no `isDefault` entry the fallback is Muse's own default (no modelId).
        let mut no_default = model_list();
        for entry in no_default["result"]["models"].as_array_mut().unwrap() {
            entry["isDefault"] = json!(false);
        }
        let step = run(no_default, "muse-spark-1.1");
        assert_eq!(step.events[0].text, "Muse Code does not offer the model `muse-spark-1.1`; using Muse's default");
        assert!(step.write[0]["params"].get("modelId").is_none());
        // A model the catalog offers is kept exactly as configured.
        let step = run(model_list(), "muse-wonder-full-1.0");
        assert!(step.events.is_empty());
        assert_eq!(step.write[0]["params"]["modelId"], "muse-wonder-full-1.0");
    }

    #[test]
    fn a_refused_or_unreadable_catalog_still_starts_the_session() {
        let run = |answer: Value, model: &str| {
            let mut cfg = super::super::tests::config("muse");
            cfg.model = model.into();
            let mut p = Protocol::new(cfg);
            p.receive(initialized()).unwrap();
            p.receive(answer).unwrap()
        };
        // A refused `model/list` is non-fatal: the configured model runs as before.
        let step = run(json!({"jsonrpc":"2.0","id":MODELS,"error":{"code":-32601,"message":"model list unavailable"}}), "muse-spark-1.3");
        assert!(step.events.is_empty());
        assert_eq!(step.write[0]["method"], "session/start");
        assert_eq!(step.write[0]["params"]["modelId"], "muse-spark-1.3");
        // A malformed result behaves the same, and `default` omits modelId.
        let step = run(json!({"jsonrpc":"2.0","id":MODELS,"result":{"models":"nope"}}), "default");
        assert!(step.events.is_empty());
        assert!(step.write[0]["params"].get("modelId").is_none());
    }

    #[test]
    fn missing_login_fails_with_the_muse_login_hint() {
        let (mut p, _) = started("ask", "default", false);
        let error = p.receive(frame("turn/completed", json!({"turnId":TURN_ID,"terminal":"failed","reason":"not logged in: run /login to add an API key","error":{"kind":"authRequired","message":"not logged in: run /login to add an API key","retryable":false}}))).err().unwrap();
        assert_eq!(error, format!("{SIGN_IN}\nMuse Code said: not logged in: run /login to add an API key"));
        // Without a reason the hint stands alone.
        let (mut p, _) = started("ask", "default", false);
        let error = p.receive(frame("turn/completed", json!({"turnId":TURN_ID,"terminal":"failed","error":{"kind":"authRequired"}}))).err().unwrap();
        assert_eq!(error, SIGN_IN);
        let (mut p, _) = started("ask", "default", false);
        let step = p.receive(frame("turn/completed", json!({"turnId":TURN_ID,"terminal":"failed","error":{"kind":"modelError","message":"quota","retryable":false,"quota":{"limitKind":"tierLimit","resetsAtMs":1792739112000_i64}}}))).unwrap();
        assert_eq!(step.events[0].kind, "limited");
        assert_eq!(step.failure.as_deref(), Some("quota"));
    }

    #[test]
    fn keychain_timeout_promotes_to_its_own_retry_reason() {
        // Issue #667: the Keychain sentence only ever appears on Muse's stderr.
        let stderr = "muse serve: exit reason recorded: stdin_closed\nmacOS Keychain didn't answer within 5 seconds, so Muse Code couldn't read your saved meta login. Your login is still saved; try again.";
        let reason = keychain_timeout(stderr).unwrap();
        assert_eq!(reason, "macOS Keychain didn't answer within 5 seconds, so Muse Code couldn't read your saved meta login. Your login is still saved; try again.");
        let shown = format!("{KEYCHAIN_RETRY}\nMuse Code said: {reason}");
        assert!(shown.contains("Your login is still saved"));
        assert!(shown.contains("send this turn again"));
        assert!(!shown.contains("muse login"));
        // A genuine not-logged-in stderr keeps the sign-in wording.
        assert_eq!(keychain_timeout("muse: not logged in\n"), None);
    }

    #[test]
    fn keychain_reason_is_bounded_like_other_auth_reasons() {
        let long = format!("macOS Keychain didn't answer within 5 seconds. {}", "detail ".repeat(200));
        let reason = keychain_timeout(&long).unwrap();
        assert!(reason.chars().count() <= AUTH_REASON_LIMIT);
    }

    #[test]
    fn tool_calls_show_arguments_output_and_write_provenance() {
        let (mut p, _) = started("ask", "default", false);
        let item = json!({"itemId":"t1","kind":"toolCall","turnId":TURN_ID,"revision":1,"status":"inProgress","tool":"bash","callId":"call_1","args":"{\"command\":\"touch a.txt\",\"description\":\"Create empty file a.txt\"}"});
        let step = p.receive(frame("item/started", json!({"item":item}))).unwrap();
        let tool = step.events[0].tool.as_ref().unwrap();
        assert_eq!((tool.name.as_str(), tool.status.as_str()), ("bash", "running"));
        assert!(tool.input.contains("touch a.txt"));
        assert_eq!(tool.write_paths, Some(vec![]));
        let mut done = item.clone();
        done["status"] = json!("completed");
        done["visibleOutput"] = json!("{\"exit_code\": 0}");
        let step = p.receive(frame("item/completed", json!({"item":done}))).unwrap();
        let tool = step.events[0].tool.as_ref().unwrap();
        assert_eq!(tool.status, "completed");
        assert!(tool.output.contains("exit_code"));
        assert_eq!(write_paths("write_file", &json!({"path":"src/a.rs"})), Some(vec!["src/a.rs".into()]));
        assert_eq!(write_paths("apply_patch", &json!({"input":"*** Begin Patch\n*** Update File: b.rs\n*** End Patch"})), Some(vec!["b.rs".into()]));
        assert_eq!(write_paths("read_file", &json!({"path":"a"})), None);
    }

    /// Recorded `approval/request` for a sandbox escalation.
    fn approval_request() -> Value {
        json!({"jsonrpc":"2.0","id":1,"method":"approval/request","params":{"sessionId":SESSION_ID,"approvalId":"01a16683-f9d7-70e2-b1f4-2fb1747918af","turnId":TURN_ID,"taskId":"01a16683-f9d7-70e2-b1f4-2fb1747918af","itemId":"01a16683-f9d7-70e2-b1f4-2fb1747918af","toolCallId":"call_1","toolName":"bash","rawArgs":"{\"command\":\"git config --global user.musetest yes\",\"sandbox_permissions\":\"require_escalated\"}","viewCursor":"v4:x:30","subject":{"kind":"shell","command":"git config --global user.musetest yes","workspaceRoot":"/private/tmp/ws","stages":[]},"currentRequirementId":{"approvalId":"01a16683-f9d7-70e2-b1f4-2fb1747918af","sourceIndex":0},"availableChoices":[{"choiceId":"allow_once","label":"Allow once","decision":"approved","scope":"once"},{"choiceId":"abort","label":"Reject","decision":"abort","scope":"once","acceptsFeedback":true}],"protectedWrite":false,"judgeEscalated":false}})
    }

    #[test]
    fn approvals_are_acknowledged_shown_and_decided_with_an_offered_choice() {
        for approved in [true, false] {
            let (mut p, _) = started("ask", "default", false);
            let step = p.receive(approval_request()).unwrap();
            assert_eq!(step.write[0], json!({"jsonrpc":"2.0","id":1,"result":{}}));
            let event = &step.events[0];
            assert_eq!(event.kind, "approval");
            assert_eq!(event.text, "Run `git config --global user.musetest yes`");
            let step = p.approval_step(event.request_id.as_ref().unwrap(), approved);
            let decide = &step.write[0];
            assert_eq!(decide["method"], "approval/decide");
            assert_eq!(decide["params"]["choiceId"], if approved { "allow_once" } else { "abort" });
            assert_eq!(decide["params"]["requirementId"]["sourceIndex"], 0);
            assert!(is_v7(&decide["params"]["commandId"]));
        }
        // Muse's judge resolving first closes the prompt.
        let (mut p, _) = started("ask", "default", false);
        p.receive(approval_request()).unwrap();
        let step = p.receive(frame("approval/resolved", json!({"approvalId":"01a16683-f9d7-70e2-b1f4-2fb1747918af","decision":"approved","resolvedBy":"llmJudge"}))).unwrap();
        assert_eq!(step.events[0].kind, "approval_cancelled");
        assert!(p.pending.is_empty());
    }

    #[test]
    fn questions_use_the_shared_form_and_answer_with_labels_or_free_text() {
        let (mut p, _) = started("ask", "default", false);
        let request = json!({"jsonrpc":"2.0","id":1,"method":"userInput/request","params":{"sessionId":SESSION_ID,"userInputId":"01a16681-cd7e-76c0-ace5-1e54691d6731","turnId":TURN_ID,"itemId":"i","toolCallId":"call_2","toolName":"request_user_input","viewCursor":"v","questions":[{"id":"color_pref","header":"Color","question":"Do you prefer red or blue?","selection":{"mode":"single"},"options":[{"label":"Red"},{"label":"Blue"}]}]}});
        let step = p.receive(request.clone()).unwrap();
        assert_eq!(step.write[0]["result"], json!({}));
        let event = &step.events[0];
        assert_eq!(event.kind, "input_request");
        assert_eq!(event.data.as_ref().unwrap()["questions"][0]["options"][1]["label"], "Blue");
        let id = event.request_id.clone().unwrap();
        let step = p.muse_user_input(&id, json!({"answers":{"color_pref":["Red"]}})).unwrap();
        let answer = &step.write[0];
        assert_eq!(answer["method"], "userInput/answer");
        assert_eq!(answer["params"]["userInputId"], "01a16681-cd7e-76c0-ace5-1e54691d6731");
        assert_eq!(answer["params"]["answers"], json!([{"questionId":"color_pref","selectedLabel":"Red"}]));

        let step = p.receive(request).unwrap();
        let id = step.events[0].request_id.clone().unwrap();
        let step = p.muse_user_input(&id, json!({"answers":{"color_pref":["Green"]}})).unwrap();
        assert_eq!(step.write[0]["params"]["answers"][0]["freeText"], "Green");
        // Stopping cancels an open question instead of sending a malformed reply.
        let (mut p, _) = started("ask", "default", false);
        let step = p.receive(json!({"jsonrpc":"2.0","id":2,"method":"userInput/request","params":{"sessionId":SESSION_ID,"userInputId":"u2","questions":[{"id":"q","header":"","question":"Which?","selection":{"mode":"single"},"options":[{"label":"A"}]}]}})).unwrap();
        assert_eq!(step.events[0].kind, "input_request");
        let step = p.cancel_requests();
        assert_eq!(step.write[0]["method"], "userInput/cancel");
    }

    fn steer_statuses(step: &Step) -> Vec<(String, String)> {
        step.events.iter().filter(|e| e.kind == "steer").map(|e| {
            let data = e.data.as_ref().unwrap();
            (data["status"].as_str().unwrap().to_owned(), data["mode"].as_str().unwrap().to_owned())
        }).collect()
    }

    fn pair(status: &str, mode: &str) -> (String, String) {
        (status.into(), mode.into())
    }

    #[test]
    fn steers_target_the_turn_and_a_late_steer_keeps_the_run_open() {
        let (mut p, _) = started("ask", "default", false);
        let (tx, mut reply) = tokio::sync::oneshot::channel();
        let step = p.steer("s1".into(), "Actually keep it to 4 lines.".into(), tx);
        let steer = &step.write[0];
        assert_eq!(steer["method"], "turn/steer");
        assert_eq!(steer["params"]["expectedTurnId"], TURN_ID);
        let command = steer["params"]["commandId"].as_str().unwrap().to_owned();
        let step = p.receive(json!({"jsonrpc":"2.0","id":steer["id"],"result":{"commandId":command,"status":"accepted","turnId":TURN_ID}})).unwrap();
        assert_eq!(steer_statuses(&step), [pair("pending", "live")]);
        assert_eq!(reply.try_recv().unwrap().unwrap(), json!({"steered":true,"id":"s1","mode":"live"}));
        // Recorded: the turn ended before taking the steer, which then ran as its own turn.
        let step = p.receive(frame("turn/completed", json!({"turnId":TURN_ID,"terminal":"completed"}))).unwrap();
        assert!(!step.done);
        let step = p.receive(frame("turn/started", json!({"turnId":command,"commandId":command}))).unwrap();
        assert_eq!(steer_statuses(&step), [pair("delivered", "live")]);
        let step = p.receive(frame("turn/completed", json!({"turnId":command,"terminal":"completed"}))).unwrap();
        assert!(step.done);
        assert_eq!(p.cancel()["params"]["turnId"], json!(command));
        assert_eq!(p.cancel()["method"], "turn/interrupt");
    }

    #[test]
    fn steers_without_a_running_turn_become_the_next_turn_of_the_session() {
        // Before the opening turn has an id: held, not refused.
        let mut cfg = super::super::tests::config("muse");
        cfg.reasoning_effort = Some("low".into());
        let mut p = Protocol::new(cfg);
        p.receive(initialized()).unwrap();
        p.receive(model_list()).unwrap();
        p.receive(session_result()).unwrap();
        let (tx, mut early) = tokio::sync::oneshot::channel();
        let step = p.steer("s1".into(), "first steer".into(), tx);
        assert!(step.write.is_empty());
        assert_eq!(steer_statuses(&step), [pair("pending", "next-turn")]);
        assert_eq!(early.try_recv().unwrap().unwrap()["mode"], "next-turn");
        p.receive(turn_result()).unwrap();
        // A steer that loses the race with the turn's end is refused by Muse, then held too.
        let (tx, mut late) = tokio::sync::oneshot::channel();
        let steer = p.steer("s2".into(), "second steer".into(), tx).write.remove(0);
        let end = p.receive(frame("turn/completed", json!({"turnId":TURN_ID,"terminal":"completed"}))).unwrap();
        assert!(!end.done, "the run waits for the steer's answer");
        let next = p.receive(json!({"jsonrpc":"2.0","id":steer["id"],"error":{"code":-32030,"message":"expected turn is not running","data":{"kind":"commandRejected"}}})).unwrap();
        assert_eq!(late.try_recv().unwrap().unwrap()["mode"], "next-turn");
        assert!(!next.done, "the run continues with the steered turn");
        let turn = next.write.iter().find(|frame| frame["method"] == "turn/start").expect("next turn");
        assert_eq!(turn["params"]["sessionId"], SESSION_ID);
        assert_eq!(turn["params"]["input"], json!([{"type":"text","text":"first steer\n\nsecond steer"}]));
        assert_eq!(turn["params"]["reasoningEffort"], "low");
        assert_eq!(steer_statuses(&next), [pair("pending", "next-turn"), pair("delivered", "next-turn"), pair("delivered", "next-turn")]);
        let next_turn = "01a166b0-0000-7000-8000-000000000001";
        p.receive(json!({"jsonrpc":"2.0","id":6,"result":{"commandId":next_turn,"status":"accepted","turnId":next_turn,"startedNewTurn":true,"disposition":"started"}})).unwrap();
        assert!(p.receive(frame("turn/completed", json!({"turnId":next_turn,"terminal":"completed"}))).unwrap().done);
    }

    #[test]
    fn a_failed_run_reports_steers_it_never_delivered() {
        let (mut p, _) = started("ask", "default", false);
        let (tx, _reply) = tokio::sync::oneshot::channel();
        let steer = p.steer("s1".into(), "never taken".into(), tx).write.remove(0);
        let command = steer["params"]["commandId"].as_str().unwrap().to_owned();
        p.receive(json!({"jsonrpc":"2.0","id":steer["id"],"result":{"commandId":command,"status":"accepted","turnId":TURN_ID}})).unwrap();
        assert!(p.receive(frame("turn/completed", json!({"turnId":TURN_ID,"terminal":"cancelled"}))).is_err());
        let events = p.steers_ended(false);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data.as_ref().unwrap()["status"], "failed");
    }

    #[test]
    fn a_leading_slash_runs_a_listed_skill_as_a_skill_part() {
        let mut cfg = super::super::tests::config("muse");
        cfg.prompt = "/review focus on tests".into();
        let mut p = Protocol::new(cfg);
        p.receive(initialized()).unwrap();
        p.receive(model_list()).unwrap();
        let step = p.receive(session_result()).unwrap();
        assert_eq!(step.write[0]["method"], "skill/list");
        let step = p.receive(json!({"jsonrpc":"2.0","id":5,"result":{"skills":[{"selector":"review","displayName":"review","description":"Review","source":"user"}]}})).unwrap();
        assert_eq!(step.write[0]["params"]["input"], json!([{"type":"skill","selector":"review","arguments":"focus on tests"}]));
        let mut cfg = super::super::tests::config("muse");
        cfg.prompt = "/unknown thing".into();
        let mut p = Protocol::new(cfg);
        p.receive(initialized()).unwrap();
        p.receive(model_list()).unwrap();
        p.receive(session_result()).unwrap();
        let step = p.receive(json!({"jsonrpc":"2.0","id":5,"result":{"skills":[]}})).unwrap();
        assert_eq!(step.write[0]["params"]["input"][0]["text"], "/unknown thing");
    }

    #[test]
    fn catalog_lists_models_with_their_reasoning_tiers() {
        let models = parse_models(&json!({"providerId":"meta","profileId":"tbh","source":"providerCatalog","models":[
            {"modelId":"muse-wonder-1.0","displayLabel":"muse-wonder-1.0","providerId":"meta","releaseDate":"2026-10-12","description":null,"contextLimit":1007997,"outputLimit":128000,"cost":null,"isActive":false,"isDefault":true,"variants":["minimal","low","medium","high","xhigh","max"],"reasoningEffortVariants":[],"defaultReasoningEffort":"high"},
            {"modelId":"muse-spark-1.2","displayLabel":"muse-spark-1.2","description":null,"contextLimit":1007997,"isDefault":false,"variants":["minimal","low","medium","high","xhigh"],"defaultReasoningEffort":"high"}
        ]})).unwrap();
        assert_eq!(models[0].id, "default");
        assert_eq!(models[1].id, "muse-wonder-1.0");
        assert_eq!(models[1].reasoning_efforts.len(), 6);
        assert_eq!(models[1].default_reasoning_effort.as_deref(), Some("high"));
        assert_eq!(models[1].context_window, Some(1007997));
        assert_eq!(models[2].reasoning_efforts.last().unwrap().id, "xhigh");
        assert!(parse_models(&json!({"models":[{"modelId":""}]})).is_err());
    }

    #[test]
    fn frames_for_other_sessions_and_unknown_requests_are_ignored_or_refused() {
        let (mut p, _) = started("ask", "default", false);
        let step = p.receive(json!({"jsonrpc":"2.0","method":"item/delta","params":{"sessionId":"child","itemId":"x","field":"text","delta":"no"}})).unwrap();
        assert!(step.events.is_empty());
        let step = p.receive(json!({"jsonrpc":"2.0","id":9,"method":"computerUse/whatever","params":{}})).unwrap();
        assert_eq!(step.write[0]["error"]["code"], -32601);
    }

    #[test]
    fn colab_mcp_rides_as_an_optional_stdio_session_server() {
        let colab = super::super::mcp_host::acp_mcp_servers(&[super::super::mcp_host::Stdio::new(
            super::super::mcp_host::COLAB_MCP,
            "/bin/uvx".into(),
            vec!["colab-mcp".into()],
        )]);
        let bridge = json!({"type":"http","name":"pandacode_architect","url":"http://127.0.0.1:9/mcp","headers":[{"name":"Authorization","value":"Bearer t"}]});
        let start = |bridge: Option<Value>, extra: Vec<Value>| {
            let mut p = Protocol::new(super::super::tests::config("muse"));
            p.mcp_server = bridge;
            p.extra_mcp_servers = extra;
            p.receive(initialized()).unwrap();
            p.receive(model_list()).unwrap().write.remove(0)
        };
        let with = start(Some(bridge.clone()), colab.clone());
        let servers = &with["params"]["config"]["mcpServers"];
        assert_eq!(servers["pandacode_architect"]["transport"], "streamableHttp");
        assert_eq!(servers["colab-mcp"], json!({"transport":"stdio","command":"/bin/uvx","args":["colab-mcp"],"mode":"optional"}));
        // Colab alone still attaches.
        let alone = start(None, colab);
        assert_eq!(alone["params"]["config"]["mcpServers"].as_object().unwrap().len(), 1);
        assert_eq!(alone["params"]["config"]["mcpServers"]["colab-mcp"]["transport"], "stdio");
        // Off by default: the session carries exactly the bridge, and nothing without one.
        let without = start(Some(bridge.clone()), Vec::new());
        assert_eq!(without["params"]["config"], json!({"mcpServers":mcp_servers(&bridge)}));
        assert!(start(None, Vec::new())["params"].get("config").is_none());
    }

    #[test]
    fn resume_reattaches_pandacode_tools_as_session_mcp() {
        let mut cfg = super::super::tests::config("muse");
        cfg.resume_id = Some(SESSION_ID.into());
        let mut p = Protocol::new(cfg);
        p.mcp_server = Some(json!({"type":"http","name":"pandacode_architect","url":"http://127.0.0.1:9/mcp","headers":[{"name":"Authorization","value":"Bearer fresh"}]}));
        p.receive(initialized()).unwrap();
        let resume = p.receive(model_list()).unwrap().write.remove(0);
        assert_eq!(resume["method"], "session/resume");
        let server = &resume["params"]["config"]["mcpServers"]["pandacode_architect"];
        assert_eq!(server["url"], "http://127.0.0.1:9/mcp");
        assert_eq!(server["headers"]["Authorization"], "Bearer fresh");
    }

    #[test]
    fn a_refused_resume_starts_a_fresh_session_with_the_same_setup() {
        let mut cfg = super::super::tests::config("muse");
        cfg.mode = "full".into();
        cfg.model = "muse-spark-1.3".into();
        cfg.resume_id = Some(SESSION_ID.into());
        let mut p = Protocol::new(cfg);
        p.mcp_server = Some(json!({"type":"http","name":"pandacode_architect","url":"http://127.0.0.1:9/mcp","headers":[]}));
        p.receive(initialized()).unwrap();
        p.receive(model_list()).unwrap();
        // Muse cannot resume the saved session (its files are gone, say): the
        // run starts a fresh session with the same setup instead of failing.
        let step = p.receive(json!({"jsonrpc":"2.0","id":SESSION,"error":{"code":-32004,"message":"session file not found"}})).unwrap();
        let note = &step.events[0];
        assert_eq!(note.kind, "note");
        assert_eq!(note.text, "Saved session could not be resumed; started a fresh session.");
        let start = &step.write[0];
        assert_eq!(start["method"], "session/start");
        assert_eq!(start["params"]["workspaceRoot"], "/tmp");
        assert_eq!(start["params"]["approvalMode"], "allowAll");
        assert_eq!(start["params"]["modelId"], "muse-spark-1.3");
        assert_eq!(start["params"]["permissionProfile"], ":unrestricted");
        assert_eq!(start["params"]["config"]["mcpServers"]["pandacode_architect"]["url"], "http://127.0.0.1:9/mcp");
        // The fresh session reaches the turn like any start (no setApprovalMode).
        let step = p.receive(session_result()).unwrap();
        assert_eq!(step.write[0]["method"], "turn/start");
        // The fresh session's own refusal still fails the run.
        let error = p.receive(json!({"jsonrpc":"2.0","id":SESSION,"error":{"code":-32001,"message":"workspace unavailable"}})).err().unwrap();
        assert!(error.contains("workspace unavailable"));
        // Without a saved session there is no fallback: the refusal fails at once.
        let mut cfg = super::super::tests::config("muse");
        cfg.model = "muse-spark-1.3".into();
        let mut p = Protocol::new(cfg);
        p.receive(initialized()).unwrap();
        p.receive(model_list()).unwrap();
        let error = p.receive(json!({"jsonrpc":"2.0","id":SESSION,"error":{"code":-32004,"message":"workspace unavailable"}})).err().unwrap();
        assert!(error.contains("workspace unavailable"));
    }

    #[test]
    fn a_refused_resume_keeps_the_session_when_fresh_fallback_is_forbidden() {
        let mut cfg = super::super::tests::config("muse");
        cfg.resume_id = Some(SESSION_ID.into());
        cfg.no_fresh_resume_fallback = true;
        let mut p = Protocol::new(cfg);
        p.receive(initialized()).unwrap();
        p.receive(model_list()).unwrap();
        let message = "session file not found";
        let refusal = json!({"jsonrpc":"2.0","id":SESSION,"error":{"code":-32004,"message":message}});
        assert_eq!(p.receive(refusal.clone()).err().as_deref(), Some(message));
        assert_eq!(p.config.resume_id.as_deref(), Some(SESSION_ID));
        // The error path must not enqueue a fresh session or a recovery note.
        let mut step = Step::default();
        assert_eq!(p.muse_session_error(&refusal, message, &mut step).err().as_deref(), Some(message));
        assert!(step.write.is_empty());
        assert!(step.events.is_empty());
    }

    #[test]
    fn a_degraded_event_log_resume_starts_a_fresh_session() {
        let mut cfg = super::super::tests::config("muse");
        cfg.resume_id = Some(SESSION_ID.into());
        cfg.no_fresh_resume_fallback = false;
        let mut p = Protocol::new(cfg);
        p.receive(initialized()).unwrap();
        p.receive(model_list()).unwrap();
        let message = "internal error: classify turns: session fork rejected: MalformedJsonl: run 01a22c10-214b-77e1-83d0-91d63001428e: record c140f6c6-4f18-50c3-90c6-fbde652d40f4 at sequence 475 needs the run's Started prompt but precedes it: event_log_degraded";
        let step = p.receive(json!({"jsonrpc":"2.0","id":SESSION,"error":{"code":-32603,"message":message}})).unwrap();
        assert_eq!(step.events.len(), 1);
        assert_eq!(step.events[0].kind, "note");
        assert_eq!(step.events[0].text, "Saved session could not be resumed; started a fresh session.");
        assert_eq!(step.write.len(), 1);
        assert_eq!(step.write[0]["method"], "session/start");
        assert!(p.config.resume_id.is_none());
    }

    /// Recorded `userInput/request` with a multi-select question (Muse 1.4.12).
    fn multi_select_request() -> Value {
        json!({"jsonrpc":"2.0","id":1,"method":"userInput/request","params":{"sessionId":SESSION_ID,"userInputId":"01a166a3-7c4a-7a20-963b-428d600daa92","turnId":TURN_ID,"itemId":"01a166a3-7c4a-7a20-963b-428d600daa92","toolCallId":"call_01a166a3772775eea5640b1ef0ec4ef4","toolName":"request_user_input","viewCursor":"v4:x:9","questions":[{"id":"which-fruits","header":"Fruits","question":"Which fruits?","selection":{"mode":"multiple","minSelections":1,"maxSelections":3},"options":[{"label":"Apple"},{"label":"Banana"},{"label":"Cherry"}]}]}})
    }

    #[test]
    fn multi_select_questions_keep_their_mode_and_answer_with_every_label() {
        let (mut p, _) = started("ask", "default", false);
        let step = p.receive(multi_select_request()).unwrap();
        let event = &step.events[0];
        let question = &event.data.as_ref().unwrap()["questions"][0];
        assert_eq!(question["multiSelect"], true);
        assert_eq!(question["maxSelections"], 3);
        let id = event.request_id.clone().unwrap();
        // An empty selection is refused before anything is sent.
        assert!(p.muse_user_input(&id, json!({"answers":{"which-fruits":[]}})).is_err());
        let step = p.muse_user_input(&id, json!({"answers":{"which-fruits":["Apple","Cherry","Kiwi"]}})).unwrap();
        // The answer Muse accepted in the recording, plus the typed one as free text.
        assert_eq!(step.write[0]["method"], "userInput/answer");
        assert_eq!(step.write[0]["params"]["answers"], json!([{"questionId":"which-fruits","selectedLabels":["Apple","Cherry"],"freeText":"Kiwi"}]));
        // A single-answer question still takes exactly one.
        let (mut p, _) = started("ask", "default", false);
        let mut single = multi_select_request();
        single["params"]["questions"][0]["selection"] = json!({"mode":"single"});
        let id = p.receive(single).unwrap().events[0].request_id.clone().unwrap();
        assert!(p.muse_user_input(&id, json!({"answers":{"which-fruits":["Apple","Banana"]}})).is_err());
        let step = p.muse_user_input(&id, json!({"answers":{"which-fruits":["Banana"]}})).unwrap();
        assert_eq!(step.write[0]["params"]["answers"], json!([{"questionId":"which-fruits","selectedLabel":"Banana"}]));
    }

    #[test]
    fn approval_events_report_which_decisions_are_offered() {
        let (mut p, _) = started("ask", "default", false);
        let event = p.receive(approval_request()).unwrap().events.remove(0);
        assert_eq!(event.data.unwrap()["museChoices"], json!({"approve":true,"deny":true}));
        // Recorded choices with only a reject: a worker declines and Muse continues.
        let mut reject_only = approval_request();
        reject_only["params"]["availableChoices"] = json!([{"choiceId":"abort","label":"Reject","decision":"abort","scope":"once","acceptsFeedback":true}]);
        let (mut p, _) = started("ask", "default", false);
        let event = p.receive(reject_only).unwrap().events.remove(0);
        assert_eq!(event.data.as_ref().unwrap()["museChoices"], json!({"approve":false,"deny":true}));
        let id = event.request_id.unwrap();
        assert_eq!(p.approval_step(&id, false).write[0]["params"]["choiceId"], "abort");
        assert!(!p.pending.contains_key(&id));
    }

    #[test]
    fn full_mode_takes_the_offered_one_time_approval_without_asking() {
        // Full access already ran `--disable-sandbox` and set `allowAll`; a prompt
        // that still arrives (this recorded sandbox escalation) approves itself.
        let (mut p, _) = started("full", "default", false);
        let step = p.receive(approval_request()).unwrap();
        assert_eq!(step.write[0], json!({"jsonrpc":"2.0","id":1,"result":{}}));
        let decide = &step.write[1];
        assert_eq!(decide["method"], "approval/decide");
        assert_eq!(decide["params"]["approvalId"], "01a16683-f9d7-70e2-b1f4-2fb1747918af");
        assert_eq!(decide["params"]["choiceId"], "allow_once");
        assert!(is_v7(&decide["params"]["commandId"]));
        assert!(!step.events.iter().any(|e| e.kind == "approval"), "full access does not ask");
        assert!(p.pending.is_empty());
        // When both one-time and session grants are offered, the one-time one is taken.
        let mut both = approval_request();
        both["params"]["availableChoices"].as_array_mut().unwrap().push(
            json!({"choiceId":"allow_session","label":"Allow for this session","decision":"approvedForSession","scope":"session"}),
        );
        let (mut p, _) = started("full", "default", false);
        let step = p.receive(both).unwrap();
        assert_eq!(step.write[1]["params"]["choiceId"], "allow_once");
        assert!(!step.events.iter().any(|e| e.kind == "approval"));
    }

    #[test]
    fn full_mode_still_asks_when_no_approve_choice_is_offered() {
        let mut reject_only = approval_request();
        reject_only["params"]["availableChoices"] = json!([{"choiceId":"abort","label":"Reject","decision":"abort","scope":"once","acceptsFeedback":true}]);
        let (mut p, _) = started("full", "default", false);
        let step = p.receive(reject_only).unwrap();
        assert_eq!(step.write.len(), 1, "only the acknowledgement is written");
        let event = &step.events[0];
        assert_eq!(event.kind, "approval");
        assert_eq!(event.data.as_ref().unwrap()["museChoices"], json!({"approve":false,"deny":true}));
        assert!(p.pending.contains_key(event.request_id.as_ref().unwrap()));
    }

    #[test]
    fn full_mode_still_asks_for_always_ask_tools() {
        let asked = |request: &mut Value, p: &mut Protocol| {
            let step = p.receive(request.clone()).unwrap();
            let asked = step.events.iter().any(|e| e.kind == "approval");
            let asked_if_writable = step.write.len() == 1 && p.pending.len() == 1;
            asked && asked_if_writable
        };
        let mut cloud = approval_request();
        cloud["params"]["toolName"] = json!("pandacode_cloud_cli");
        let (mut p, _) = started("full", "default", false);
        assert!(asked(&mut cloud, &mut p));
        // The host prefix does not hide an always-ask tool.
        let mut prefixed = approval_request();
        prefixed["params"]["toolName"] = json!("mcp__colab-mcp__pandacode_cloud_cli");
        let (mut p, _) = started("full", "default", false);
        assert!(asked(&mut prefixed, &mut p));
        // A Python run that may create a paid Colab runtime counts as managing one.
        let mut colab = approval_request();
        colab["params"]["toolName"] = json!("pandacode_colab_run_python");
        colab["params"]["rawArgs"] = json!("{\"code\":\"print(1)\",\"autoCreate\":true}");
        let (mut p, _) = started("full", "default", false);
        assert!(asked(&mut colab, &mut p));
        // Without autoCreate it is an ordinary tool: full access approves it one-time.
        colab["params"]["rawArgs"] = json!("{\"code\":\"print(1)\"}");
        let (mut p, _) = started("full", "default", false);
        let step = p.receive(colab).unwrap();
        assert_eq!(step.write[1]["method"], "approval/decide");
        assert!(!step.events.iter().any(|e| e.kind == "approval"));
    }

    #[test]
    fn full_mode_sends_the_unrestricted_profile_and_retries_once_without_it() {
        // Live-verified on Muse 1.4.25: `permissionProfile` on session/start and
        // session/resume wins over Muse's own default profile, which the
        // `--disable-sandbox` process flag alone does not reach.
        let (_, writes) = started("full", "default", false);
        assert_eq!(writes[3]["params"]["permissionProfile"], ":unrestricted");
        let (_, writes) = started("full", "default", true);
        assert_eq!(writes[3]["params"]["permissionProfile"], ":unrestricted");
        // A Muse that does not know the profile refuses with -32030; the same
        // request retries once without the member and then runs.
        let mut cfg = super::super::tests::config("muse");
        cfg.mode = "full".into();
        cfg.model = "muse-wonder-1.0".into();
        let mut p = Protocol::new(cfg);
        p.receive(initialized()).unwrap();
        let start = p.receive(model_list()).unwrap().write.remove(0);
        let step = p.receive(json!({"jsonrpc":"2.0","id":SESSION,"error":{"code":-32030,"message":"unknown permission profile","data":{"kind":"permission_profile_unknown"}}})).unwrap();
        let retry = &step.write[0];
        assert_eq!(retry["method"], "session/start");
        assert!(retry["params"].get("permissionProfile").is_none());
        assert_eq!(retry["params"]["approvalMode"], "allowAll");
        assert_eq!(retry["params"]["modelId"], start["params"]["modelId"]);
        assert_eq!(retry["params"]["workspaceRoot"], start["params"]["workspaceRoot"]);
        let step = p.receive(session_result()).unwrap();
        assert_eq!(step.write[0]["method"], "turn/start");
        // A second refusal is a real failure, not another retry.
        let mut cfg = super::super::tests::config("muse");
        cfg.mode = "full".into();
        let mut p = Protocol::new(cfg);
        p.receive(initialized()).unwrap();
        p.receive(model_list()).unwrap();
        let refusal = json!({"jsonrpc":"2.0","id":SESSION,"error":{"code":-32030,"message":"permission_profile_unknown"}});
        p.receive(refusal.clone()).unwrap();
        assert!(p.receive(refusal).is_err());
    }

    #[test]
    fn decisions_use_only_offered_choices_and_keep_the_prompt_otherwise() {
        // Recorded choices without a one-time approval: only session and lasting rules.
        let mut request = approval_request();
        request["params"]["availableChoices"] = json!([
            {"choiceId":"allow_session","label":"Allow for this session","decision":"approvedForSession","scope":"session"},
            {"choiceId":"allow_local_prefix","label":"Always allow in this workspace: git config ...","decision":"approvedPolicyAmendment","scope":"localPersistent"}
        ]);
        let (mut p, _) = started("ask", "default", false);
        let id = p.receive(request.clone()).unwrap().events[0].request_id.clone().unwrap();
        let step = p.approval_step(&id, true);
        assert_eq!(step.write[0]["params"]["choiceId"], "allow_session");
        // No reject choice is offered: nothing is sent and the prompt stays.
        let (mut p, _) = started("ask", "default", false);
        let id = p.receive(request).unwrap().events[0].request_id.clone().unwrap();
        assert!(p.approval_step(&id, false).write.is_empty());
        assert!(p.pending.contains_key(&id));
        // A lasting rule is never chosen for a one-time approval.
        let mut only_rule = approval_request();
        only_rule["params"]["availableChoices"] = json!([{"choiceId":"allow_local_prefix","label":"Always allow","decision":"approvedPolicyAmendment","scope":"localPersistent"}]);
        let (mut p, _) = started("ask", "default", false);
        let id = p.receive(only_rule).unwrap().events[0].request_id.clone().unwrap();
        assert!(p.approval_step(&id, true).write.is_empty());
        assert!(p.pending.contains_key(&id));
    }

    #[test]
    fn a_steer_echoed_before_its_acknowledgement_still_lets_the_run_end() {
        let (mut p, _) = started("ask", "default", false);
        let (tx, mut reply) = tokio::sync::oneshot::channel();
        let steer = p.steer("s1".into(), "Also mention the word STEERED.".into(), tx).write.remove(0);
        let command = steer["params"]["commandId"].as_str().unwrap().to_owned();
        // Recorded echo of an absorbed steer, delivered before the acknowledgement.
        let echo = p.receive(frame("item/completed", json!({"item":{"itemId":"e88a9af9-9827-509f-b0cf-4a8765561621","kind":"userMessage","turnId":TURN_ID,"revision":1,"status":"completed","text":"Also mention the word STEERED.","commandId":command,"steered":true}}))).unwrap();
        assert!(steer_statuses(&echo).is_empty(), "not reported before it is accepted");
        let ack = p.receive(json!({"jsonrpc":"2.0","id":steer["id"],"result":{"commandId":command,"status":"accepted","turnId":TURN_ID}})).unwrap();
        assert_eq!(steer_statuses(&ack), [pair("pending", "live"), pair("delivered", "live")]);
        assert!(!ack.done);
        assert_eq!(reply.try_recv().unwrap().unwrap()["mode"], "live");
        assert!(p.receive(frame("turn/completed", json!({"turnId":TURN_ID,"terminal":"completed","durationMs":21947}))).unwrap().done);

        // The turn may also complete before an absorbed steer is acknowledged.
        let (mut p, _) = started("ask", "default", false);
        let (tx, _reply) = tokio::sync::oneshot::channel();
        let steer = p.steer("s1".into(), "Also mention the word STEERED.".into(), tx).write.remove(0);
        let command = steer["params"]["commandId"].as_str().unwrap().to_owned();
        p.receive(frame("item/completed", json!({"item":{"itemId":"e","kind":"userMessage","turnId":TURN_ID,"revision":1,"status":"completed","text":"x","commandId":command,"steered":true}}))).unwrap();
        assert!(!p.receive(frame("turn/completed", json!({"turnId":TURN_ID,"terminal":"completed"}))).unwrap().done);
        assert!(p.receive(json!({"jsonrpc":"2.0","id":steer["id"],"result":{"commandId":command,"status":"accepted","turnId":TURN_ID}})).unwrap().done);
    }

    #[test]
    fn plan_mode_delegates_verified_host_tools_and_blocks_spoofs() {
        let server_name = "pandacode_architect_0123456789abcdef";
        let (mut p, _) = started("plan", "default", false);
        p.mcp_server = Some(json!({
            "type": "http",
            "name": server_name,
            "url": "http://127.0.0.1:9/mcp",
            "headers": [{"name": "Authorization", "value": "Bearer t"}]
        }));
        p.mcp_tool_names.insert("pandacode_design_write".into());
        p.mcp_tool_names.insert("pandacode_dispatch_workers".into());
        p.mcp_tool_names.insert("pandacode_read_moodboard".into());
        p.mcp_tool_names.insert("pandacode_schedule_wakeup".into());

        let make_req = |id: u64, tool_name: &str, subject: Value, choices: Value| {
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "approval/request",
                "params": {
                    "sessionId": SESSION_ID,
                    "approvalId": format!("appr-{id}"),
                    "turnId": TURN_ID,
                    "taskId": format!("task-{id}"),
                    "itemId": format!("item-{id}"),
                    "toolCallId": format!("call-{id}"),
                    "toolName": tool_name,
                    "rawArgs": "{}",
                    "subject": subject,
                    "currentRequirementId": {"approvalId": format!("appr-{id}"), "sourceIndex": 0},
                    "availableChoices": choices,
                    "protectedWrite": false,
                    "judgeEscalated": false
                }
            })
        };
        let once_choices = json!([
            {"choiceId": "allow_once", "label": "Allow once", "decision": "approved", "scope": "once"},
            {"choiceId": "abort", "label": "Reject", "decision": "abort", "scope": "once"}
        ]);

        // (a) Registered Design, Team, and moodboard host tools with non-shell/non-file subject delegate cleanly.
        for (idx, tool_name) in [
            format!("mcp__{server_name}__pandacode_design_write"),
            format!("{server_name}__pandacode_dispatch_workers"),
            format!("mcp__{server_name}__pandacode_read_moodboard"),
        ]
        .iter()
        .enumerate()
        {
            let step = p
                .receive(make_req(
                    10 + idx as u64,
                    tool_name,
                    json!({"kind": "mcp"}),
                    once_choices.clone(),
                ))
                .unwrap();
            assert_eq!(step.write.len(), 2, "muse must ack and decide for {tool_name}");
            assert_eq!(step.write[0]["id"], 10 + idx as u64);
            assert_eq!(step.write[1]["method"], "approval/decide");
            assert_eq!(step.write[1]["params"]["choiceId"], "allow_once");
            assert!(step.events.is_empty(), "delegated {tool_name} must not emit generic approval");
        }

        // (b) Lasting-only choice is never auto-approved.
        let lasting_choices = json!([
            {"choiceId": "allow_rule", "label": "Always allow", "decision": "approvedPolicyAmendment", "scope": "localPersistent"}
        ]);
        let lasting = p
            .receive(make_req(
                30,
                &format!("mcp__{server_name}__pandacode_design_write"),
                json!({"kind": "mcp"}),
                lasting_choices,
            ))
            .unwrap();
        assert_eq!(lasting.write.len(), 1, "lasting-only must only ack, not decide");
        assert!(lasting.events.iter().any(|e| e.kind == "approval"));

        // (c) Shell/file subjects, mutating/unregistered/wrong-server/spoofed/single-underscore tools are NOT auto-approved.
        for (idx, (tool_name, subject)) in [
            ("bash".to_string(), json!({"kind": "shell", "command": "rm -rf /"})),
            ("write_file".to_string(), json!({"kind": "file", "path": "src/main.rs"})),
            (format!("mcp__{server_name}__pandacode_design_write"), json!({"kind": "shell", "command": "ls"})),
            (format!("mcp__{server_name}__pandacode_design_write"), json!({"kind": "file", "path": "src/main.rs"})),
            (format!("{server_name}_pandacode_design_write"), json!({"kind": "mcp"})),
            ("mcp__pandacode_architect__pandacode_design_write".to_string(), json!({"kind": "mcp"})),
            ("mcp__evil__pandacode_design_write".to_string(), json!({"kind": "mcp"})),
            ("pandacode_design_write".to_string(), json!({"kind": "mcp"})),
            (format!("mcp__{server_name}__pandacode_design_patch"), json!({"kind": "mcp"})),
            (format!("mcp__{server_name}__pandacode_schedule_wakeup"), json!({"kind": "mcp"})),
        ]
        .iter()
        .enumerate()
        {
            let step = p
                .receive(make_req(
                    50 + idx as u64,
                    tool_name,
                    subject.clone(),
                    once_choices.clone(),
                ))
                .unwrap();
            assert_eq!(step.write.len(), 1, "muse must NOT auto-decide {tool_name} ({subject})");
            assert!(
                step.events.iter().any(|e| e.kind == "approval"),
                "muse must emit approval for {tool_name} ({subject})"
            );
        }

        // (d) Unattached server (`mcp_server = None`) never auto-approves.
        p.mcp_server = None;
        let detached = p
            .receive(make_req(
                90,
                &format!("mcp__{server_name}__pandacode_design_write"),
                json!({"kind": "mcp"}),
                once_choices,
            ))
            .unwrap();
        assert_eq!(detached.write.len(), 1);
        assert!(detached.events.iter().any(|e| e.kind == "approval"));
    }

    #[test]
    fn a_completed_turn_with_running_subagents_holds_the_run_until_they_settle() {
        // Muse ends its turn while a Workflow's subagents still run; closing the
        // run there would kill `muse serve` under them, and Muse's own journal
        // does not resume the work. The run waits for the last item instead.
        let (mut p, _) = started("ask", "default", false);
        let item = json!({"itemId":"wf-1","kind":"subagent","turnId":TURN_ID,"revision":1,"status":"inProgress","objective":"long workflow"});
        p.receive(frame("item/started", json!({"item":item}))).unwrap();
        let step = p.receive(frame("turn/completed", json!({"turnId":TURN_ID,"terminal":"completed"}))).unwrap();
        assert!(!step.done, "the run stays open while the item runs");
        assert!(p.muse.turn_finished, "the held run waits for the item");
        // A second running subagent keeps the hold; only the last settle releases it.
        let other = json!({"itemId":"wf-2","kind":"subagent","turnId":TURN_ID,"revision":1,"status":"inProgress","objective":"second workflow"});
        p.receive(frame("item/started", json!({"item":other}))).unwrap();
        let mut done = item.clone();
        done["status"] = json!("completed");
        done["finalSummary"] = json!("workflow done");
        let step = p.receive(frame("item/completed", json!({"item":done}))).unwrap();
        assert!(!step.done, "another item is still running");
        let mut settled = other.clone();
        settled["status"] = json!("completed");
        settled["finalSummary"] = json!("ok");
        let step = p.receive(frame("item/completed", json!({"item":settled}))).unwrap();
        assert!(step.done, "the last settled item releases the run");
        assert!(!p.muse.turn_finished);
    }

    #[test]
    fn a_tool_call_left_running_does_not_hold_a_completed_turn_open() {
        // Muse may never settle a tool call of a finished turn; only subagents
        // (background Workflow work) hold the run, so the wait stays bounded.
        let (mut p, _) = started("ask", "default", false);
        for (id, kind) in [("t-1", "toolCall"), ("t-2", "webSearch"), ("t-3", "userShell")] {
            let item = json!({"itemId":id,"kind":kind,"turnId":TURN_ID,"revision":1,"status":"inProgress","tool":"bash","args":"{}"});
            p.receive(frame("item/started", json!({"item":item}))).unwrap();
        }
        assert!(p.muse.running.is_empty());
        let step = p.receive(frame("turn/completed", json!({"turnId":TURN_ID,"terminal":"completed"}))).unwrap();
        assert!(step.done, "an unsettled tool call does not keep the run open");
        assert!(!p.muse.turn_finished);
    }

    #[test]
    fn a_background_wake_after_a_finished_turn_is_followed_like_a_steer() {
        let (mut p, _) = started("ask", "default", false);
        let item = json!({"itemId":"wf-1","kind":"subagent","turnId":TURN_ID,"revision":1,"status":"inProgress","objective":"long workflow"});
        p.receive(frame("item/started", json!({"item":item}))).unwrap();
        p.receive(frame("turn/completed", json!({"turnId":TURN_ID,"terminal":"completed"}))).unwrap();
        // Muse's background work starts its own turn; the run adopts and follows it.
        let wake = "01a166b0-0000-7000-8000-000000000002";
        let step = p.receive(frame("turn/started", json!({"turnId":wake,"commandId":wake}))).unwrap();
        assert!(!step.done);
        assert_eq!(p.turn_id, wake);
        // The wake turn's own completion ends the run once nothing is running.
        let mut done = item.clone();
        done["status"] = json!("completed");
        p.receive(frame("item/completed", json!({"item":done}))).unwrap();
        let step = p.receive(frame("turn/completed", json!({"turnId":wake,"terminal":"completed"}))).unwrap();
        assert!(step.done);
    }

    #[tokio::test]
    #[ignore = "requires an installed Muse Code CLI"]
    async fn installed_muse_catalog() {
        let path = executable("muse").expect("muse is installed");
        let models = models(&path).await.unwrap();
        assert!(models.len() > 1, "{models:?}");
    }
}
