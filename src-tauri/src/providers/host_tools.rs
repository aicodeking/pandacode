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
    deadline: Option<Instant>,
}

/// The mode PandaCode's own tool gates go by: agent-made tool save and run, protected host
/// calls, the Plan tools note and strict explore. It is `config.mode`, except that a Codex turn
/// in `/plan` is Plan: that is a per-task collaboration setting
/// (`codex_settings.collaborationMode.mode`, the composer's Plan switch in `task_controls`)
/// while `mode` stays the access Codex itself is launched with (`codex_permissions`), so a gate
/// reading `mode` alone let a Plan turn with Full access save and run project tools unasked.
/// Every launch-path gate reads this; a `Protocol`'s gates read what the launch recorded on
/// their host (`HostTools::plan_turn`), since Codex's settings leave `config`
/// (`codex_goal_ready`) before the turn's first tool call.
pub(crate) fn effective_mode(config: &RunConfig) -> &str {
    if config.mode != "plan" && codex_collaboration_plan(config) { "plan" } else { config.mode.as_str() }
}

/// Whether a Codex turn's saved settings put it in the plan collaboration mode.
fn codex_collaboration_plan(config: &RunConfig) -> bool {
    config.provider == "codex" && config.codex_settings.as_ref().is_some_and(|settings| settings["collaborationMode"]["mode"] == "plan")
}

