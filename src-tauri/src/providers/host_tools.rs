//! Client-owned tools. These run in the host, so the host must validate scope and
//! arguments; the provider's shell sandbox does not cover these callbacks.
use super::*;
use std::{future::Future, pin::Pin};
use tokio::time::Instant;

use crate::cloud::colab_tools::{host_timeout as colab_host_timeout, CALL_DEADLINE, DEADLINE_ERROR};

pub type ToolFuture = Pin<Box<dyn Future<Output = Result<Value, String>> + Send>>;
pub type ToolHandler = Arc<dyn Fn(String, Value) -> ToolFuture + Send + Sync>;
#[derive(Clone)]
pub struct ToolHost {
    pub tools: Vec<Value>,
    pub handler: ToolHandler,
    pub approval_tools: HashSet<String>,
}

pub(super) struct Call {
    pub id: Value,
    pub tool: String,
    pub arguments: Value,
    /// The tool definition's own timeout (`agent_tools::tool_timeout`).
    pub timeout: Duration,
    /// When the request reached the host, before any queueing: a computer call's budget
    /// counts from here (`computer::tools::arrived`).
    pub arrived: std::time::Instant,
    deadline: Option<Instant>,
}

pub(super) struct HostTools {
    pub host: ToolHost,
    /// (namespace, name) → the tool's timeout.
    catalog: HashMap<(Option<String>, String), Duration>,
    active: HashMap<String, Value>,
    active_calls: HashMap<String, String>,
    /// Colab deadlines keyed by RPC ID, retained through approval and queueing.
    waiting_colab: HashMap<String, Instant>,
    /// Approval expiry keyed by UI request ID.
    expires: HashMap<String, Instant>,
}
pub(super) const MAX_CALLS: usize = 64;

/// Whether a protected host tool still asks the user when the run mode is `full`: the
/// always-ask tools (cloud deploys), and design writes on a bot's thread. A bot runs
/// unattended from a chat channel, so its write tools stay behind host approval whatever
/// its mode (design/session_policy.rs); a Full-mode desktop thread runs them directly.
pub(crate) fn asks_in_full_mode(session_id: &str, tool: &str, args: &Value) -> bool {
    asks_in_full_mode_with(tool, args, || bot_thread(session_id))
}

/// [`asks_in_full_mode`] with the bot-owner lookup injected. The lookup runs only for a
/// design write, and a failed lookup counts as a bot's thread (fail closed, as
/// `design_tools_for` does for an unknown owner).
pub(super) fn asks_in_full_mode_with(
    tool: &str,
    args: &Value,
    bot_thread: impl FnOnce() -> Result<bool, String>,
) -> bool {
    crate::cloud::deploy::always_ask_as(tool, args).is_some()
        || (crate::design::requires_approval(tool, args) && bot_thread().unwrap_or(true))
}

/// Authorization outcome for a protected host tool call when the provider runs in `"plan"` mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PlanDesignToolPolicy {
    /// Refuse immediately (`"This host action is unavailable in Plan mode"`).
    Deny,
    /// Fall through to interactive user (or bot-gateway) approval.
    Prompt,
    /// Execute without prompting.
    Allow,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct PlanDesignAgent {
    pub(super) sandboxed_design_worker: bool,
    pub(super) design_only_lead: bool,
    pub(super) design_tool_auto_approve: bool,
    pub(super) design_approval_required: bool,
    pub(super) user_plan_mode: bool,
}

pub(super) fn plan_design_agent_from(
    agent: &crate::RunningAgent,
    db: &crate::storage::Store,
    session_id: &str,
) -> Option<PlanDesignAgent> {
    if agent.stopped.load(std::sync::atomic::Ordering::SeqCst) {
        return None;
    }
    let live_design_only = !agent.team_worker
        && crate::is_design_only_lead_fail_closed(db, session_id);
    let live_plan = db
        .session(session_id)
        .is_ok_and(|session| session.mode == "plan");
    Some(PlanDesignAgent {
        sandboxed_design_worker: agent.sandboxed_design_worker,
        design_only_lead: agent.design_only_lead || live_design_only,
        design_tool_auto_approve: agent.design_tool_auto_approve,
        design_approval_required: agent.design_approval_required,
        user_plan_mode: agent.user_plan_mode || (!agent.team_worker && live_plan),
    })
}

/// The provider stays read-only. Only PandaCode's scoped Design callbacks can write, and
/// whether they auto-approve, prompt, or are denied depends on the live role & mode.
pub(super) fn plan_design_tool_policy(
    session_id: &str,
    tool: &str,
    args: &Value,
) -> PlanDesignToolPolicy {
    use tauri::Manager;
    plan_design_tool_policy_with(tool, args, || {
        let app = crate::cloud_agents::app()?;
        let state = app.state::<crate::AppState>();
        // Lock order: agents -> store (never store -> agents).
        let agents = crate::run_requests::lock_agents(&state.agents).ok()?;
        let agent = agents.get(session_id)?;
        let db = state.store.lock().ok()?;
        plan_design_agent_from(agent, &db, session_id)
    })
}

pub(super) fn plan_design_tool_policy_with(
    tool: &str,
    args: &Value,
    policy: impl FnOnce() -> Option<PlanDesignAgent>,
) -> PlanDesignToolPolicy {
    if !crate::worker_approvals::is_bare_design_tool_name(tool)
        || !crate::design::requires_approval(tool, args)
    {
        return PlanDesignToolPolicy::Deny;
    }
    let Some(agent) = policy() else {
        return PlanDesignToolPolicy::Deny;
    };
    let asks = asks_in_full_mode_with(tool, args, || Ok(agent.design_approval_required));
    if agent.sandboxed_design_worker {
        if !asks && agent.design_tool_auto_approve {
            PlanDesignToolPolicy::Allow
        } else {
            PlanDesignToolPolicy::Deny
        }
    } else if agent.user_plan_mode {
        PlanDesignToolPolicy::Deny
    } else if agent.design_only_lead {
        if !asks && agent.design_tool_auto_approve {
            PlanDesignToolPolicy::Allow
        } else {
            PlanDesignToolPolicy::Prompt
        }
    } else {
        PlanDesignToolPolicy::Deny
    }
}

/// Use the run's bound policy when an agent is live, and otherwise resolve ownership through
/// the task or its team lead (see [`crate::bots::owner_through_team`]).
fn bot_thread(session_id: &str) -> Result<bool, String> {
    use tauri::Manager;
    let app = crate::cloud_agents::app().ok_or("The app is not ready.")?;
    let state = app.state::<crate::AppState>();
    if let Some(agent) = crate::run_requests::lock_agents(&state.agents)
        .map_err(|error| error.to_string())?.get(session_id) {
        return Ok(agent.design_approval_required);
    }
    let store = state.store.lock().map_err(|error| error.to_string())?;
    bot_thread_in(&store, session_id)
}

/// [`bot_thread`] over an open store. An unreadable team chain is an error (fail closed).
fn bot_thread_in(store: &crate::storage::Store, session_id: &str) -> Result<bool, String> {
    Ok(crate::bots::owner_through_team(store, session_id)?.is_some())
}
fn rpc_key(id: &Value) -> Result<String, String> {
    match id {
        Value::String(s) if !s.is_empty() && s.len() <= 256 => Ok(format!("s:{s}")),
        Value::Number(n) if n.is_i64() || n.is_u64() => Ok(format!("n:{n}")),
        _ => Err("Invalid host tool request ID".into()),
    }
}
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}
/// Largest tool call a harness may send, on both the Codex and MCP paths. Results stay bounded apart.
pub(super) const REQUEST_LIMIT: usize = 16 * 1024 * 1024;

pub(super) fn bounded_json(value: &Value, limit: usize) -> Result<String, String> {
    let mut preview = Preview::new(limit);
    serde_json::to_writer(&mut preview, value)
        .map_err(|_| "Host tool JSON exceeds its size limit".to_string())?;
    Ok(preview.finish())
}
impl HostTools {
    pub fn new(mut host: ToolHost) -> Result<Self, String> {
        bounded_json(&json!(host.tools), 128 * 1024)?;
        let mut catalog = HashMap::new();
        for spec in &host.tools {
            let namespace = match field(spec, "type") {
                "function" => None,
                "namespace" if valid_name(field(spec, "name")) => {
                    Some(field(spec, "name").to_owned())
                }
                _ => return Err("Invalid host tool specification".into()),
            };
            let entries = if namespace.is_some() {
                spec["tools"]
                    .as_array()
                    .ok_or("Invalid host tool namespace")?
                    .iter()
                    .collect::<Vec<_>>()
            } else {
                vec![spec]
            };
            for entry in entries {
                let name = field(entry, "name");
                if field(entry, "type") != "function"
                    || !valid_name(name)
                    || !entry["inputSchema"].is_object()
                    || !entry["description"].is_string()
                    || catalog.insert((namespace.clone(), name.into()), crate::agent_tools::tool_timeout(entry)).is_some()
                {
                    return Err("Invalid or duplicate host tool specification".into());
                }
            }
        }
        if host
            .approval_tools
            .iter()
            .any(|name| !catalog.keys().any(|(_, registered)| registered == name))
        {
            return Err("Invalid host tool approval catalog".into());
        }
        // The timeouts stay here; the harness gets the definitions without them.
        for spec in &mut host.tools {
            if let Some(spec) = spec.as_object_mut() {
                spec.remove(crate::agent_tools::TIMEOUT_FIELD);
            }
            for entry in spec["tools"].as_array_mut().into_iter().flatten().filter_map(Value::as_object_mut) {
                entry.remove(crate::agent_tools::TIMEOUT_FIELD);
            }
        }
        Ok(Self {
            host,
            catalog,
            active: HashMap::new(),
            active_calls: HashMap::new(),
            waiting_colab: HashMap::new(),
            expires: HashMap::new(),
        })
    }
    fn parse(&self, request: &Value) -> Result<Call, String> {
        rpc_key(&request["id"])?;
        let params = &request["params"];
        let namespace = match &params["namespace"] {
            Value::Null => None,
            Value::String(name) => Some(name.clone()),
            _ => return Err("Invalid host tool namespace".into()),
        };
        let name = field(params, "tool");
        let Some(&timeout) = self.catalog.get(&(namespace, name.into())) else {
            return Err("Unknown host tool".into());
        };
        if !params["arguments"].is_object()
            || field(params, "callId").is_empty()
            || field(params, "callId").len() > 256
        {
            return Err("Invalid host tool arguments or call ID".into());
        }
        bounded_json(&params["arguments"], REQUEST_LIMIT)?;
        Ok(Call {
            id: request["id"].clone(),
            tool: name.into(),
            arguments: params["arguments"].clone(),
            timeout,
            arrived: std::time::Instant::now(),
            deadline: None,
        })
    }
    pub fn reserve(&mut self, request: &Value) -> Result<Call, String> {
        let ingress = Instant::now();
        let mut call = self.parse(request)?;
        let key = rpc_key(&call.id)?;
        if self.active.len() >= MAX_CALLS
            || self.active.contains_key(&key)
            || self
                .active_calls
                .values()
                .any(|id| id == field(&request["params"], "callId"))
        {
            return Err("Too many or duplicate host tool requests".into());
        }
        self.active_calls
            .insert(key.clone(), field(&request["params"], "callId").into());
        // Codex dynamic tools have no confirmed client timeout. Apply the host budget
        // from ingress, including for read-only Colab status as on the MCP path.
        call.deadline = colab_host_timeout(&call.tool, &call.arguments)
            .or_else(|| (call.tool == "pandacode_colab_status").then_some(HOST_TOOL_TIMEOUT))
            .map(|limit| ingress + limit);
        if let Some(deadline) = call.deadline {
            self.waiting_colab.insert(key.clone(), deadline);
        }
        self.active.insert(key, call.id.clone());
        Ok(call)
    }
    pub fn approved(&self, request: &Value) -> Result<Call, String> {
        let mut call = self.parse(request)?;
        let key = rpc_key(&call.id)?;
        if !self.active.contains_key(&key) {
            return Err("Host tool request is no longer active".into());
        }
        call.deadline = self.waiting_colab.get(&key).copied();
        Ok(call)
    }
    pub fn finish(&mut self, id: &Value) -> bool {
        if let Ok(key) = rpc_key(id) {
            self.active_calls.remove(&key);
            self.waiting_colab.remove(&key);
            self.active.remove(&key).is_some()
        } else {
            false
        }
    }
    pub fn cancel(&mut self) -> Vec<Value> {
        self.active_calls.clear();
        self.waiting_colab.clear();
        self.active
            .drain()
            .map(|(_, id)| reply(id, Err("Host tool canceled".into())))
            .collect()
    }
    pub fn launch(&self, call: Call, jobs: &mut tokio::task::JoinSet<(Value, Value)>) {
        let handler = self.host.handler.clone();
        jobs.spawn(async move {
            let arrived = call.arrived;
            let invoke = async move { (handler)(call.tool, call.arguments).await };
            let result = match call.deadline {
                Some(deadline) if deadline <= Instant::now() => Err(DEADLINE_ERROR.into()),
                Some(deadline) => {
                    tokio::time::timeout_at(deadline, CALL_DEADLINE.scope(deadline, async move {
                        let result = invoke.await;
                        if Instant::now() >= deadline {
                            return Err(DEADLINE_ERROR.into());
                        }
                        result
                    }))
                    .await
                    .unwrap_or_else(|_| Err(DEADLINE_ERROR.into()))
                }
                None => tokio::time::timeout(call.timeout, crate::computer::tools::arrived(arrived, invoke))
                    .await
                    .unwrap_or_else(|_| Err("Host tool timed out".into())),
            };
            let response = reply(call.id.clone(), result);
            (call.id, response)
        });
    }
}
/// How long a host tool call may run: the usual minute, or a Colab call's own budget
/// (`colab_tools::host_timeout`: its `timeoutSeconds`, plus runtime creation, including
/// `pandacode_vm_manage` creating a Colab runtime), or a Bambooed generation's.
pub(crate) const HOST_TOOL_TIMEOUT: Duration = Duration::from_secs(60);
pub(crate) fn tool_timeout(name: &str, args: &Value) -> Duration {
    colab_host_timeout(name, args).or_else(|| crate::bambooed::host_timeout(name)).unwrap_or(HOST_TOOL_TIMEOUT)
}

