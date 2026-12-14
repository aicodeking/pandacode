//! The native provider consumes the same run inputs and emits the same events as CLI


//! harnesses. The provider wrapper owns the final error and done events.


use super::{
    hosts, installer,
    tools::{self, Tool},
    types::*,
    HostRequest, HostRevision, LocalModelsState, ResponseLines, RunOutcome, StreamTelemetry,
};

use crate::{
    providers::{self, AgentEvent, RunConfig, RunInput, Sink, ToolActivity, ToolHost},
    Result,
};

#[cfg(test)]
use super::lock;

use reqwest::Method;

use serde_json::{json, Value};

use std::{
    collections::BTreeMap,
    path::Path,
    sync::{atomic::Ordering, Arc},
    time::{Duration, Instant},
};

use tokio::{sync::mpsc, time::Instant as DeadlineInstant};

const MAX_ROUNDS: usize = 24;

const MAX_CALLS: usize = 24;

const MAX_TEXT: usize = 512 * 1024;

const MAX_ARGUMENTS: usize = 128 * 1024;

const HOST_CHANGED: &str =
    "Host settings changed or host was disabled — cancelling turn before sending";

const LENGTH_MESSAGE: &str = "The model reached its generation limit. The response was truncated.";

fn refresh_residency(state: Arc<LocalModelsState>, revision: HostRevision) {
    tokio::spawn(async move { hosts::refresh_ollama_loaded(&state, &revision).await });
}

struct RunMonitor<'a> {
    state: &'a Arc<LocalModelsState>,
    session: &'a str,
    outcome: RunOutcome,
    original_host: Option<&'a HostRevision>,
}

impl Drop for RunMonitor<'_> {
    fn drop(&mut self) {
        if let Some(revision) = self.state.finish_telemetry(
            self.session, self.outcome, self.original_host,
        ) {
            refresh_residency(self.state.clone(), revision);
        }
    }
}

/// History contains prior user/assistant role/content rows in chronological order; the
/// current user message is already in RunConfig.prompt. No store lock may span this call.
pub(crate) async fn run(
    config: RunConfig,
    sink: Sink,
    mut input: mpsc::UnboundedReceiver<RunInput>,
    history: Vec<Value>,
    state: Arc<LocalModelsState>,
    host: Option<Arc<ToolHost>>,
) -> Result<()> {
    let (approve, mut approvals) = mpsc::channel(16);
    if state.needs_mlx_inventory_for_key(&config.model) {
        state.ensure_mlx_inventory_initialized().await;
    }
    let (model, revision, active) = start_turn(&config, &state)?;
    let turn = Turn {
        admission: Some(&active),
        config: &config,
        state: &state,
        sink: &sink,
        host: host.as_deref(),
    };
    let turn_deadline = DeadlineInstant::now() + TURN_LIMIT;
    let mut monitor = RunMonitor {
        state: &state,
        session: &config.session_id,
        outcome: RunOutcome::Cancelled,
        original_host: (model.runtime == LocalRuntime::Ollama
            && !hosts::is_explicit_ollama_cloud_model(&model.runtime_model_id)).then_some(&revision),
    };
    tokio::select! {
        biased;
        _ = inputs(&mut input, approve) => {
            providers::stop_taken();
            turn.emit("status", "Stopped local inference", None);
            Ok(())
        }
        _ = state.stopped.cancelled() => Ok(()),
        _ = active.cancel.cancelled() => Err(HOST_CHANGED.into()),
        result = tokio::time::timeout_at(turn_deadline, turn.work(model, &revision, history, &mut approvals, turn_deadline)) => {
            let result = result.map_err(|_| TURN_TIMEOUT_MESSAGE.to_owned()).and_then(|result| result);
            monitor.outcome = if result.is_ok() { RunOutcome::Completed } else { RunOutcome::Failed };
            result
        },
    }
}

async fn inputs(
    receiver: &mut mpsc::UnboundedReceiver<RunInput>,
    approvals: mpsc::Sender<(String, bool)>,
) {
    while let Some(input) = receiver.recv().await {
        match input {
            RunInput::Stop => return,
            RunInput::Approval {
                request_id,
                approved,
            } => {
                let _ = approvals.try_send((request_id, approved));
            }
            RunInput::Steer { reply, .. } => {
                let _ = reply.send(Err(
                    "Wait until this local turn ends to send another message.".into(),
                ));
            }
            RunInput::Goal { reply, .. } => {
                let _ = reply.send(Err("Local models do not support harness goals.".into()));
            }
            RunInput::CodexRequest { reply, .. } => {
                let _ = reply.send(Err("This is a local model session.".into()));
            }
            RunInput::UserInput {
                reply: Some(reply), ..
            } => {
                let _ = reply.send(Err("No local agent question is pending.".into()));
            }
            RunInput::UserInput { reply: None, .. } => {}
        }
    }
}