pub(super) struct HostTools {
    pub host: ToolHost,
    /// Whether the launch that built this host found the turn in Plan (`effective_mode`). A
    /// Codex `/plan` turn keeps `config.mode`, and its settings leave the config before the
    /// first tool call, so the gate could not tell Plan from Full access without this.
    plan: bool,
    catalog: HashSet<(Option<String>, String)>,
    active: HashMap<String, Value>,
    active_calls: HashMap<String, String>,
    /// Colab deadlines keyed by RPC ID, retained through approval and queueing.
    waiting_colab: HashMap<String, Instant>,
    /// Approval expiry keyed by UI request ID.
    expires: HashMap<String, Instant>,
}
pub(super) const MAX_CALLS: usize = 64;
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
    /// Validates `host` for a turn whose gates read `config.mode` alone; a launch uses `for_run`.
    pub fn new(host: ToolHost) -> Result<Self, String> {
        Self::validated(host, false)
    }
    /// `new` for a launch, remembering whether its turn is Plan (`effective_mode`).
    pub(super) fn for_run(host: ToolHost, config: &RunConfig) -> Result<Self, String> {
        Self::validated(host, effective_mode(config) == "plan")
    }
    /// Whether PandaCode's tool gates treat a turn with this host and `mode` as Plan: the
    /// launch's answer (`effective_mode`), which still holds after Codex's settings have left
    /// the config (`codex_goal_ready`), or `mode` itself.
    pub(super) fn plan_turn(&self, mode: &str) -> bool {
        self.plan || mode == "plan"
    }
    fn validated(host: ToolHost, plan: bool) -> Result<Self, String> {
        bounded_json(&json!(host.tools), 128 * 1024)?;
        let mut catalog = HashSet::new();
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
                    || !catalog.insert((namespace.clone(), name.into()))
                {
                    return Err("Invalid or duplicate host tool specification".into());
                }
            }
        }
        if host
            .approval_tools
            .iter()
            .any(|name| !catalog.iter().any(|(_, registered)| registered == name))
        {
            return Err("Invalid host tool approval catalog".into());
        }
        Ok(Self {
            host,
            plan,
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
        if !self.catalog.contains(&(namespace, name.into())) {
            return Err("Unknown host tool".into());
        }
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
                None => tokio::time::timeout(HOST_TOOL_TIMEOUT, invoke)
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
/// `pandacode_vm_manage` creating a Colab runtime).
pub(crate) const HOST_TOOL_TIMEOUT: Duration = Duration::from_secs(60);
pub(crate) fn tool_timeout(name: &str, args: &Value) -> Duration {
    colab_host_timeout(name, args).unwrap_or(HOST_TOOL_TIMEOUT)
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
    /// Whether PandaCode's own gates treat this turn as Plan: what its launch recorded on its
    /// host (`HostTools::plan_turn`, which still holds once Codex's settings have left the
    /// config), or else the config's effective mode (`effective_mode`). Every gate that Full
    /// access would otherwise answer itself reads this, so a Codex `/plan` turn with Full
    /// access asks exactly where a Plan turn asks.
    pub(super) fn plan_turn(&self) -> bool {
        self.host.as_ref().is_some_and(|host| host.plan_turn(&self.config.mode))
            || effective_mode(&self.config) == "plan"
    }
    pub(super) fn host_tool_request(&mut self, request: Value, step: &mut Step) {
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
        let protected = host.host.approval_tools.contains(&call.tool);
        // A Python run that may create a paid Colab runtime counts as managing one.
        let always_ask = crate::cloud::deploy::always_ask_as(&call.tool, &call.arguments);
        if let Some(reason) = super::worker_tool_refusal(&self.config.session_id, always_ask.unwrap_or(&call.tool)) {
            // A team worker never gets an always-ask tool, however the harness words the prompt.
            host.finish(&call.id);
            step.write.push(reply(call.id, Err(reason)));
        } else if protected && host.plan_turn(&self.config.mode) {
            host.finish(&call.id);
            step.write.push(reply(
                call.id,
                Err("This host action is unavailable in Plan mode".into()),
            ));
        } else if protected && (self.config.mode != "full" || always_ask.is_some()) {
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
            if approved && !host.plan_turn(&self.config.mode) {
                match host.approved(&request) {
                    Ok(call) => step.calls.push(call),
                    Err(error) => {
                        host.finish(&request["id"]);
                        step.write.push(reply(request["id"].clone(), Err(error)));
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
        protocol_for(cfg, protected)
    }
    /// As `launch_tools::start_run_tools` builds a Codex host: gated by the effective mode.
    fn protocol_for(cfg: super::super::RunConfig, protected: bool) -> Protocol {
        let mut p = Protocol::new(cfg);
        p.host = Some(HostTools::for_run(host(protected), &p.config).unwrap());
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
    /// A Codex task in `/plan` (`task_controls`: `TaskPreference::Plan`) with the access `mode`
    /// names; `collaboration` is the saved collaboration mode, `plan` or `default`.
    fn codex_collaboration(access: &str, collaboration: &str) -> super::super::RunConfig {
        let mut cfg = super::super::tests::config("codex");
        cfg.mode = access.into();
        cfg.codex_settings = Some(json!({"collaborationMode":{"mode":collaboration,"settings":{"model":"m","reasoning_effort":null,"developer_instructions":null}}}));
        cfg
    }
    #[test]
    fn effective_mode_is_plan_for_a_codex_plan_collaboration_and_the_mode_otherwise() {
        use super::super::tests::config;
        for access in ["ask", "auto", "full"] {
            let with = |provider: &str, settings: Value| super::super::RunConfig { mode: access.into(), codex_settings: Some(settings), ..config(provider) };
            assert_eq!(effective_mode(&codex_collaboration(access, "plan")), "plan", "{access}");
            assert_eq!(effective_mode(&with("codex", json!({"collaborationMode":{"mode":"default"}}))), access, "{access}");
            assert_eq!(effective_mode(&with("codex", json!({"serviceTier":"fast"}))), access, "{access}");
            assert_eq!(effective_mode(&with("codex", json!({"collaborationMode":{"mode":"PLAN"}}))), access, "the saved mode is validated as plan or default");
            assert_eq!(effective_mode(&with("claude", json!({"collaborationMode":{"mode":"plan"}}))), access, "another harness's settings are not Codex's");
            // Codex applies its settings before the first turn (`codex_goal_ready` takes them),
            // which is why a launch records the effective mode on what outlives it.
            let mut applied = codex_collaboration(access, "plan");
            assert_eq!(applied.codex_settings.take().unwrap()["collaborationMode"]["mode"], "plan");
            assert_eq!(effective_mode(&applied), access);
        }
        let plain = super::super::RunConfig { mode: "plan".into(), ..config("codex") };
        assert_eq!(effective_mode(&plain), "plan");
        assert_eq!(effective_mode(&super::super::RunConfig { codex_settings: None, ..config("codex") }), "ask");
    }
    #[test]
    fn a_codex_plan_collaboration_turn_with_full_access_refuses_protected_host_calls() {
        let mut p = protocol_for(codex_collaboration("full", "plan"), true);
        let step = p.receive(request()).unwrap();
        assert!(step.calls.is_empty(), "Full access must not run a protected host action in Plan");
        assert!(step.events.is_empty(), "nor ask for one");
        assert_eq!(step.write[0]["result"]["success"], false);
        assert!(step.write[0]["result"]["contentItems"][0]["text"].as_str().unwrap().contains("unavailable in Plan mode"));
        // The settings leave the config before any call arrives (`codex_goal_ready`); the gate holds.
        p.config.codex_settings = None;
        let step = p.receive(request()).unwrap();
        assert!(step.calls.is_empty() && step.events.is_empty());
        assert_eq!(step.write[0]["result"]["success"], false);
        // An approval a Full access turn could not have asked for still dispatches nothing.
        p.pending.insert("waiting".into(), json!({"id":"held","method":"item/tool/call","params":{"threadId":"thread","turnId":"turn","namespace":null,"tool":"pandacode_test","arguments":{},"callId":"c"}}));
        let approved = p.approval_step("waiting", true);
        assert!(approved.calls.is_empty() && approved.write[0]["result"]["success"] == false);
        // The same Full access turn outside Plan runs it unasked; Auto asks.
        let mut p = protocol_for(codex_collaboration("full", "default"), true);
        assert_eq!(p.receive(request()).unwrap().calls.len(), 1);
        let mut p = protocol_for(codex_collaboration("auto", "plan"), true);
        let step = p.receive(request()).unwrap();
        assert!(step.calls.is_empty() && step.events.is_empty(), "Plan refuses before Auto could ask");
        let mut p = protocol_for(codex_collaboration("auto", "default"), true);
        assert!(p.receive(request()).unwrap().events.iter().any(|event| event.kind == "approval"));
    }
    /// Codex's own approval requests (a command, a file change, a permission) on a `/plan` turn
    /// with Full access: Full access answers these itself on any other turn, but Plan leaves them
    /// to the user, as it does a protected host call. The launch's answer on the host holds after
    /// the settings have left the config (`codex_goal_ready`); a host without that record reads
    /// the settings instead.
    #[test]
    fn a_codex_plan_turn_with_full_access_leaves_codex_approvals_to_the_user() {
        let frame = |method: &str| {
            json!({"id":77,"method":method,"params":{"threadId":"thread","turnId":"turn","itemId":"tool","command":"git status","permissions":{"network":[]}}})
        };
        let asks = |p: &mut Protocol, method: &str, approved: bool| {
            let step = p.receive(frame(method)).unwrap();
            assert!(step.write.is_empty(), "{method}: Plan must not answer for the user");
            assert_eq!(step.events.len(), 1, "{method}");
            assert_eq!(step.events[0].kind, "approval", "{method}");
            assert_eq!(p.pending.len(), 1, "{method}");
            let decided = p.approval_step(step.events[0].request_id.as_ref().unwrap(), approved);
            let expected = if method == "item/permissions/requestApproval" {
                json!({"permissions":if approved {json!({"network":[]})} else {json!({})},"scope":"turn"})
            } else {
                json!({"decision":if approved {"accept"} else {"decline"}})
            };
            assert_eq!(decided.write, vec![json!({"id":77,"result":expected})], "{method}");
            assert!(p.pending.is_empty(), "{method}");
        };
        // A host validated without the launch's record (`HostTools::new`).
        let unrecorded = |settings: bool| {
            let mut p = Protocol::new(codex_collaboration("full", "plan"));
            if !settings {
                p.config.codex_settings = None;
            }
            p.remote_id = "thread".into();
            p.turn_id = "turn".into();
            p.host = Some(HostTools::new(host(false)).unwrap());
            p
        };
        for method in ["item/commandExecution/requestApproval", "item/fileChange/requestApproval", "item/permissions/requestApproval"] {
            // The settings leave the config before the turn's first tool call: the launch's record holds.
            for approved in [false, true] {
                let mut p = protocol_for(codex_collaboration("full", "plan"), false);
                p.config.codex_settings = None;
                asks(&mut p, method, approved);
            }
            let mut p = unrecorded(true);
            assert!(p.plan_turn(), "{method}: the settings alone say Plan");
            asks(&mut p, method, true);
            // Outside Plan, the same Full access answers itself: recorded at launch, or read from the settings.
            let mut p = protocol_for(codex_collaboration("full", "default"), false);
            assert!(!p.plan_turn());
            let step = p.receive(frame(method)).unwrap();
            assert!(step.events.is_empty() && step.write.len() == 1 && step.write[0]["id"] == 77, "{method}");
            let mut p = unrecorded(false);
            assert!(!p.plan_turn(), "{method}: neither a record nor settings says Plan");
            let step = p.receive(frame(method)).unwrap();
            assert!(step.events.is_empty() && step.write.len() == 1, "{method}");
        }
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
        let mut p = protocol("plan", false);
        assert_eq!(p.receive(request()).unwrap().calls.len(), 1);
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