/// Image types an app-owned callback may return, each with the signature its bytes start with.
const IMAGE_SIGNATURES: [(&str, &[u8]); 2] = [
    ("image/jpeg", &[0xff, 0xd8, 0xff]),
    ("image/png", b"\x89PNG\r\n\x1a\n"),
];
/// The largest image and the most text beside it.
const IMAGE_MAX: usize = 2 * 1024 * 1024;
pub(crate) const IMAGE_TEXT_MAX: usize = 8192;

/// Only app-owned callbacks create this envelope (moodboard JPEGs, Colab plots as PNG). Keep
/// image bytes out of tool activity text and render them as protocol image blocks, not a
/// base64 transcript. The bytes must match the declared type.
pub(crate) fn image_content(value: &Value) -> Result<Option<(String, String, String)>, String> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let Some(image) = value.get("_pandacodeImage") else {
        return Ok(None);
    };
    let mime = image["mimeType"].as_str().ok_or("Invalid image response")?;
    let data = image["data"].as_str().ok_or("Invalid image response")?;
    let text = image["text"]
        .as_str()
        .unwrap_or("Moodboard visual reference");
    let signature = IMAGE_SIGNATURES.iter().find(|(kind, _)| *kind == mime).map(|(_, magic)| *magic);
    if signature.is_none() || data.len() > IMAGE_MAX * 4 / 3 + 4 || text.len() > IMAGE_TEXT_MAX {
        return Err("Image response exceeds the supported limits".into());
    }
    let bytes = STANDARD
        .decode(data)
        .map_err(|_| "Invalid image response")?;
    if bytes.len() > IMAGE_MAX || !signature.is_some_and(|magic| bytes.starts_with(magic)) {
        return Err("Invalid image response".into());
    }
    Ok(Some((mime.into(), data.into(), text.into())))
}
pub(super) fn reply(id: Value, result: Result<Value, String>) -> Value {
    let result = result.and_then(|value| {
        if let Some((mime, data, text)) = image_content(&value)? {
            Ok(vec![
                json!({"type":"inputText","text":text}),
                json!({"type":"inputImage","imageUrl":format!("data:{mime};base64,{data}")}),
            ])
        } else {
            bounded_json(&value, 128 * 1024)
                .map(|text| vec![json!({"type":"inputText","text":text})])
        }
    });
    let (success, content) = match result {
        Ok(content) => (true, content),
        Err(error) => (
            false,
            vec![json!({"type":"inputText","text":limited(&error,8192)})],
        ),
    };
    json!({"id":id,"result":{"contentItems":content,"success":success}})
}

impl Protocol {
    pub(super) fn host_tool_request(&mut self, request: Value, step: &mut Step) {
        self.host_tool_request_with_checks(
            request,
            step,
            plan_design_tool_policy,
            mcp_host::live_agent_state,
        );
    }

    #[cfg(test)]
    fn host_tool_request_with(
        &mut self,
        request: Value,
        step: &mut Step,
        plan_policy: impl FnOnce(&str, &str, &Value) -> PlanDesignToolPolicy,
    ) {
        self.host_tool_request_with_checks(request, step, plan_policy, |_| None);
    }