fn start_turn<'a>(
    run: &RunConfig,
    state: &'a LocalModelsState,
) -> Result<(LocalCatalogModel, HostRevision, HostRequest<'a>)> {
    let (model, revision) = state.inference_model(&run.model)?;
    let active = state.register_host_request(&revision)?;
    Ok((model, revision, active))
}

struct Turn<'a> {
    admission: Option<&'a HostRequest<'a>>,
    config: &'a RunConfig,
    state: &'a Arc<LocalModelsState>,
    sink: &'a Sink,
    host: Option<&'a ToolHost>,
}

impl Turn<'_> {
    async fn admitted<T>(&self, future: impl std::future::Future<Output = Result<T>>) -> Result<T> {
        match self.admission {
            Some(request) => request.admitted(future).await,
            None => future.await,
        }
    }

    fn event(&self, kind: &str, text: &str, data: Option<Value>) -> AgentEvent {
        AgentEvent {
            session_id: self.config.session_id.clone(),
            kind: kind.into(),
            text: text.into(),
            request_id: None,
            data,
            tool: None,
        }
    }

    fn emit(&self, kind: &str, text: &str, data: Option<Value>) {
        (self.sink)(self.event(kind, text, data));
    }

    async fn work(
        &self,
        mut model: LocalCatalogModel,
        revision: &HostRevision,
        history: Vec<Value>,
        approvals: &mut mpsc::Receiver<(String, bool)>,
        turn_deadline: DeadlineInstant,
    ) -> Result<()> {
        if !crate::storage::valid_permission_mode(&self.config.mode) {
            return Err("Unknown permission mode.".into());
        }
        if self.config.goal.is_some() {
            return Err("Local models do not support harness goals.".into());
        }
        if !self.config.images.is_empty() {
            return Err("Remove image attachments before running this local model.".into());
        }
        let root = self
            .config
            .cwd
            .canonicalize()
            .map_err(|_| "The workspace is not available.")?;
        if !root.is_dir() || root.parent().is_none() {
            return Err("Choose a workspace directory below the filesystem root.".into());
        }
        let host = &revision.host;
        let start_epoch = revision.epoch;
        let inventory_revision = self.state.probe_epoch(host).ok_or(HOST_CHANGED)?;
        let managed = host.id == hosts::MLX;
        self.emit("status", "Connecting to local model", None);
        revision.verify(self.state)?;
        let host_key = revision.key(self.state)?;
        let mut endpoint_binding = self.approve_history_endpoint(revision, &history, host_key.as_deref(), approvals).await?;
        let mlx_path = if managed {
            if self.state.mlx_inventory.model_path(&model.runtime_model_id).is_none() {
                self.state.ensure_mlx_inventory_initialized().await;
            }
            Some(self.state.mlx_inventory.model_path(&model.runtime_model_id)
                .ok_or("The MLX installation is no longer available. Refresh Local Models.")?)
        } else {
            None
        };
        let connection_host = if managed {
            super::mlx_runtime::managed_host(host)?
        } else {
            host.clone()
        };
        let managed_port = if managed {
            Some(
                hosts::validate_endpoint_url(&connection_host.url)?
                    .url
                    .port_or_known_default()
                    .ok_or("The MLX endpoint needs a port.")?,
            )
        } else {
            None
        };
        let connection = hosts::Connection::new(&connection_host, host_key).await?;
        let mut scope = connection.scope;
        let wire = if model.runtime == LocalRuntime::Ollama {
            Wire::Ollama
        } else {
            Wire::Openai
        };
        let mut known_ollama_tools = None;
        let mut server_context = None;
        let explicit_cloud =
            wire == Wire::Ollama && hosts::is_explicit_ollama_cloud_model(&model.runtime_model_id);
        if wire == Wire::Ollama {
            revision.verify(self.state)?;
            let show = self.admitted(hosts::ollama_show(&connection, &model.runtime_model_id))
                .await.ok();
            let known = self.state.discovered_model(host, &model.runtime_model_id);
            let locality = ollama_dispatch_locality(
                &model.runtime_model_id, show.as_ref(), known.as_ref(),
            );
            self.ollama_consent(
                revision,
                &model.runtime_model_id,
                &locality,
                &connection,
                approvals,
            )
            .await?;
            let found = if let Some(show) = show.clone() {
                self.remember_discovery(host, inventory_revision, &model.runtime_model_id,
                    move |current| hosts::apply_ollama_show(current, &show)).await?
            } else {
                self.state.discovered_model(host, &model.runtime_model_id)
                    .unwrap_or_else(|| hosts::Discovered::new(model.runtime_model_id.clone()))
            };
            known_ollama_tools = if explicit_cloud && !found.wire_tools_rejected { None } else { found.tool_support() };
            model.context_window = found.context.unwrap_or(model.context_window);
            if explicit_cloud || found.remote || matches!(locality, hosts::OllamaLocality::Cloud(_))
            {
                model.host_scope = EndpointScope::External;
                scope = EndpointScope::External;
            }
            revision.verify(self.state)?;
            server_context = self.ollama_serving_context(
                revision,
                &connection,
                &model.id,
                scope,
                show.as_ref(),
                explicit_cloud,
            )
            .await;
        }
        let available_ram = if wire == Wire::Ollama && scope == EndpointScope::Loopback {
            crate::blocking(|| Ok(super::hardware::available_ram_bytes())).await?
        } else {
            0
        };
        if wire == Wire::Openai && !managed {
            model.context_window = self
                .state
                .discovered_model(host, &model.runtime_model_id)
                .and_then(|found| found.context)
                .unwrap_or_default();
        }
        let (context_budget, reported_context) = effective_context(
            wire,
            model.context_window,
            available_ram,
            scope,
            server_context,
        );
        model.context_window = reported_context.unwrap_or_default();
        let mut meter = Meter::new(
            self.state,
            &self.config.session_id,
            &model,
            managed,
            start_epoch,
        );
        meter.publish(true);
        let approved_mlx = if let Some(path) = mlx_path {
            Some(self.verify_mlx_snapshot(
                &connection.redact(&model.name),
                &model.runtime_model_id,
                &path,
                approvals,
            ).await?)
        } else {
            None
        };
        let served_model = if managed {
            "default_model"
        } else {
            &model.runtime_model_id
        };
        let turn_id = uuid::Uuid::new_v4().to_string();
        self.emit("turn_start", "", Some(json!({"turnId":turn_id})));
        let tool_capability = known_ollama_tools.or(model.supports_tools);
        let tools_supported = tool_capability != Some(false);
        let team = tools_supported
            && self.host.is_some_and(|host| {
                host_specs(host).any(|spec| spec["name"].as_str().is_some_and(team_tool))
            });
        let limits = TurnLimits::new(context_budget, team);
        let mut messages = prompt_messages(self.config, history, limits, self.host);
        let mut definitions = tools::definitions(&self.config.mode);
        if !tools_supported {
            definitions.clear();
            self.emit("status", CHAT_ONLY, None);
        } else {
            // Drop optional schemas before trimming prior messages. The current prompt and
            // system instructions are required on every request.
            let reserved = message_bytes(&[&messages[0], messages.last().unwrap()]);
            add_host_definitions(&mut definitions, self.host, limits, reserved)?;
        }
        let endpoint = if wire == Wire::Ollama {
            "/api/chat"
        } else {
            "/v1/chat/completions"
        };
        for round in 0..MAX_ROUNDS {
            let mut budget = input_budget(limits, &definitions);
            if !trim_messages(&mut messages, budget) {
                return Err(
                    "The prompt and required tool context exceed the input budget for this model."
                        .into(),
                );
            }
            meter.start_round(&messages, &definitions);
            let mlx_lease = if let Some((approved, port)) = approved_mlx.as_ref().zip(managed_port) {
                let lease = self.mlx_round_lease().await;
                revision.verify(self.state)?;
                let path = self.state.mlx_inventory.model_path(&model.runtime_model_id)
                    .ok_or("The MLX installation disappeared while waiting. Refresh Local Models.")?;
                let identity = installer::verify_mlx_installation(&self.state.dir, &model.runtime_model_id, &path).await?;
                if identity.manifest.is_none() && &identity != approved {
                    return Err("The unverified MLX installation changed. Retry the turn to review it again.".into());
                }
                self.state.mlx.start(self.state, &model, identity, host, start_epoch).await?;
                self.state.mlx.verify_listener(&model.id, port).await?;
                Some(lease)
            } else {
                None
            };
            self.emit("status", "Running local inference", None);
            let request = |definitions: &[Value]| {
                let body = chat_request_with_limits(wire, served_model, &messages, definitions, limits, scope)
                    .to_string();
                let deadline = StreamDeadline::new(turn_deadline, body.chars().count());
                let request = connection.request(Method::POST, endpoint)
                    .header(reqwest::header::CONTENT_TYPE, "application/json")
                    .body(body);
                (request, deadline)
            };
            if wire == Wire::Ollama && round > 0 {
                self.ollama_preflight(revision, &model.runtime_model_id, &connection, approvals)
                    .await?;
            }
            if let Some(endpoint) = endpoint_binding.take() {
                self.admitted(async {
                    self.state.record_history_endpoint(&self.config.session_id, &host.id, endpoint)
                }).await?;
            }
            let send = |request| self.admitted(hosts::receive(request));
            let requested_artifact = self.state.discovered_model(host, &model.runtime_model_id);
            let (chat, mut deadline) = request(&definitions);
            let mut response = deadline.wait(send(chat)).await?;
            let status = response.status();
            if !definitions.is_empty()
                && (status == reqwest::StatusCode::BAD_REQUEST
                    || status == reqwest::StatusCode::UNPROCESSABLE_ENTITY)
            {
                let rejected = deadline.wait(self.admitted(rejected_tools(response))).await?;
                if !rejected {
                    return Err(format!("The model endpoint returned HTTP {}.", status.as_u16()));
                }
                definitions.clear();
                meter.start_round(&messages, &definitions);
                self.emit("status", CHAT_ONLY, None);
                self.remember_discovery(host, inventory_revision, &model.runtime_model_id, move |found| {
                    if requested_artifact.as_ref().is_none_or(|artifact| found.same_artifact(artifact)) {
                        found.wire_tools_rejected = true;
                        if wire != Wire::Ollama || found.tools.is_none() {
                            found.tools = Some(false);
                        }
                    }
                }).await?;
                if wire == Wire::Ollama {
                    self.ollama_preflight(revision, &model.runtime_model_id, &connection, approvals)
                        .await?;
                }
                let (chat, retry_deadline) = request(&definitions);
                deadline = retry_deadline;
                response = deadline.wait(send(chat)).await?;
                budget = input_budget(limits, &definitions);
            }
            let response = hosts::require_success(response)?;
            let mut result = self
                .stream(
                    wire,
                    response,
                    &connection,
                    (wire == Wire::Ollama && !explicit_cloud).then_some(revision),
                    &mut meter,
                    &mut deadline,
                )
                .await?;
            drop(mlx_lease);
            if result.length_limited {
                self.emit("status", LENGTH_MESSAGE, None);
            }
            let usage = meter.telemetry.context_used_tokens.min(1_000_000_000);
            self.emit(
                "usage",
                "",
                Some(json!({"usedTokens":usage,"contextWindow":meter.telemetry.context_window})),
            );
            if result.length_limited {
                self.emit(
                    "text",
                    "\n\n[Response truncated at the model’s generation limit.]",
                    None,
                );
                let _admission = self.admission.map(HostRequest::admit).transpose()?;
                self.emit("turn_complete", "", Some(json!({"turnId":turn_id})));
                return Ok(());
            }
            if definitions.is_empty() && (!result.calls.is_empty() || result.wants_tools) {
                return Err("The model sent a tool call while running in chat-only mode.".into());
            }
            if result.calls.is_empty() {
                if result.wants_tools {
                    return Err(
                        "The model requested tools without sending a valid tool call.".into(),
                    );
                }
                self.emit("turn_complete", "", Some(json!({"turnId":turn_id})));
                return Ok(());
            }
            let calls = std::mem::take(&mut result.calls)
                .into_values()
                .collect::<Vec<_>>();
            let assistant_calls = calls
                .iter()
                .map(|call| call.message(wire))
                .collect::<Vec<_>>();
            messages.push(result.continuation(wire, assistant_calls));
            meter.telemetry.status = LocalMonitorStatus::ToolUse;
            meter.publish(true);
            for call in &calls {
                messages.push(match wire {
                    Wire::Ollama => json!({"role":"tool","tool_name":call.name,"content":""}),
                    Wire::Openai => json!({"role":"tool","tool_call_id":call.id,"content":""}),
                });
            }
            if !trim_messages(&mut messages, budget) {
                return Err(
                    "The latest tool call is too large for this model's input budget.".into(),
                );
            }
            let first = messages.len() - calls.len();
            let mut remaining = budget.saturating_sub(message_bytes(&messages));
            for (index, call) in calls.iter().enumerate() {
                let limit = tool_result_limit(remaining, calls.len() - index);
                let output = if definitions
                    .iter()
                    .any(|definition| definition["function"]["name"] == call.name)
                {
                    self.tool(revision, &root, call, approvals, &connection, limit)
                        .await?
                } else {
                    "This tool is not available in this turn.".into()
                };
                let output = bounded_tool_content(&output, limit);
                remaining = remaining.saturating_sub(output.to_string().len().saturating_sub(2));
                messages[first + index]["content"] = output;
            }
        }
        Err("The local model reached the tool-call round limit.".into())
    }
}

fn limit(text: &str, max: usize) -> String {
    text[..text.floor_char_boundary(max.min(text.len()))].into()
}

mod stream;
pub(super) use stream::*;
mod consent;
pub(super) use consent::*;
mod tool_loop;
pub(super) use tool_loop::*;
mod definitions;
use definitions::*;
mod protocol;
pub(super) use protocol::*;
mod context;
#[cfg(test)]
pub(crate) use context::compact_worker_review;
pub(super) use context::*;
mod telemetry;
pub(super) use telemetry::*;
#[cfg(test)]
mod tests;