    fn host_tool_request_with_checks(
        &mut self,
        request: Value,
        step: &mut Step,
        plan_policy: impl FnOnce(&str, &str, &Value) -> PlanDesignToolPolicy,
        live_agent: impl FnOnce(&str) -> Option<mcp_host::LiveAgentState>,
    ) {
        let params = &request["params"];
        if self.remote_id.is_empty()
            || self.turn_id.is_empty()
            || field(params, "threadId") != self.remote_id
            || field(params, "turnId") != self.turn_id
        {
            step.write.push(reply(
                request["id"].clone(),
                Err("Host tool request does not belong to the active turn".into()),
            ));
            return;
        }
        let Some(host) = &mut self.host else {
            step.write.push(reply(
                request["id"].clone(),
                Err("Host tools are unavailable in this client".into()),
            ));
            return;
        };
        let call = match host.reserve(&request) {
            Ok(call) => call,
            Err(error) => {
                step.write.push(reply(request["id"].clone(), Err(error)));
                return;
            }
        };
        let design_write = crate::design::requires_approval(&call.tool, &call.arguments);
        let protected = host.host.approval_tools.contains(&call.tool) || design_write;
        let plan_safe = mcp_host::is_plan_safe_host_call(&call.tool, &call.arguments);
        // A Python run that may create a paid Colab runtime counts as managing one.
        let always_ask = crate::cloud::deploy::always_ask_as(&call.tool, &call.arguments);
        if let Some(reason) = super::worker_tool_refusal(&self.config.session_id, always_ask.unwrap_or(&call.tool)) {
            // A team worker never gets an always-ask tool, however the harness words the prompt.
            host.finish(&call.id);
            step.write.push(reply(call.id, Err(reason)));
            return;
        }
        if let Some(reason) =
            crate::design::read_only_refusal(&host.host.tools, &call.tool, &call.arguments)
        {
            // Refused before any approval prompt: a read-only worker cannot change designs.
            host.finish(&call.id);
            step.write.push(reply(call.id, Err(reason)));
            return;
        }
        let live = live_agent(&self.config.session_id);
        if live.is_some_and(|state| state.stopped) {
            host.finish(&call.id);
            step.write.push(reply(call.id, Err("Agent has stopped.".into())));
            return;
        }
        if protected || !plan_safe {
            if let Some(reason) = mcp_host::live_agent_refusal(
                live,
                &call.tool,
                &call.arguments,
            ) {
                host.finish(&call.id);
                step.write.push(reply(call.id, Err(reason)));
                return;
            }
        }
        let prompt = if (protected || !plan_safe) && self.config.mode == "plan" {
            match plan_policy(&self.config.session_id, &call.tool, &call.arguments) {
                PlanDesignToolPolicy::Allow => false,
                PlanDesignToolPolicy::Prompt => true,
                PlanDesignToolPolicy::Deny => {
                    host.finish(&call.id);
                    step.write.push(reply(
                        call.id,
                        Err("This host action is unavailable in Plan mode".into()),
                    ));
                    return;
                }
            }
        } else {
            protected
                && (self.config.mode != "full"
                    || always_ask.is_some()
                    || asks_in_full_mode(&self.config.session_id, &call.tool, &call.arguments))
        };
        if prompt {
            let label = format!(
                "Allow {}?\n{}",
                call.tool,
                preview_json(&call.arguments, TOOL_INPUT_LIMIT)
            );
            let pending = json!({"id":call.id,"method":"item/tool/call","params":{"namespace":request["params"]["namespace"],"tool":call.tool,"arguments":call.arguments,"callId":request["params"]["callId"]}});
            let machine_deadline = crate::remote::orchestrate::approval_wait(&call.tool)
                .map(|wait| Instant::now() + wait);
            let deadline = call.deadline.into_iter().chain(machine_deadline).min();
            self.approval(pending, label, step);
            if design_write {
                if let Some(event) = step.events.last_mut() {
                    let data = event.data.get_or_insert_with(|| json!({}));
                    data[crate::worker_approvals::DESIGN_APPROVAL_REQUIRED] = json!(true);
                    if crate::worker_approvals::is_bare_design_tool_name(&call.tool) {
                        data[crate::worker_approvals::VERIFIED_DESIGN_TOOL] = json!(true);
                    }
                }
            }
            if let (Some(deadline), Some(id), Some(host)) = (deadline, step.events.last().and_then(|e| e.request_id.clone()), &mut self.host) {
                host.expires.insert(id, deadline);
            }
        } else {
            step.calls.push(call);
        }
    }
    /// The next deadline for an approval or a queued Colab call.
    pub(super) fn approval_deadline(&self) -> Option<Instant> {
        let host = self.host.as_ref()?;
        host.expires.values().chain(host.waiting_colab.values()).min().copied()
    }
    /// Settles expired approvals before a late decision can dispatch them.
    pub(super) fn expire_approvals(&mut self, now: Instant) -> Step {
        let mut step = Step::default();
        let Some(host) = &mut self.host else { return step };
        let due: Vec<String> = host.expires.iter().filter(|(_, at)| **at <= now).map(|(id, _)| id.clone()).collect();
        host.expires.retain(|_, at| *at > now);
        for id in due {
            // An expired approval never reaches a decline: its reason would otherwise linger.
            super::take_decline_reason(&self.config.session_id, &id);
            let Some(request) = self.pending.remove(&id) else { continue };
            let rpc_id = &request["id"];
            if let Some(host) = &mut self.host {
                let colab_expired = rpc_key(rpc_id)
                    .ok()
                    .and_then(|key| host.waiting_colab.get(&key))
                    .is_some_and(|deadline| *deadline <= now);
                if host.finish(rpc_id) {
                    let error = if colab_expired {
                        DEADLINE_ERROR
                    } else {
                        "App approval expired or was cancelled"
                    };
                    step.write.push(reply(rpc_id.clone(), Err(error.into())));
                }
            }
            let mut event = self.event("approval_cancelled", "", None);
            event.request_id = Some(id);
            step.events.push(event);
        }
        step
    }
    /// A live decision (the user's, or PandaCode's for a team worker). One the protocol could not
    /// apply is reported; the run's sink handles it (only a team worker's run acts on it) and
    /// never saves or shows it.
    /// A locked PandaOS install run turns an Approve without a matching one-shot record into a
    /// decline (`install_gate`).
    pub(super) fn approval_step(&mut self, id: &str, approved: bool) -> Step {
        let (approved, refused) = self.install_gate(id, approved);
        let mut step = self.decision_step(id, approved, true);
        if let Some(message) = refused {
            step.events.push(self.event("status", message, None));
        }
        step
    }
    /// `report`: whether a decision nothing can take is reported. The run's own cleanup
    /// (`cancel_requests`) never reports one: nothing waits on it any more.
    fn decision_step(&mut self, id: &str, approved: bool, report: bool) -> Step {
        self.decision_step_with_checks(
            id,
            approved,
            report,
            plan_design_tool_policy,
            mcp_host::live_agent_state,
        )
    }
    #[cfg(test)]
    fn decision_step_with(
        &mut self,
        id: &str,
        approved: bool,
        report: bool,
        plan_policy: impl FnOnce(&str, &str, &Value) -> PlanDesignToolPolicy,
    ) -> Step {
        self.decision_step_with_checks(id, approved, report, plan_policy, |_| None)
    }
    fn decision_step_with_checks(
        &mut self,
        id: &str,
        approved: bool,
        report: bool,
        plan_policy: impl FnOnce(&str, &str, &Value) -> PlanDesignToolPolicy,
        live_agent: impl FnOnce(&str) -> Option<mcp_host::LiveAgentState>,
    ) -> Step {
        let now = Instant::now();
        if self.host.as_ref().and_then(|host| host.expires.get(id)).is_some_and(|at| *at <= now) {
            return self.expire_approvals(now);
        }
        if let Some(host) = &mut self.host {
            host.expires.remove(id);
        }
        let mut step = Step::default();
        if self
            .pending
            .get(id)
            .is_some_and(|request| request["method"] == "item/tool/call")
        {
            let declined = super::decline_text(&self.config.session_id, id);
            let request = self.pending.remove(id).unwrap();
            let Some(host) = &mut self.host else {
                return step;
            };
            if approved {
                let tool = field(&request["params"], "tool");
                let args = &request["params"]["arguments"];
                let always_ask = crate::cloud::deploy::always_ask_as(tool, args);
                let refusal = super::worker_tool_refusal(&self.config.session_id, always_ask.unwrap_or(tool))
                    .or_else(|| crate::design::read_only_refusal(&host.host.tools, tool, args))
                    .or_else(|| {
                        mcp_host::live_agent_refusal(
                            live_agent(&self.config.session_id),
                            tool,
                            args,
                        )
                    })
                    .or_else(|| {
                        (self.config.mode == "plan"
                            && matches!(
                                plan_policy(&self.config.session_id, tool, args),
                                PlanDesignToolPolicy::Deny
                            ))
                        .then(|| "This host action is unavailable in Plan mode".into())
                    });
                if let Some(reason) = refusal {
                    host.finish(&request["id"]);
                    step.write.push(reply(request["id"].clone(), Err(reason)));
                } else {
                    match host.approved(&request) {
                        Ok(call) => step.calls.push(call),
                        Err(error) => {
                            host.finish(&request["id"]);
                            step.write.push(reply(request["id"].clone(), Err(error)));
                        }
                    }
                }
            } else {
                host.finish(&request["id"]);
                step.write.push(reply(request["id"].clone(), Err(declined)));
            }
        } else if let Some(response) = self.approve(id, approved) {
            step.write.push(response);
        } else if report && self.pending.contains_key(id) {
            // The request is still waiting but nothing here can take this decision (Muse offered
            // no matching choice): a team worker answered automatically would wait on it forever.
            // A request already settled (cancelled by the harness, expired) needs nothing.
            eprintln!("PandaCode: approval {id} could not be applied");
            let mut event = self.event(UNANSWERED_APPROVAL, "", None);
            event.request_id = Some(id.to_owned());
            step.events.push(event);
        }
        step
    }
    pub(super) fn input_request(&mut self, request: Value, step: &mut Step) {
        if let Err(message) = self.try_input_request(request.clone(), step) {
            step.write.push(json!({"id":request["id"],"error":{"code":-32602,"message":message}}));
        }
    }
    /// Validates and registers an input request, returning its new id; writes nothing on failure.
    pub(super) fn try_input_request(&mut self, request: Value, step: &mut Step) -> Result<String, String> {
        if rpc_key(&request["id"]).is_err()
            || self.inputs.values().any(|old| old["id"] == request["id"])
        {
            return Err("Invalid or duplicate input request ID".into());
        }
        let data = host_inputs::normalize(&request)?;
        let id = uuid::Uuid::new_v4().to_string();
        let mut event = self.event("input_request", "", None);
        event.request_id = Some(id.clone());
        event.data = Some(data);
        // Retain only the bounded fields needed to validate the answer;
        // opaque provider metadata can otherwise dwarf the visible form.
        let data = event.data.as_ref().unwrap();
        let params = match field(data, "kind") {
            "questions" => json!({"questions":data["questions"]}),
            "form" => {
                json!({"mode":"form","message":data["message"],"requestedSchema":data["schema"]})
            }
            _ => json!({"mode":"url","message":data["message"],"url":data["url"]}),
        };
        self.inputs.insert(
            id.clone(),
            json!({"id":request["id"],"method":request["method"],"params":params}),
        );
        step.events.push(event);
        Ok(id)
    }
    pub(super) fn user_input(&mut self, id: &str, response: Value) -> Result<Step, String> {
        if self.inputs.get(id).is_some_and(|request| request["claudeInput"].is_object()) {
            return self.claude_user_input(id, response);
        }
        let request = self
            .inputs
            .get(id)
            .ok_or("This input request is no longer active")?;
        // Validation finishes before removing pending state. The run loop sends
        // the UI an acknowledgement only after writing this exact response.
        let result = host_inputs::answer(request, response)?;
        let request = self.inputs.remove(id).unwrap();
        let mut event = self.event("input_cancelled", "", None);
        event.request_id = Some(id.into());
        Ok(Step {
            write: vec![json!({"id":request["id"],"result":result})],
            events: vec![event],
            ..Step::default()
        })
    }
    pub(super) fn resolved_request(&mut self, rpc_id: &Value, step: &mut Step) {
        if let Some(host) = &mut self.host {
            host.finish(rpc_id);
        }
        let ids: Vec<_> = self
            .inputs
            .iter()
            .filter(|(_, request)| &request["id"] == rpc_id)
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            self.inputs.remove(&id);
            let mut event = self.event("input_cancelled", "", None);
            event.request_id = Some(id);
            step.events.push(event);
        }
        let ids: Vec<_> = self
            .pending
            .iter()
            .filter(|(_, request)| &request["id"] == rpc_id)
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            if self.pending.remove(&id).is_some_and(|request| request["method"] == "item/tool/call") {
                if let Some(host) = &mut self.host {
                    host.expires.remove(&id);
                }
                super::take_decline_reason(&self.config.session_id, &id);
            }
            let mut event = self.event("approval_cancelled", "", None);
            event.request_id = Some(id);
            step.events.push(event);
        }
    }
    pub(super) fn cancel_requests(&mut self) -> Step {
        let mut step = Step::default();
        let ids: Vec<_> = self.pending.keys().cloned().collect();
        for id in ids {
            if !self.pending.contains_key(&id) {
                continue;
            }
            let mut declined = self.decision_step(&id, false, false);
            step.write.append(&mut declined.write);
            if declined.events.is_empty() {
                let mut event = self.event("approval_cancelled", "", None);
                event.request_id = Some(id);
                step.events.push(event);
            } else {
                step.events.append(&mut declined.events);
            }
        }
        let requests: Vec<_> = self.inputs.drain().collect();
        for (id, request) in requests {
            let response = if request["method"] == "item/tool/requestUserInput" {
                json!({"answers":{}})
            } else {
                json!({"action":"cancel","content":null})
            };
            if request["claudeInput"].is_object() {
                step.write.push(claude_questions::deny(&request["id"], claude_questions::DISMISSED));
            } else if self.config.provider == "muse" {
                step.write.push(self.muse_answer(&request, &json!({"answers":{}})));
            } else if let Ok(result) = host_inputs::answer(&request, response) {
                step.write.push(json!({"id":request["id"],"result":result}));
            }
            let mut event = self.event("input_cancelled", "", None);
            event.request_id = Some(id);
            step.events.push(event);
        }
        if let Some(host) = &mut self.host {
            step.write.extend(host.cancel());
        }
        step
    }
}

pub(super) async fn write_response(stdin: &mut ChildStdin, response: &Value) -> Result<(), String> {
    // A stalled provider must not hold up Stop behind a large tool result.
    // Timeout ends the run rather than retrying a partially written JSON frame.
    tokio::time::timeout(Duration::from_millis(500), write_json(stdin, response))
        .await
        .map_err(|_| "Provider stopped accepting tool responses".to_string())?
}

pub(super) async fn apply_step(
    protocol: &mut Protocol,
    step: Step,
    sink: &Sink,
    stdin: &mut ChildStdin,
    jobs: &mut tokio::task::JoinSet<(Value, Value)>,
    queued: &mut VecDeque<Call>,
) -> Result<bool, String> {
    for event in step.events {
        sink(event);
    }
    for message in step.write {
        if protocol.config.provider == "codex" && message.get("method").is_none() {
            write_response(stdin, &message).await?;
        } else {
            write_json(stdin, &message).await?;
        }
    }
    if let Some(error) = step.failure {
        return Err(error);
    }
    // Goal state and user-input rows reach the persistence sink before an IPC
    // caller is told that the corresponding operation was acknowledged.
    for reply in step.goal_acknowledgements {
        reply.send();
    }
    queued.extend(step.calls);
    if let Some(host) = &mut protocol.host {
        let now = Instant::now();
        let mut expired = Vec::new();
        queued.retain(|call| {
            let Some(deadline) = call.deadline else { return true };
            let Ok(key) = rpc_key(&call.id) else { return false };
            if host.waiting_colab.get(&key) != Some(&deadline) {
                return false;
            }
            if deadline > now {
                return true;
            }
            if host.finish(&call.id) {
                expired.push(reply(call.id.clone(), Err(DEADLINE_ERROR.into())));
            }
            false
        });
        while jobs.len() < MAX_CALLS {
            let Some(call) = queued.pop_front() else {
                break;
            };
            if let Ok(key) = rpc_key(&call.id) {
                if !host.active.contains_key(&key) {
                    continue;
                }
                host.waiting_colab.remove(&key);
                host.launch(call, jobs);
            }
        }
        for response in expired {
            write_response(stdin, &response).await?;
        }
    }
    Ok(step.done)
}

#[cfg(test)]
mod tests {
    /// Jev, the simulator and a deploy token reach 65 tools; a catalog that size must still start.
    #[test]
    fn a_catalog_past_the_running_call_limit_still_starts() {
        let spec = |index: usize| json!({"type":"function","name":format!("tool_{index}"),"description":"d","inputSchema":{"type":"object"}});
        let tool_host = |count: usize| ToolHost { tools: (0..count).map(spec).collect(), approval_tools: HashSet::new(), handler: Arc::new(|_, args| Box::pin(async move { Ok(args) })) };
        assert!(HostTools::new(tool_host(MAX_CALLS + 1)).is_ok());
        assert!(HostTools::new(tool_host(4000)).is_err(), "the byte limit still applies");
    }
    #[tokio::test]
    async fn dynamic_host_tools_run_as_many_at_once_as_the_mcp_host() {
        let barrier = Arc::new(tokio::sync::Barrier::new(MAX_CALLS));
        let release = barrier.clone();
        let handler: ToolHandler = Arc::new(move |_, args| {
            let barrier = release.clone();
            Box::pin(async move {
                barrier.wait().await;
                Ok(args)
            })
        });
        let mut protocol = Protocol::new(super::super::tests::config("codex"));
        let mut tools = HostTools::new(ToolHost { handler, ..host() }).unwrap();
        let mut calls = VecDeque::new();
        for index in 0..=MAX_CALLS {
            if index < MAX_CALLS {
                calls.push_back(tools.reserve(&json!({"id":format!("rpc-{index}"),"params":{"namespace":null,"tool":"pandacode_test","arguments":{},"callId":format!("call-{index}")}})).unwrap());
            } else {
                assert!(tools.reserve(&json!({"id":"rpc-over","params":{"namespace":null,"tool":"pandacode_test","arguments":{},"callId":"call-over"}})).is_err(), "one past the limit waits its turn");
            }
        }
        protocol.host = Some(tools);
        let mut cat = Command::new("/bin/cat").stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).kill_on_drop(true).spawn().unwrap();
        let mut stdin = cat.stdin.take().unwrap();
        let sink: Sink = Arc::new(|_| {});
        let (mut jobs, mut queued) = (tokio::task::JoinSet::new(), VecDeque::new());
        apply_step(&mut protocol, Step { calls: calls.into(), ..Step::default() }, &sink, &mut stdin, &mut jobs, &mut queued).await.unwrap();
        assert_eq!(jobs.len(), MAX_CALLS);
        // Every call holds the barrier until all of them run, so 8 at a time would time out here.
        tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(job) = jobs.join_next().await {
                job.unwrap();
            }
        })
        .await
        .unwrap();
    }

    use super::*;
    fn host() -> ToolHost {
        ToolHost {
            tools: vec![
                json!({"type":"function","name":"pandacode_test","description":"test","inputSchema":{"type":"object"}}),
            ],
            handler: Arc::new(|_, args| Box::pin(async move { Ok(args) })),
            approval_tools: HashSet::new(),
        }
    }
    fn request() -> Value {
        json!({"id":"rpc-1","params":{"namespace":null,"tool":"pandacode_test","arguments":{"ok":true},"callId":"call-1"}})
    }
    #[test]
    fn each_tool_keeps_its_own_timeout_and_the_harness_never_sees_it() {
        let mut slow = host();
        slow.tools.push(json!({"type":"function","name":"pandacode_slow","description":"slow","inputSchema":{"type":"object"},"timeoutSecs":150}));
        let mut state = HostTools::new(slow).unwrap();
        assert_eq!(state.reserve(&request()).unwrap().timeout, crate::agent_tools::DEFAULT_TOOL_TIMEOUT);
        let call = state.reserve(&json!({"id":"rpc-2","params":{"namespace":null,"tool":"pandacode_slow","arguments":{},"callId":"call-2"}})).unwrap();
        assert_eq!(call.timeout, Duration::from_secs(150));
        assert!(!json!(state.host.tools).to_string().contains("timeoutSecs"), "stripped before Codex's dynamicTools");
        // Both hosts start a computer call's budget when the request arrived, as MCP does.
        assert!(include_str!("host_tools.rs").contains(concat!("computer::tools::", "arrived(arrived, invoke)")));
        assert!(include_str!("mcp_host.rs").contains(concat!("computer::tools::", "arrived(")));
        // Hosts read the definition, never a tool name.
        for source in [include_str!("host_tools.rs"), include_str!("mcp_host.rs")] {
            assert!(!source.contains(concat!("computer::tools::", "tool_timeout")));
        }
    }
    #[tokio::test]
    async fn dispatch_preserves_rpc_and_returns_actual_json_result() {
        let mut state = HostTools::new(host()).unwrap();
        let call = state.reserve(&request()).unwrap();
        let mut jobs = tokio::task::JoinSet::new();
        state.launch(call, &mut jobs);
        let (id, result) = jobs.join_next().await.unwrap().unwrap();
        assert_eq!(id, "rpc-1");
        assert_eq!(result["id"], id);
        assert_eq!(result["result"]["success"], true);
        assert_eq!(result["result"]["contentItems"][0]["text"], "{\"ok\":true}");
    }
    #[test]
    fn moodboard_images_use_native_image_blocks_and_remain_bounded() {
        use base64::{engine::general_purpose::STANDARD, Engine};
        let image = json!({"_pandacodeImage":{"mimeType":"image/jpeg","data":STANDARD.encode([0xff,0xd8,0xff,0xd9]),"text":"A visual reference"}});
        let result = reply(json!(1), Ok(image));
        assert_eq!(result["result"]["success"], true);
        assert_eq!(result["result"]["contentItems"][1]["type"], "inputImage");
        assert!(result["result"]["contentItems"][1]["imageUrl"]
            .as_str()
            .unwrap()
            .starts_with("data:image/jpeg;base64,"));
        assert_eq!(
            reply(
                json!(2),
                Ok(json!({"_pandacodeImage":{"mimeType":"image/svg+xml","data":"PHN2Zz4="}}))
            )["result"]["success"],
            false
        );
        assert_eq!(
            reply(
                json!(3),
                Ok(
                    json!({"_pandacodeImage":{"mimeType":"image/jpeg","data":"a".repeat(3*1024*1024)}})
                )
            )["result"]["success"],
            false
        );
    }
    #[test]
    fn unknown_namespace_duplicate_rpc_and_oversized_arguments_are_rejected() {
        let mut state = HostTools::new(host()).unwrap();
        let mut req = request();
        req["params"]["namespace"] = json!("foreign");
        assert!(state.reserve(&req).is_err());
        req = request();
        state.reserve(&req).unwrap();
        assert!(state.reserve(&req).is_err());
        state.finish(&req["id"]);
        req["params"]["arguments"] = json!({"text":"x".repeat(REQUEST_LIMIT + 1)});
        assert!(state.reserve(&req).is_err());
    }
    #[test]
    fn vm_manage_colab_create_gets_extended_timeout_while_other_vm_calls_stay_default() {
        let limit = tool_timeout("pandacode_vm_manage", &json!({"action": "create", "provider": "colab"}));
        assert!(limit > Duration::from_secs(110));
        assert!(limit < Duration::from_secs(360));
        assert_eq!(tool_timeout("pandacode_vm_manage", &json!({"action": "create", "provider": "local"})), HOST_TOOL_TIMEOUT);
        assert_eq!(tool_timeout("pandacode_vm_manage", &json!({"action": "stop", "name": "colab:ep"})), HOST_TOOL_TIMEOUT);
        assert_eq!(tool_timeout("pandacode_vm_list", &json!({})), HOST_TOOL_TIMEOUT);
        assert_eq!(tool_timeout("pandacode_vm_exec", &json!({"command": "echo hi"})), HOST_TOOL_TIMEOUT);
    }

    #[test]
    fn cancellation_replies_once_and_output_is_bounded() {
        let mut state = HostTools::new(host()).unwrap();
        state.reserve(&request()).unwrap();
        let replies = state.cancel();
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0]["result"]["success"], false);
        assert!(state.cancel().is_empty());
        assert_eq!(
            reply(json!(4), Ok(json!("x".repeat(140000))))["result"]["success"],
            false
        );
    }
}

#[cfg(test)]
mod protocol_tests {
    use super::*;
    fn host(protected: bool) -> ToolHost {
        ToolHost {
            tools: vec![
                json!({"type":"function","name":"pandacode_test","description":"test","inputSchema":{"type":"object"}}),
            ],
            handler: Arc::new(|_, args| Box::pin(async move { Ok(args) })),
            approval_tools: if protected {
                HashSet::from(["pandacode_test".into()])
            } else {
                HashSet::new()
            },
        }
    }
    fn protocol(mode: &str, protected: bool) -> Protocol {
        let mut cfg = super::super::tests::config("codex");
        cfg.mode = mode.into();
        let mut p = Protocol::new(cfg);
        p.host = Some(HostTools::new(host(protected)).unwrap());
        p.remote_id = "thread".into();
        p.turn_id = "turn".into();
        p
    }
    fn request() -> Value {
        json!({"id":"rpc","method":"item/tool/call","params":{"threadId":"thread","turnId":"turn","namespace":null,"tool":"pandacode_test","arguments":{"ok":true},"callId":"call"}})
    }
    fn question() -> Value {
        json!({"id":7,"method":"item/tool/requestUserInput","params":{"threadId":"thread","turnId":"turn","itemId":"q-item","isBlocking":true,"questions":[{"id":"q","header":"Choice","question":"Which?","isOther":false,"isSecret":false,"options":[{"label":"A","description":"First"}]}]}})
    }
    #[test]
    fn host_catalog_is_advertised_on_new_threads_only() {
        let mut p = protocol("ask", false);
        assert_eq!(
            p.initial()["params"]["capabilities"]["experimentalApi"],
            true
        );
        p.remote_id.clear();
        let step = p.receive(json!({"id":1,"result":{}})).unwrap();
        assert_eq!(
            step.write[1]["params"]["dynamicTools"][0]["name"],
            "pandacode_test"
        );
        p.remote_id = "thread".into();
        let resume = p.receive(json!({"id":1,"result":{}})).unwrap();
        assert!(resume.write[1]["params"].get("dynamicTools").is_none());
    }
    #[test]
    fn protected_host_calls_wait_for_explicit_approval_in_ask_and_auto() {
        for mode in ["ask", "auto"] {
            let mut p = protocol(mode, true);
            let step = p.receive(request()).unwrap();
            assert!(step.calls.is_empty());
            assert!(step.write.is_empty());
            let event = step
                .events
                .iter()
                .find(|event| event.kind == "approval")
                .unwrap();
            let id = event.request_id.as_ref().unwrap();
            let approved = p.approval_step(id, true);
            assert_eq!(approved.calls.len(), 1);
            assert_eq!(approved.calls[0].id, "rpc");
            assert!(p.approval_step(id, true).calls.is_empty());
        }
    }
    #[test]
    fn plan_denies_mutation_full_allows_and_read_only_calls_work_in_plan() {
        let mut p = protocol("plan", true);
        let step = p.receive(request()).unwrap();
        assert!(step.calls.is_empty());
        assert_eq!(step.write[0]["result"]["success"], false);
        assert!(step.events.is_empty());
        let mut p = protocol("full", true);
        assert_eq!(p.receive(request()).unwrap().calls.len(), 1);
        // An unlisted non-approval tool is NOT allowlisted as plan-safe, so Plan denies it.
        let mut p = protocol("plan", false);
        let denied = p.receive(request()).unwrap();
        assert!(denied.calls.is_empty());
        assert_eq!(denied.write[0]["result"]["success"], false);
        // Genuine read-only tools remain allowed in Plan mode.
        let mut p = protocol("plan", false);
        let mut ro = host(false);
        ro.tools[0]["name"] = json!("pandacode_list_tasks");
        p.host = Some(HostTools::new(ro).unwrap());
        let mut ro_req = request();
        ro_req["params"]["tool"] = json!("pandacode_list_tasks");
        assert_eq!(p.receive(ro_req).unwrap().calls.len(), 1);
    }
    #[test]
    fn plan_workers_and_design_only_leads_follow_three_way_design_tool_policy() {
        let make_protocol = |read_only: bool| {
            let mut p = protocol("plan", true);
            let mut catalog = host(true);
            for name in ["pandacode_design_list", "pandacode_design_system", "pandacode_design_write"] {
                if !(read_only && name == "pandacode_design_write") {
                    catalog.tools.push(json!({"type":"function","name":name,"description":"Design tool","inputSchema":{"type":"object"}}));
                }
            }
            p.host = Some(HostTools::new(catalog).unwrap());
            p
        };
        let run = |tool: &str, agent: PlanDesignAgent, read_only: bool| {
            let mut p = make_protocol(read_only);
            let mut req = request();
            req["params"]["tool"] = json!(tool);
            req["params"]["arguments"] = json!({"action":"write"});
            let mut step = Step::default();
            p.host_tool_request_with(req, &mut step, |_, name, args| {
                plan_design_tool_policy_with(name, args, || Some(agent))
            });
            (p, step)
        };
        let desktop_worker = PlanDesignAgent {
            sandboxed_design_worker: true,
            design_only_lead: false,
            design_tool_auto_approve: true,
            design_approval_required: false,
            user_plan_mode: false,
        };
        let bot_worker = PlanDesignAgent {
            sandboxed_design_worker: true,
            design_only_lead: false,
            design_tool_auto_approve: false,
            design_approval_required: true,
            user_plan_mode: false,
        };
        let user_plan = PlanDesignAgent {
            sandboxed_design_worker: false,
            design_only_lead: false,
            design_tool_auto_approve: false,
            design_approval_required: false,
            user_plan_mode: true,
        };
        let user_plan_design_lead = PlanDesignAgent {
            design_only_lead: true,
            ..user_plan
        };
        let full_desktop_lead = PlanDesignAgent {
            sandboxed_design_worker: false,
            design_only_lead: true,
            design_tool_auto_approve: true,
            design_approval_required: false,
            user_plan_mode: false,
        };
        let ask_desktop_lead = PlanDesignAgent {
            sandboxed_design_worker: false,
            design_only_lead: true,
            design_tool_auto_approve: false,
            design_approval_required: false,
            user_plan_mode: false,
        };
        let bot_full_lead = PlanDesignAgent {
            sandboxed_design_worker: false,
            design_only_lead: true,
            design_tool_auto_approve: false,
            design_approval_required: true,
            user_plan_mode: false,
        };

        for tool in ["pandacode_design_write", "pandacode_design_system"] {
            // Allow: desktop sandboxed worker and full desktop Design-only lead.
            for allowed in [desktop_worker, full_desktop_lead] {
                let (_, step) = run(tool, allowed, false);
                assert_eq!(step.calls.len(), 1, "{tool} {allowed:?}");
                assert!(step.events.iter().all(|event| event.kind != "approval"));
            }
            // Deny: user Plan mode (ordinary or Design-only lead), bot sandboxed worker.
            for denied in [user_plan, user_plan_design_lead, bot_worker] {
                let (_, step) = run(tool, denied, false);
                assert!(step.calls.is_empty(), "{tool} {denied:?}");
                assert!(step.events.iter().all(|event| event.kind != "approval"));
                assert!(step.write[0].to_string().contains("unavailable in Plan mode"));
            }
            // Prompt: ask/auto desktop Design-only lead and bot Design-only lead -> emits approval,
            // and approving executes the call while declining refuses it.
            for prompted in [ask_desktop_lead, bot_full_lead] {
                let (mut p, step) = run(tool, prompted, false);
                assert!(step.calls.is_empty(), "{tool} {prompted:?}");
                assert!(step.write.is_empty(), "{tool} {prompted:?}");
                let event = step.events.iter().find(|event| event.kind == "approval").expect("must prompt");
                assert_eq!(event.data.as_ref().unwrap()["designApprovalRequired"], true);
                assert_eq!(event.data.as_ref().unwrap()[crate::worker_approvals::VERIFIED_DESIGN_TOOL], true);
                assert!(crate::worker_approvals::is_design_tool_approval(event));
                let id = event.request_id.clone().unwrap();
                let approved = p.decision_step_with(&id, true, true, |_, name, args| {
                    plan_design_tool_policy_with(name, args, || Some(prompted))
                });
                assert_eq!(approved.calls.len(), 1, "approving prompted design write must execute");
            }
        }
        // Read-only worker refusal happens before policy check.
        let (_, critique) = run("pandacode_design_system", user_plan, true);
        assert!(critique.calls.is_empty());
        assert!(critique.write[0].to_string().contains("read-only"));
        // Non-design protected tools are always denied in Plan mode.
        for agent in [desktop_worker, full_desktop_lead, ask_desktop_lead] {
            let (_, step) = run("pandacode_test", agent, false);
            assert!(step.calls.is_empty());
            assert!(step.events.iter().all(|event| event.kind != "approval"));
            assert!(step.write[0].to_string().contains("unavailable in Plan mode"));
        }
    }
    #[test]
    fn read_only_design_changes_are_refused_before_any_approval_prompt() {
        let design = |names: &[&str]| ToolHost {
            tools: names.iter().map(|name| json!({"type":"function","name":name,"description":"d","inputSchema":{"type":"object"}})).collect(),
            ..host(false)
        };
        let mut req = request();
        req["params"]["tool"] = json!("pandacode_design_system");
        req["params"]["arguments"] = json!({"action":"extract"});
        let mut p = protocol("ask", false);
        p.host = Some(HostTools::new(design(&["pandacode_design_list", "pandacode_design_system"])).unwrap());
        let step = p.receive(req.clone()).unwrap();
        assert!(step.calls.is_empty());
        assert!(step.events.iter().all(|event| event.kind != "approval"), "no approval was asked");
        assert_eq!(step.write[0]["result"]["success"], false);
        assert!(step.write[0].to_string().contains("read-only"), "{}", step.write[0]);
        let mut p = protocol("ask", false);
        p.host = Some(HostTools::new(design(&["pandacode_design_list", "pandacode_design_system", "pandacode_design_write"])).unwrap());
        let step = p.receive(req).unwrap();
        assert!(step.calls.is_empty());
        assert!(step.events.iter().any(|event| event.kind == "approval"));
    }
    #[test]
    fn cloud_cli_asks_even_in_full_mode() {
        let mut p = protocol("full", false);
        let mut cloud = host(false);
        cloud.tools[0]["name"] = json!("pandacode_cloud_cli");
        cloud.approval_tools.insert("pandacode_cloud_cli".into());
        p.host = Some(HostTools::new(cloud).unwrap());
        let mut req = request();
        req["params"]["tool"] = json!("pandacode_cloud_cli");
        let step = p.receive(req).unwrap();
        assert!(step.calls.is_empty());
        let event = step.events.iter().find(|event| event.kind == "approval").unwrap();
        assert_eq!(p.approval_step(event.request_id.as_ref().unwrap(), true).calls.len(), 1);
    }
    #[test]
    fn design_writes_ask_in_full_mode_only_on_bot_threads() {
        let never = || -> Result<bool, String> { panic!("no bot lookup for this tool") };
        for (tool, args) in [
            ("pandacode_design_write", json!({})),
            ("pandacode_design_patch", json!({})),
            ("pandacode_design_resolve", json!({})),
            ("pandacode_design_system", json!({"action":"extract"})),
        ] {
            assert!(asks_in_full_mode_with(tool, &args, || Ok(true)), "{tool}");
            assert!(!asks_in_full_mode_with(tool, &args, || Ok(false)), "{tool}");
            // An unknown owner may be a bot: fail closed.
            assert!(asks_in_full_mode_with(tool, &args, || Err("locked".into())), "{tool}");
        }
        // Reads never ask, and never look the owner up.
        assert!(!asks_in_full_mode_with("pandacode_design_list", &json!({}), never));
        assert!(!asks_in_full_mode_with("pandacode_design_system", &json!({"action":"read"}), never));
        assert!(!asks_in_full_mode_with("pandacode_test", &json!({}), never));
        // Always-ask tools ask on every thread.
        assert!(asks_in_full_mode_with("pandacode_cloud_cli", &json!({}), never));
    }
    #[test]
    fn a_bots_team_workers_ask_for_design_writes_in_full_mode_and_fail_closed() {
        let root = std::env::temp_dir().join(format!("pandacode-bot-worker-{}", crate::storage::id()));
        std::fs::create_dir_all(&root).unwrap();
        let store = crate::storage::Store::open(std::path::Path::new(":memory:")).unwrap();
        let input = crate::bots::BotInput { name: "Scout".into(), role: "Designer".into(), instructions: "Be brief.".into(), provider: "claude".into(), model: "default".into(), mode: "full".into(), ..Default::default() };
        let bot = crate::bots::create(&store, &input, &root).unwrap();
        let (lead, _) = crate::bots::thread_session(&store, &bot, "web", "thread-1", "Design").unwrap();
        let worker = store.create_session(&bot.project_id, "claude", "default", "full").unwrap();
        let task = store.create_session(&bot.project_id, "claude", "default", "full").unwrap();
        store.db.execute("INSERT INTO architect_workers(parent_session_id,worker_id,session_id) VALUES(?1,'w1',?2)", rusqlite::params![lead, worker.id]).unwrap();
        let write = ("pandacode_design_write", json!({}));
        let asks = |session: &str| asks_in_full_mode_with(write.0, &write.1, || bot_thread_in(&store, session));
        assert!(asks(&lead));
        // The bot's worker asks as the bot does; an ordinary task runs it directly.
        assert!(asks(&worker.id));
        assert!(!asks(&task.id));
        crate::bots::detach_thread(&store, &lead).unwrap();
        assert!(asks(&lead));
        assert!(asks(&worker.id));
        // A team chain that cannot be read may hide a bot: ask.
        store.db.execute_batch("DROP TABLE architect_workers").unwrap();
        assert!(bot_thread_in(&store, &worker.id).is_err());
        assert!(asks(&worker.id));
        let _ = std::fs::remove_dir_all(&root);
    }
    #[test]
    fn a_full_mode_design_write_with_an_unknown_owner_asks_first() {
        // Unit tests have no app, so the owner lookup fails and the thread may be a bot's.
        let mut p = protocol("full", false);
        let mut design = host(false);
        design.tools[0]["name"] = json!("pandacode_design_write");
        design.approval_tools.insert("pandacode_design_write".into());
        p.host = Some(HostTools::new(design).unwrap());
        let mut req = request();
        req["params"]["tool"] = json!("pandacode_design_write");
        let step = p.receive(req).unwrap();
        assert!(step.calls.is_empty());
        let event = step.events.iter().find(|event| event.kind == "approval").unwrap();
        assert_eq!(event.data.as_ref().unwrap()["designApprovalRequired"], true);
        assert_eq!(p.approval_step(event.request_id.as_ref().unwrap(), true).calls.len(), 1);
        // Any other protected tool still runs directly in Full mode.
        let mut p = protocol("full", false);
        let mut other = host(false);
        other.approval_tools.insert("pandacode_test".into());
        p.host = Some(HostTools::new(other).unwrap());
        assert_eq!(p.receive(request()).unwrap().calls.len(), 1);
    }

    #[test]
    fn codex_live_rechecks_refuse_protected_non_design_tools_pre_prompt_and_post_approval() {
        let root = std::env::temp_dir().join(format!("pandacode-codex-live-{}", crate::storage::id()));
        std::fs::create_dir_all(&root).unwrap();
        let store = crate::storage::Store::open(std::path::Path::new(":memory:")).unwrap();
        let project = store.add_project(&root).unwrap();
        let make_design_only_team = |db: &crate::storage::Store, sid: &str| {
            let cfg = crate::architect::TeamConfig {
                auto: false,
                roster_only: false,
                name: None,
                workers: vec![crate::architect::WorkerProfile {
                    id: "w1".into(),
                    name: "Designer".into(),
                    provider: "codex".into(),
                    model: "default".into(),
                    reasoning_effort: None,
                }],
                catalog: vec![],
                max_parallel: 0,
                max_rounds: 0,
                max_assignments: 0,
                workspace: "shared".into(),
                summary_limit: 0,
                lead_guidance: None,
            environment: Default::default(),
            use_global_environment: true,
                council: None,
                design_mode: Some(crate::architect::DesignModeConfig {
                    variations: 2,
                    rounds: 1,
                    implement: false,
                }),
            };
            let mut team = crate::architect::new_team(sid.to_owned(), cfg);
            team.status = "running".into();
            team.generation = 1;
            let content = serde_json::to_string(&team).unwrap();
            db.db
                .execute(
                    "INSERT OR REPLACE INTO architect_teams(session_id,content) VALUES(?1,?2)",
                    rusqlite::params![sid, content],
                )
                .unwrap();
        };

        // Case A: Pre-prompt refusal across BOTH `"full"` and `"ask"` launch modes when live
        // store/agent transitions to (1) Design-only (`implement: false`), (2) Plan mode, or
        // (3) `agent.stopped = true`.
        for mode in ["full", "ask"] {
            // (1) Switched to Design-only (implement: false) in store.
            let sid = store.create_session(&project.id, "codex", "default", mode).unwrap().id;
            make_design_only_team(&store, &sid);
            let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
            let agent = crate::RunningAgent::new(tx, Arc::new(std::sync::atomic::AtomicBool::new(false)));
            let live = mcp_host::live_agent_state_from(&agent, &store, &sid);
            assert!(live.design_only_lead && live.plan_mode && !live.stopped);

            let mut p = protocol(mode, true);
            p.config.session_id = sid.clone();
            let mut step = Step::default();
            p.host_tool_request_with_checks(request(), &mut step, plan_design_tool_policy, |_| Some(live));
            assert!(step.calls.is_empty(), "{mode} design-only pre-prompt must not execute");
            assert!(step.events.is_empty(), "{mode} design-only pre-prompt must not prompt");
            assert!(step.write[0].to_string().contains("Design-only mode"), "{}", step.write[0]);

            // (2) Switched to Plan mode in store.
            let sid_plan = store.create_session(&project.id, "codex", "default", mode).unwrap().id;
            store.db.execute("UPDATE sessions SET mode = 'plan' WHERE id = ?1", rusqlite::params![sid_plan]).unwrap();
            let live_plan = mcp_host::live_agent_state_from(&agent, &store, &sid_plan);
            assert!(live_plan.user_plan_mode && live_plan.plan_mode);

            let mut p = protocol(mode, true);
            p.config.session_id = sid_plan.clone();
            let mut step = Step::default();
            p.host_tool_request_with_checks(request(), &mut step, plan_design_tool_policy, |_| Some(live_plan));
            assert!(step.calls.is_empty(), "{mode} plan pre-prompt must not execute");
            assert!(step.events.is_empty(), "{mode} plan pre-prompt must not prompt");
            assert!(step.write[0].to_string().contains("unavailable in Plan mode"), "{}", step.write[0]);

            // (3) agent.stopped = true.
            let sid_stop = store.create_session(&project.id, "codex", "default", mode).unwrap().id;
            let (tx_s, _rx_s) = tokio::sync::mpsc::unbounded_channel();
            let stopped_flag = Arc::new(std::sync::atomic::AtomicBool::new(true));
            let stopped_agent = crate::RunningAgent::new(tx_s, stopped_flag);
            let live_stopped = mcp_host::live_agent_state_from(&stopped_agent, &store, &sid_stop);
            assert!(live_stopped.stopped);

            let mut p = protocol(mode, true);
            p.config.session_id = sid_stop.clone();
            let mut step = Step::default();
            p.host_tool_request_with_checks(request(), &mut step, plan_design_tool_policy, |_| Some(live_stopped));
            assert!(step.calls.is_empty(), "{mode} stopped pre-prompt must not execute");
            assert!(step.events.is_empty(), "{mode} stopped pre-prompt must not prompt");
            assert!(step.write[0].to_string().contains("Agent has stopped"), "{}", step.write[0]);
        }

        // Case B: Post-approval refusal in `decision_step_with_checks` when an `"ask"` (or
        // `"full"` always-ask) request is pending and the live agent/store tightens BEFORE approval.
        for (scenario, expected_err) in [
            ("design_only", "Design-only mode"),
            ("plan", "unavailable in Plan mode"),
            ("stopped", "Agent has stopped"),
        ] {
            let sid = store.create_session(&project.id, "codex", "default", "ask").unwrap().id;
            let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
            let stopped_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let agent = crate::RunningAgent::new(tx, stopped_flag.clone());
            let initial_live = mcp_host::live_agent_state_from(&agent, &store, &sid);
            assert!(!initial_live.design_only_lead && !initial_live.plan_mode && !initial_live.stopped);

            let mut p = protocol("ask", true);
            p.config.session_id = sid.clone();
            let mut step = Step::default();
            p.host_tool_request_with_checks(request(), &mut step, plan_design_tool_policy, |_| Some(initial_live));
            let approval_id = step
                .events
                .iter()
                .find(|e| e.kind == "approval")
                .expect("ask mode must emit approval")
                .request_id
                .clone()
                .unwrap();

            // Mutate live state while approval is pending.
            match scenario {
                "design_only" => make_design_only_team(&store, &sid),
                "plan" => {
                    store.db.execute("UPDATE sessions SET mode = 'plan' WHERE id = ?1", rusqlite::params![sid]).unwrap();
                }
                "stopped" => stopped_flag.store(true, std::sync::atomic::Ordering::SeqCst),
                _ => unreachable!(),
            }
            let updated_live = mcp_host::live_agent_state_from(&agent, &store, &sid);
            let approved = p.decision_step_with_checks(
                &approval_id,
                true,
                true,
                plan_design_tool_policy,
                |_| Some(updated_live),
            );
            assert!(approved.calls.is_empty(), "{scenario} post-approval must refuse execution");
            assert_eq!(approved.write[0]["result"]["success"], false);
            assert!(
                approved.write[0].to_string().contains(expected_err),
                "{scenario}: expected '{expected_err}', got {}",
                approved.write[0]
            );
        }

        // Case C: `plan_design_agent_from` respects live `agent.stopped`, live `session.mode == "plan"`,
        // and live `is_design_only_lead`.
        {
            let sid = store.create_session(&project.id, "codex", "default", "ask").unwrap().id;
            let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
            let stopped_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let agent = crate::RunningAgent::new(tx, stopped_flag.clone());
            // Initially not design-only: denied.
            let initial = plan_design_agent_from(&agent, &store, &sid);
            assert_eq!(
                plan_design_tool_policy_with("pandacode_design_write", &json!({}), || initial),
                PlanDesignToolPolicy::Deny
            );
            // Enable live Design-only in store: now Prompts (ask mode).
            make_design_only_team(&store, &sid);
            let design_only = plan_design_agent_from(&agent, &store, &sid);
            assert_eq!(
                plan_design_tool_policy_with("pandacode_design_write", &json!({}), || design_only),
                PlanDesignToolPolicy::Prompt
            );
            // Switch session to live Plan mode: user_plan_mode overrides to Deny.
            store.db.execute("UPDATE sessions SET mode = 'plan' WHERE id = ?1", rusqlite::params![sid]).unwrap();
            let live_plan = plan_design_agent_from(&agent, &store, &sid);
            assert_eq!(
                plan_design_tool_policy_with("pandacode_design_write", &json!({}), || live_plan),
                PlanDesignToolPolicy::Deny
            );
            // Mark agent stopped: plan_design_agent_from returns None -> Deny.
            stopped_flag.store(true, std::sync::atomic::Ordering::SeqCst);
            assert!(plan_design_agent_from(&agent, &store, &sid).is_none());
            assert_eq!(
                plan_design_tool_policy_with("pandacode_design_write", &json!({}), || plan_design_agent_from(&agent, &store, &sid)),
                PlanDesignToolPolicy::Deny
            );
        }

        // Case D: corrupt `architect_teams.content` fails closed in both `mcp_host::live_agent_state_from`
        // and `plan_design_agent_from`.
        {
            let sid = store.create_session(&project.id, "codex", "default", "full").unwrap().id;
            store
                .db
                .execute(
                    "INSERT INTO architect_teams(session_id,content) VALUES(?1,?2)",
                    rusqlite::params![sid, "{corrupt json"],
                )
                .unwrap();
            let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
            let agent = crate::RunningAgent::new(tx, Arc::new(std::sync::atomic::AtomicBool::new(false)));
            let live = mcp_host::live_agent_state_from(&agent, &store, &sid);
            assert!(live.design_only_lead && live.plan_mode && !live.stopped);
            let plan_agent = plan_design_agent_from(&agent, &store, &sid).unwrap();
            assert!(plan_agent.design_only_lead);
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn codex_non_approval_mutating_host_tools_are_refused_in_plan_workers_and_design_only_leads() {
        let mutating = [
            "pandacode_schedule_message",
            "pandacode_schedule_wakeup",
            "pandacode_cancel_schedule",
            "pandacode_bot_message_bot",
            "pandacode_bot_schedule",
            "pandacode_bot_remember",
            "pandacode_bot_forget",
            "pandacode_bot_cancel_schedule",
            "pandacode_bot_notify",
        ];
        let safe = [
            "pandacode_list_schedules",
            "pandacode_bot_recall",
            "pandacode_bot_list_schedules",
            "pandacode_dispatch_workers",
            "pandacode_checkpoint_worker",
            "pandacode_send_team_message",
            "pandacode_design_list",
        ];
        let make_protocol = |mode: &str| {
            let mut p = protocol(mode, false);
            let catalog = ToolHost {
                tools: mutating
                    .iter()
                    .chain(safe.iter())
                    .chain(["pandacode_design_system"].iter())
                    .map(|name| json!({"type":"function","name":name,"description":"d","inputSchema":{"type":"object"}}))
                    .collect(),
                approval_tools: HashSet::new(),
                handler: Arc::new(|_, args| Box::pin(async move { Ok(args) })),
            };
            p.host = Some(HostTools::new(catalog).unwrap());
            p
        };

        let states = [
            (
                "plan task",
                "plan",
                mcp_host::LiveAgentState {
                    user_plan_mode: true,
                    plan_mode: true,
                    ..mcp_host::LiveAgentState::default()
                },
                "unavailable in Plan mode",
            ),
            (
                "read-only worker",
                "plan",
                mcp_host::LiveAgentState {
                    plan_mode: true,
                    ..mcp_host::LiveAgentState::default()
                },
                "unavailable in Plan mode",
            ),
            (
                "sandboxed design worker",
                "plan",
                mcp_host::LiveAgentState {
                    plan_mode: true,
                    sandboxed_design_worker: true,
                    ..mcp_host::LiveAgentState::default()
                },
                "unavailable in Plan mode",
            ),
            (
                "design-only lead (plan)",
                "plan",
                mcp_host::LiveAgentState {
                    plan_mode: true,
                    design_only_lead: true,
                    ..mcp_host::LiveAgentState::default()
                },
                "Design-only mode",
            ),
            (
                "design-only lead (full)",
                "full",
                mcp_host::LiveAgentState {
                    plan_mode: true,
                    design_only_lead: true,
                    ..mcp_host::LiveAgentState::default()
                },
                "Design-only mode",
            ),
        ];

        for (label, mode, live, expected_err) in states {
            for tool in mutating {
                let mut p = make_protocol(mode);
                let mut req = request();
                req["params"]["tool"] = json!(tool);
                req["params"]["arguments"] = json!({});
                let mut step = Step::default();
                p.host_tool_request_with_checks(
                    req,
                    &mut step,
                    |_, _, _| PlanDesignToolPolicy::Deny,
                    |_| Some(live),
                );
                assert!(step.calls.is_empty(), "{label} {tool} must not execute");
                assert!(step.events.is_empty(), "{label} {tool} must not prompt");
                assert!(
                    step.write[0].to_string().contains(expected_err),
                    "{label} {tool}: {}",
                    step.write[0]
                );
            }
            if mode == "plan" {
                for tool in mutating {
                    let mut p = make_protocol(mode);
                    let mut req = request();
                    req["params"]["tool"] = json!(tool);
                    req["params"]["arguments"] = json!({});
                    let mut step = Step::default();
                    p.host_tool_request_with_checks(
                        req,
                        &mut step,
                        |_, _, _| PlanDesignToolPolicy::Deny,
                        |_| None,
                    );
                    assert!(step.calls.is_empty(), "{label} (no live) {tool} must not execute");
                    assert!(
                        step.write[0].to_string().contains("unavailable in Plan mode"),
                        "{label} (no live) {tool}: {}",
                        step.write[0]
                    );
                }
            }
            for tool in safe {
                let mut p = make_protocol(mode);
                let mut req = request();
                req["params"]["tool"] = json!(tool);
                req["params"]["arguments"] = json!({});
                let mut step = Step::default();
                p.host_tool_request_with_checks(
                    req,
                    &mut step,
                    |_, _, _| PlanDesignToolPolicy::Deny,
                    |_| Some(live),
                );
                assert_eq!(step.calls.len(), 1, "{label} {tool} must remain allowed");
            }
            // Read-only pandacode_design_system remains allowed.
            let mut p = make_protocol(mode);
            let mut req = request();
            req["params"]["tool"] = json!("pandacode_design_system");
            req["params"]["arguments"] = json!({"action": "read"});
            let mut step = Step::default();
            p.host_tool_request_with_checks(
                req,
                &mut step,
                |_, _, _| PlanDesignToolPolicy::Deny,
                |_| Some(live),
            );
            assert_eq!(step.calls.len(), 1, "{label} pandacode_design_system(read) must remain allowed");
        }

        // Normal ask/full mode still executes non-approval mutating tools without prompting.
        for mode in ["ask", "full"] {
            for tool in mutating {
                let mut p = make_protocol(mode);
                let mut req = request();
                req["params"]["tool"] = json!(tool);
                req["params"]["arguments"] = json!({});
                let mut step = Step::default();
                p.host_tool_request_with_checks(
                    req,
                    &mut step,
                    |_, _, _| PlanDesignToolPolicy::Deny,
                    |_| Some(mcp_host::LiveAgentState::default()),
                );
                assert_eq!(step.calls.len(), 1, "normal {mode} {tool} must execute");
                assert!(step.events.is_empty(), "normal {mode} {tool} must not prompt");
            }
        }
    }

    #[test]
    fn codex_stopped_agent_refuses_even_plan_safe_read_only_host_tools() {
        let safe_tools = [
            ("pandacode_design_list", json!({})),
            ("pandacode_code_search", json!({"query": "main"})),
            ("pandacode_dispatch_workers", json!({})),
            ("pandacode_design_system", json!({"action": "read"})),
        ];
        let stopped = mcp_host::LiveAgentState {
            stopped: true,
            ..mcp_host::LiveAgentState::default()
        };
        for mode in ["plan", "ask", "full"] {
            for (tool, args) in &safe_tools {
                let mut p = protocol(mode, false);
                let catalog = ToolHost {
                    tools: safe_tools
                        .iter()
                        .map(|(name, _)| json!({"type":"function","name":name,"description":"d","inputSchema":{"type":"object"}}))
                        .collect(),
                    approval_tools: HashSet::new(),
                    handler: Arc::new(|_, args| Box::pin(async move { Ok(args) })),
                };
                p.host = Some(HostTools::new(catalog).unwrap());
                let mut req = request();
                req["params"]["tool"] = json!(tool);
                req["params"]["arguments"] = args.clone();
                let mut step = Step::default();
                p.host_tool_request_with_checks(
                    req,
                    &mut step,
                    |_, _, _| PlanDesignToolPolicy::Allow,
                    |_| Some(stopped),
                );
                assert!(step.calls.is_empty(), "{mode} {tool} must not execute when stopped");
                assert!(step.events.is_empty(), "{mode} {tool} must not prompt when stopped");
                assert!(
                    step.write[0].to_string().contains("Agent has stopped."),
                    "{mode} {tool}: {}",
                    step.write[0]
                );
            }
        }
    }
    #[test]
    fn paid_colab_runtimes_ask_even_in_full_mode() {
        let ask = |tool: &str, arguments: Value| {
            let mut p = protocol("full", false);
            let mut colab = host(false);
            colab.tools[0]["name"] = json!(tool);
            colab.approval_tools.insert(tool.into());
            p.host = Some(HostTools::new(colab).unwrap());
            let mut req = request();
            req["params"]["tool"] = json!(tool);
            req["params"]["arguments"] = arguments;
            let step = p.receive(req).unwrap();
            (step.calls.is_empty(), step.events.iter().any(|event| event.kind == "approval"))
        };
        assert_eq!(ask("pandacode_colab_manage", json!({"action":"create"})), (true, true));
        assert_eq!(ask("pandacode_colab_run_python", json!({"code":"1","autoCreate":true})), (true, true));
        // A run on an existing runtime spends nothing new: full access runs it.
        assert_eq!(ask("pandacode_colab_run_python", json!({"code":"1"})), (false, false));
    }
    #[test]
    fn png_plots_and_jpeg_moodboards_pass_only_with_matching_bytes() {
        use base64::{engine::general_purpose::STANDARD, Engine};
        let png = STANDARD.encode(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR");
        let jpeg = STANDARD.encode([0xff, 0xd8, 0xff, 0xd9]);
        let image = |mime: &str, data: &str, text: &str| json!({"_pandacodeImage":{"mimeType":mime,"data":data,"text":text}});
        let (mime, data, text) = image_content(&image("image/png", &png, "plot")).unwrap().unwrap();
        assert_eq!((mime.as_str(), data.as_str(), text.as_str()), ("image/png", png.as_str(), "plot"));
        let reply = reply(json!("rpc"), Ok(image("image/png", &png, "plot")));
        assert_eq!(reply["result"]["contentItems"][1]["imageUrl"], format!("data:image/png;base64,{png}"));
        assert!(image_content(&image("image/jpeg", &jpeg, "ref")).unwrap().is_some());
        assert!(image_content(&image("image/png", &jpeg, "x")).is_err(), "JPEG bytes are not a PNG");
        assert!(image_content(&image("image/jpeg", &png, "x")).is_err(), "PNG bytes are not a JPEG");
        assert!(image_content(&image("image/gif", "R0lGODlh", "x")).is_err());
        assert!(image_content(&image("image/png", &png, &"t".repeat(IMAGE_TEXT_MAX + 1))).is_err());
        assert!(image_content(&image("image/png", &png, &"t".repeat(IMAGE_TEXT_MAX))).is_ok());
    }
    #[test]
    fn foreign_and_missing_scope_never_dispatch() {
        for (key, value) in [
            ("threadId", json!("foreign")),
            ("turnId", json!("stale")),
            ("threadId", Value::Null),
            ("turnId", Value::Null),
        ] {
            let mut p = protocol("full", false);
            let mut req = request();
            req["params"][key] = value;
            let step = p.receive(req).unwrap();
            assert!(step.calls.is_empty());
            assert_eq!(step.write.len(), 1);
        }
    }
    #[test]
    fn colab_approval_expiry_releases_the_reservation_once() {
        let (mut p, req) = colab_protocol("ask", "pandacode_colab_manage", json!({"action":"create"}));
        let step = p.receive(req.clone()).unwrap();
        let id = step.events[0].request_id.clone().unwrap();
        let deadline = p.approval_deadline().unwrap();
        assert!(p.expire_approvals(deadline - Duration::from_millis(1)).write.is_empty());
        let expired = p.expire_approvals(deadline);
        assert_eq!(expired.write.len(), 1);
        assert_eq!(expired.events[0].kind, "approval_cancelled");
        assert!(p.approval_step(&id, true).calls.is_empty());
        assert!(p.cancel_requests().write.is_empty());
        assert!(p.approval_deadline().is_none());
        assert_eq!(p.receive(req).unwrap().events[0].kind, "approval");
    }

    fn colab_protocol(mode: &str, tool: &str, args: Value) -> (Protocol, Value) {
        let mut p = protocol(mode, false);
        let mut tools = host(false);
        tools.tools[0]["name"] = json!(tool);
        if tool != "pandacode_colab_status" {
            tools.approval_tools.insert(tool.into());
        }
        p.host = Some(HostTools::new(tools).unwrap());
        let mut req = request();
        req["params"]["tool"] = json!(tool);
        req["params"]["arguments"] = args;
        (p, req)
    }

    #[tokio::test(start_paused = true)]
    async fn codex_colab_late_approval_and_resolved_approval_clear_the_timer() {
        let (mut p, req) = colab_protocol("ask", "pandacode_colab_manage", json!({"action":"create"}));
        let approval = p.receive(req.clone()).unwrap();
        let id = approval.events[0].request_id.as_ref().unwrap();
        let budget = tool_timeout("pandacode_colab_manage", &req["params"]["arguments"]);
        tokio::time::advance(budget).await;
        let late = p.approval_step(id, true);
        assert!(late.calls.is_empty());
        assert_eq!(late.write.len(), 1);
        assert!(p.approval_step(id, true).write.is_empty());

        let approval = p.receive(req).unwrap();
        let mut resolved = Step::default();
        p.resolved_request(&json!("rpc"), &mut resolved);
        assert_eq!(resolved.events.len(), 1);
        assert!(p.approval_deadline().is_none());
        assert!(p.approval_step(approval.events[0].request_id.as_ref().unwrap(), true).calls.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn codex_colab_execution_inherits_ingress_deadline_after_approval() {
        use crate::cloud::colab_tools::{CALL_DEADLINE, DEADLINE_ERROR};
        let (mut p, req) = colab_protocol("ask", "pandacode_colab_manage", json!({"action":"create"}));
        let ingress = Instant::now();
        let budget = tool_timeout("pandacode_colab_manage", &req["params"]["arguments"]);
        let approval = p.receive(req).unwrap();
        tokio::time::advance(budget - Duration::from_secs(1)).await;
        let mut step = p.approval_step(approval.events[0].request_id.as_ref().unwrap(), true);
        let host = p.host.as_mut().unwrap();
        let (started, entered) = tokio::sync::oneshot::channel();
        let started = Mutex::new(Some(started));
        host.host.handler = Arc::new(move |_, _| {
            let started = started.lock().unwrap().take().unwrap();
            Box::pin(async move {
                let _ = started.send(CALL_DEADLINE.with(|deadline| *deadline));
                std::future::pending().await
            })
        });
        let mut jobs = tokio::task::JoinSet::new();
        host.launch(step.calls.pop().unwrap(), &mut jobs);
        assert_eq!(entered.await.unwrap(), ingress + budget);
        tokio::time::advance(Duration::from_secs(1)).await;
        let (_, result) = jobs.join_next().await.unwrap().unwrap();
        assert_eq!(result["result"]["contentItems"][0]["text"], DEADLINE_ERROR);
    }

    #[cfg(unix)]
    #[tokio::test(start_paused = true)]
    async fn codex_colab_queue_expires_while_all_job_slots_are_occupied() {
        let (mut p, req) = colab_protocol("full", "pandacode_colab_status", json!({}));
        let ingress = Instant::now();
        let step = p.receive(req.clone()).unwrap();
        let mut cat = Command::new("/bin/cat").stdin(Stdio::piped()).stdout(Stdio::null()).kill_on_drop(true).spawn().unwrap();
        let mut stdin = cat.stdin.take().unwrap();
        let sink: Sink = Arc::new(|_| {});
        let (mut jobs, mut queued) = (tokio::task::JoinSet::new(), VecDeque::new());
        for _ in 0..MAX_CALLS {
            jobs.spawn(std::future::pending());
        }
        apply_step(&mut p, step, &sink, &mut stdin, &mut jobs, &mut queued).await.unwrap();
        assert_eq!(queued.len(), 1);
        assert_eq!(p.approval_deadline(), Some(ingress + HOST_TOOL_TIMEOUT));
        tokio::time::advance(HOST_TOOL_TIMEOUT).await;
        let step = p.expire_approvals(Instant::now());
        apply_step(&mut p, step, &sink, &mut stdin, &mut jobs, &mut queued).await.unwrap();
        assert!(queued.is_empty());
        assert_eq!(jobs.len(), MAX_CALLS);
        assert!(p.approval_deadline().is_none());
        assert!(!p.host.as_mut().unwrap().finish(&json!("rpc")));
        assert_eq!(p.receive(req).unwrap().calls.len(), 1);
    }

    #[test]
    fn an_expired_machine_approval_is_declined_and_a_late_approve_runs_nothing() {
        let mut p = protocol("ask", true);
        let mut machine = host(false);
        machine.tools[0]["name"] = json!("pandacode_machine_launch");
        machine.approval_tools.insert("pandacode_machine_launch".into());
        p.host = Some(HostTools::new(machine).unwrap());
        let mut req = request();
        req["params"]["tool"] = json!("pandacode_machine_launch");
        let step = p.receive(req).unwrap();
        let id = step.events.iter().find(|e| e.kind == "approval").unwrap().request_id.clone().unwrap();
        let deadline = p.approval_deadline().unwrap();
        let left = deadline - tokio::time::Instant::now();
        assert!(left <= crate::remote::orchestrate::APPROVAL_WAIT && left > crate::remote::orchestrate::APPROVAL_WAIT - Duration::from_secs(5));
        assert!(p.expire_approvals(tokio::time::Instant::now()).write.is_empty(), "not yet");
        // The wait ran out.
        p.host.as_mut().unwrap().expires.insert(id.clone(), tokio::time::Instant::now());
        super::super::set_decline_reason(&p.config.session_id, &id, "Declined: team workers cannot run it.");
        // An Approve that arrives after the wait (before the timer fires) is declined too.
        let late = p.approval_step(&id, true);
        assert!(late.calls.is_empty());
        assert_eq!(late.write[0]["result"]["success"], false);
        assert_eq!(late.events[0].kind, "approval_cancelled");
        assert!(p.approval_step(&id, true).calls.is_empty() && p.pending.is_empty());
        assert!(super::super::take_decline_reason(&p.config.session_id, &id).is_none(), "an expired approval leaves no reason behind");
        assert_eq!(p.approval_deadline(), None);
        // Other tools keep waiting for the user.
        let mut p = protocol("ask", true);
        p.receive(request()).unwrap();
        assert_eq!(p.approval_deadline(), None);
    }
    #[test]
    fn rejected_and_cancelled_approvals_never_dispatch() {
        let mut p = protocol("ask", true);
        let step = p.receive(request()).unwrap();
        let id = step.events[0].request_id.as_ref().unwrap();
        let denied = p.approval_step(id, false);
        assert!(denied.calls.is_empty());
        assert_eq!(denied.write[0]["id"], "rpc");
        assert_eq!(denied.write[0]["result"]["success"], false);
        let mut p = protocol("ask", true);
        p.receive(request()).unwrap();
        let cancel = p.cancel_requests();
        assert_eq!(cancel.write.len(), 1);
        assert_eq!(cancel.events[0].kind, "approval_cancelled");
        assert!(p.pending.is_empty());
    }
    #[test]
    fn the_runs_own_cleanup_never_reports_an_unanswered_decision() {
        // A Muse approval with no matching choice: nothing can take a decision on it.
        let mut cfg = super::super::tests::config("muse");
        cfg.mode = "ask".into();
        let mut p = Protocol::new(cfg);
        p.pending.insert("held".into(), json!({"method":"approval/request","params":{"availableChoices":[]}}));
        assert_eq!(p.approval_step("held", true).events[0].kind, super::super::UNANSWERED_APPROVAL, "a live decision reports it");
        let cleanup = p.cancel_requests();
        assert!(cleanup.events.iter().all(|e| e.kind != super::super::UNANSWERED_APPROVAL), "{:?}", cleanup.events);
        assert!(cleanup.events.iter().any(|e| e.kind == "approval_cancelled"));
    }
    #[test]
    fn a_stale_decline_reason_from_another_run_never_relabels_a_decline() {
        let mut p = protocol("ask", true);
        let step = p.receive(request()).unwrap();
        let id = step.events[0].request_id.clone().unwrap();
        // A reason left by another task's run under the same harness ID.
        super::super::set_decline_reason("another-session", &id, "Declined: team workers cannot run it.");
        let declined = p.approval_step(&id, false);
        let text = serde_json::to_string(&declined.write[0]).unwrap();
        assert!(text.contains(super::super::USER_DECLINE) && !text.contains("team workers"), "{text}");
        // A run's end drops its session's reasons.
        super::super::forget_decline_reasons("another-session");
        assert!(super::super::take_decline_reason("another-session", &id).is_none());
    }
    #[test]
    fn a_decision_nothing_can_take_is_reported() {
        // Still waiting, but Muse offers no matching choice: reported.
        let mut cfg = super::super::tests::config("muse");
        cfg.mode = "ask".into();
        let mut p = Protocol::new(cfg);
        p.pending.insert("held".into(), json!({"method":"approval/request","params":{"availableChoices":[]}}));
        let step = p.approval_step("held", true);
        assert!(step.write.is_empty() && step.calls.is_empty());
        assert_eq!(step.events[0].kind, super::super::UNANSWERED_APPROVAL);
        assert_eq!(step.events[0].request_id.as_deref(), Some("held"));
        // A request that no longer exists is a no-op.
        assert!(p.approval_step("gone", true).events.is_empty());
    }
    #[test]
    fn a_decision_on_a_request_the_harness_already_settled_is_a_no_op() {
        // The harness cancelled (or the wait expired) before the decision arrived.
        let mut p = protocol("ask", true);
        let step = p.receive(request()).unwrap();
        let id = step.events[0].request_id.clone().unwrap();
        p.pending.remove(&id);
        let late = p.approval_step(&id, true);
        assert!(late.events.iter().all(|e| e.kind != super::super::UNANSWERED_APPROVAL), "{:?}", late.events);
        assert!(late.calls.is_empty());
    }
    #[test]
    fn a_team_workers_always_ask_tool_is_refused_at_the_host_before_any_prompt() {
        let session = format!("host-worker-{}", uuid::Uuid::new_v4());
        let call = json!({"id":"rpc","method":"item/tool/call","params":{"threadId":"thread","turnId":"turn","namespace":null,"tool":"pandacode_cloud_cli","arguments":{},"callId":"call"}});
        let protocol = |session: &str| {
            let mut p = protocol("full", true);
            p.config.session_id = session.into();
            let mut tools = host(true);
            tools.tools.push(json!({"type":"function","name":"pandacode_cloud_cli","description":"cloud","inputSchema":{"type":"object"}}));
            tools.approval_tools.insert("pandacode_cloud_cli".into());
            p.host = Some(HostTools::new(tools).unwrap());
            p
        };
        // Not a worker: the always-ask tool still prompts in full access.
        let step = protocol(&session).receive(call.clone()).unwrap();
        assert_eq!(step.events[0].kind, "approval");
        super::super::mark_worker_run(&session, "run", true);
        let step = protocol(&session).receive(call).unwrap();
        super::super::clear_worker_run(&session, "run");
        assert!(step.events.is_empty() && step.calls.is_empty(), "{:?}", step.events);
        let text = serde_json::to_string(&step.write[0]).unwrap();
        assert!(text.contains("team workers cannot run pandacode_cloud_cli") && text.contains("ask your lead"), "{text}");
    }
    #[test]
    fn a_team_worker_decline_carries_its_reason_and_a_user_decline_is_unchanged() {
        let mut p = protocol("ask", true);
        let step = p.receive(request()).unwrap();
        let id = step.events[0].request_id.clone().unwrap();
        let user = p.approval_step(&id, false);
        let text = serde_json::to_string(&user.write[0]).unwrap();
        assert!(text.contains(super::super::USER_DECLINE), "{text}");
        let mut p = protocol("ask", true);
        let step = p.receive(request()).unwrap();
        let id = step.events[0].request_id.clone().unwrap();
        let reason = "Declined: team workers cannot run pandacode_cloud_cli; ask your lead to run it or decide, then continue with the rest of your work.";
        super::super::set_decline_reason(&p.config.session_id, &id, reason);
        let worker = p.approval_step(&id, false);
        let text = serde_json::to_string(&worker.write[0]).unwrap();
        assert!(text.contains(reason) && !text.contains(super::super::USER_DECLINE), "{text}");
        assert_eq!(worker.write[0]["result"]["success"], false);
        assert!(super::super::take_decline_reason(&p.config.session_id, &id).is_none(), "claimed once");
    }
    #[test]
    fn question_reply_preserves_rpc_and_invalid_reply_keeps_pending_for_retry() {
        let mut p = protocol("ask", false);
        let step = p.receive(question()).unwrap();
        let id = step.events[0].request_id.as_ref().unwrap();
        let invalid = p.user_input(id, json!({"answers":{"unknown":["x"]}}));
        assert!(invalid.is_err());
        assert!(p.inputs.contains_key(id));
        assert!(p.user_input("expired", json!({"answers":{}})).is_err());
        let answer = p.user_input(id, json!({"answers":{"q":["A"]}})).unwrap();
        assert_eq!(
            answer.write[0],
            json!({"id":7,"result":{"answers":{"q":{"answers":["A"]}}}})
        );
        assert_eq!(answer.events[0].kind, "input_cancelled");
        assert!(p.inputs.is_empty());
    }
    #[test]
    fn resolved_questions_and_stop_remove_pending_without_secret_answers() {
        let mut p = protocol("ask", false);
        p.receive(question()).unwrap();
        let step=p.receive(json!({"method":"serverRequest/resolved","params":{"threadId":"thread","requestId":7}})).unwrap();
        assert_eq!(step.events[0].kind, "input_cancelled");
        assert!(p.inputs.is_empty());
        p.receive(question()).unwrap();
        let step = p.cancel_requests();
        assert_eq!(step.write[0], json!({"id":7,"result":{"answers":{}}}));
        assert_eq!(step.events[0].data, None);
        assert!(p.inputs.is_empty());
    }
    #[test]
    fn resolved_approved_host_calls_cannot_execute_from_the_queue() {
        let mut p = protocol("ask", true);
        let step = p.receive(request()).unwrap();
        let approved = p.approval_step(step.events[0].request_id.as_ref().unwrap(), true);
        assert_eq!(approved.calls.len(), 1);
        p.resolved_request(&json!("rpc"), &mut Step::default());
        assert!(!p.host.as_ref().unwrap().active.contains_key("s:rpc"));
        assert!(
            !p.host.as_mut().unwrap().finish(&json!("rpc")),
            "late completion must not produce another response"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn host_response_write_is_bounded_when_provider_stops_reading() {
        let _lock = concurrent_process_tests::process_test_lock().lock().await;
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", "sleep 10"])
            .stdin(Stdio::piped())
            .process_group(0)
            .kill_on_drop(true);
        let mut child = command.spawn().unwrap();
        let group = ProcessGroup::register(child.id());
        let mut stdin = child.stdin.take().unwrap();
        let result = tokio::time::timeout(
            Duration::from_secs(1),
            write_response(
                &mut stdin,
                &json!({"id":"rpc","result":"x".repeat(128*1024)}),
            ),
        )
        .await;
        drop(group);
        let _ = child.wait().await;
        assert!(
            result.is_ok(),
            "host response write delayed cancellation beyond its budget"
        );
        assert!(result.unwrap().is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn suspended_host_callback_does_not_block_text_or_stop() {
        let _lock = concurrent_process_tests::process_test_lock().lock().await;
        let script = r#"
IFS= read -r init
printf '%s\n' '{"id":1,"result":{}}'
IFS= read -r initialized
IFS= read -r start
printf '%s\n' '{"id":2,"result":{"thread":{"id":"thread"}}}'
IFS= read -r turn
printf '%s\n' '{"id":3,"result":{"turn":{"id":"turn"}}}' '{"id":"rpc","method":"item/tool/call","params":{"threadId":"thread","turnId":"turn","namespace":null,"tool":"pandacode_test","arguments":{},"callId":"call"}}' '{"method":"item/agentMessage/delta","params":{"threadId":"thread","turnId":"turn","itemId":"message","delta":"Still streaming"}}'
while IFS= read -r reply; do
case "$reply" in *turn/interrupt*) exit 0;; esac
done
"#;
        let (sender, input) = tokio::sync::mpsc::unbounded_channel();
        let (events_send, mut events) = tokio::sync::mpsc::unbounded_channel();
        let sink: Sink = Arc::new(move |event| {
            let _ = events_send.send(event);
        });
        let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let started = Arc::new(tokio::sync::Notify::new());
        let mut host = host(false);
        let drop_signal = dropped.clone();
        let start_signal = started.clone();
        struct Guard(Arc<std::sync::atomic::AtomicBool>);
        impl Drop for Guard {
            fn drop(&mut self) {
                self.0.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        }
        host.handler = Arc::new(move |_, _| {
            let guard = Guard(drop_signal.clone());
            let started = start_signal.clone();
            Box::pin(async move {
                let _guard = guard;
                started.notify_one();
                std::future::pending::<Result<Value, String>>().await
            })
        });
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        let task = tokio::spawn(run_process_with_tools(
            super::super::tests::config("codex"),
            sink,
            input,
            command,
            vec![],
            Some(host),
        ));
        tokio::time::timeout(Duration::from_secs(3), started.notified())
            .await
            .unwrap();
        let text = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let event = events.recv().await.unwrap();
                if event.kind == "text" {
                    break event.text;
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(text, "Still streaming");
        sender.send(RunInput::Stop).unwrap();
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(dropped.load(std::sync::atomic::Ordering::SeqCst));
    }
}

#[cfg(all(test, unix))]
mod acknowledgement_tests {
    use super::*;
    #[tokio::test]
    async fn invalid_input_acknowledges_error_then_valid_retry_completes_the_turn() {
        let _lock = concurrent_process_tests::process_test_lock().lock().await;
        let script = r#"
IFS= read -r init
printf '%s\n' '{"id":1,"result":{}}'
IFS= read -r initialized
IFS= read -r start
printf '%s\n' '{"id":2,"result":{"thread":{"id":"thread"}}}'
IFS= read -r turn
printf '%s\n' '{"id":3,"result":{"turn":{"id":"turn"}}}' '{"id":7,"method":"item/tool/requestUserInput","params":{"threadId":"thread","turnId":"turn","itemId":"question","questions":[{"id":"q","header":"Choice","question":"Which?","isOther":false,"isSecret":false,"options":[{"label":"A","description":"First"}]}]}}'
IFS= read -r answer
printf '%s\n' '{"method":"turn/completed","params":{"threadId":"thread","turn":{"id":"turn","status":"completed"}}}'
"#;
        let (sender, input) = tokio::sync::mpsc::unbounded_channel();
        let (event_tx, mut events) = tokio::sync::mpsc::unbounded_channel();
        let sink: Sink = Arc::new(move |event| {
            let _ = event_tx.send(event);
        });
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        let task = tokio::spawn(run_process(
            super::super::tests::config("codex"),
            sink,
            input,
            command,
            vec![],
        ));
        let request = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let event = events.recv().await.unwrap();
                if event.kind == "input_request" {
                    break event.request_id.unwrap();
                }
            }
        })
        .await
        .unwrap();
        for (response, valid) in [
            (json!({"answers":{"q":["wrong"]}}), false),
            (json!({"answers":{"q":["A"]}}), true),
        ] {
            let (tx, rx) = tokio::sync::oneshot::channel();
            sender
                .send(RunInput::UserInput {
                    request_id: request.clone(),
                    response,
                    reply: Some(tx),
                })
                .unwrap();
            let result = tokio::time::timeout(Duration::from_secs(2), rx)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(result.is_ok(), valid);
        }
        tokio::time::timeout(Duration::from_secs(3), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }
}
