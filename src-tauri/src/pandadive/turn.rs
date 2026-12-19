//! The model picker's PandaDive: the Local harness lists `pandadive` and `pandadive-fast` while
//! Bambooed is connected, and a turn on one runs [`super::run_tool`] on the user's message
//! through the turn's own tool host, so it takes the same route and checks as the agent tool.
use crate::providers::{AgentEvent, ModelInfo, RunConfig, RunInput, Sink, ToolActivity, ToolHost};
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedReceiver;

pub(crate) const MODEL: &str = "pandadive";
pub(crate) const FAST_MODEL: &str = "pandadive-fast";
/// One message keeps a run going for at most this many tool calls (each ~25 steps).
const MAX_CALLS: usize = 8;
const NEEDS: &str = "PandaDive needs computer use on (Settings → Tools → Computer use, with screenshots), Bambooed connected, and you at this Mac.";
const NO_APP: &str = "Mention the app to drive with @ (for example @Safari), then the goal.";
const PLAN: &str = "PandaDive acts on apps, so it does not run in Plan mode. Switch the mode, then send again.";

pub(crate) fn is_model(model: &str) -> bool {
    matches!(model, MODEL | FAST_MODEL)
}

/// The Local harness's PandaDive entries: only on macOS while Bambooed is connected.
pub(crate) fn models() -> Vec<ModelInfo> {
    if !cfg!(target_os = "macos") || !crate::bambooed::connected() {
        return Vec::new();
    }
    let model = |id: &str, name: &str, description: &str| ModelInfo {
        local: None,
        id: id.into(),
        name: name.into(),
        description: description.into(),
        reasoning_efforts: Vec::new(),
        default_reasoning_effort: None,
        context_window: None,
        max_output_tokens: None,
        speed_tiers: Vec::new(),
        image_input: false,
        disabled_reason: None,
    };
    vec![
        model(MODEL, "PandaDive (Bambooed)", "Drives an @app by sight on your monthly PandaDive steps"),
        model(FAST_MODEL, "PandaDive Super Fast (Bambooed)", "Faster PandaDive on its own monthly allowance"),
    ]
}

/// The longest running app named `@Name` in `prompt` (case-insensitive, a whole name), and the
/// goal without the mention.
pub(crate) fn target(prompt: &str, running: &str) -> Option<(String, String)> {
    let mut names: Vec<&str> = running.lines().filter_map(|line| line.rsplit_once(" (").map(|(name, _)| name)).map(str::trim).filter(|n| !n.is_empty()).collect();
    names.sort_by_key(|n| std::cmp::Reverse(n.chars().count()));
    names.into_iter().find_map(|name| {
        let wanted = name.to_lowercase();
        // Byte offsets come from the prompt itself, so case folding that changes lengths never
        // splits a character.
        let (start, end) = prompt.match_indices('@').find_map(|(at, _)| {
            let after = &prompt[at + 1..];
            let end = after.char_indices().nth(name.chars().count()).map_or(after.len(), |(i, _)| i);
            let whole = !after[end..].starts_with(|c: char| c.is_alphanumeric());
            (after[..end].to_lowercase() == wanted && whole).then_some((at, at + 1 + end))
        })?;
        let goal = format!("{}{}", &prompt[..start], &prompt[end..]).split_whitespace().collect::<Vec<_>>().join(" ");
        (!goal.is_empty()).then(|| (name.to_owned(), goal))
    })
}

fn event(config: &RunConfig, kind: &str, text: &str, tool: Option<ToolActivity>) -> AgentEvent {
    AgentEvent { session_id: config.session_id.clone(), kind: kind.into(), text: text.into(), request_id: None, data: None, tool }
}

/// Waits for the user's Stop, refusing what a PandaDive turn cannot take.
async fn stop(input: &mut UnboundedReceiver<RunInput>) {
    while let Some(next) = input.recv().await {
        match next {
            RunInput::Stop => return,
            RunInput::Steer { reply, .. } => drop(reply.send(Err("Wait until PandaDive finishes to send another message.".into()))),
            RunInput::Goal { reply, .. } => drop(reply.send(Err("PandaDive does not support harness goals.".into()))),
            RunInput::CodexRequest { reply, .. } => drop(reply.send(Err("This is a PandaDive session.".into()))),
            RunInput::UserInput { reply: Some(reply), .. } => drop(reply.send(Err("PandaDive asks nothing.".into()))),
            _ => {}
        }
    }
    std::future::pending::<()>().await;
}

pub(crate) async fn turn(config: RunConfig, sink: Sink, mut input: UnboundedReceiver<RunInput>, host: Option<ToolHost>) -> Result<(), String> {
    if config.mode == "plan" {
        return Err(PLAN.into());
    }
    let host = host.filter(|host| host.tools.iter().any(|tool| tool["name"] == super::TOOL)).ok_or(NEEDS)?;
    let turn_id = uuid::Uuid::new_v4().to_string();
    let mut start = event(&config, "turn_start", "", None);
    start.data = Some(json!({"turnId": turn_id}));
    sink(start);
    // The tool row in flight, so a stop can close it.
    let running: std::sync::Mutex<Option<ToolActivity>> = std::sync::Mutex::new(None);
    let work = dive(&config, &sink, &host, &turn_id, &running);
    let result = tokio::select! {
        result = work => result?,
        () = stop(&mut input) => {
            crate::providers::stop_taken();
            if let Some(mut tool) = running.lock().unwrap_or_else(|p| p.into_inner()).take() {
                tool.status = "failed".into();
                tool.output = "Stopped".into();
                sink(event(&config, "tool", super::TOOL, Some(tool)));
            }
            sink(event(&config, "status", "Stopped PandaDive", None));
            return Ok(());
        }
    };
    sink(event(&config, "text", &reply_text(&result), None));
    let mut done = event(&config, "turn_complete", "", None);
    done.data = Some(json!({"turnId": turn_id}));
    sink(done);
    Ok(())
}

/// Finds the @app, then calls the tool through the turn's host while it pauses ("continue").
async fn dive(config: &RunConfig, sink: &Sink, host: &ToolHost, turn_id: &str, running: &std::sync::Mutex<Option<ToolActivity>>) -> Result<Value, String> {
    let apps = (host.handler)("pandacode_computer_app".into(), json!({"action": "list"})).await?;
    // A Local turn's prompt carries the sidebar title block; it is not part of the goal.
    let prompt = config.prompt.split("\n\n<PandaCode task metadata>").next().unwrap_or_default();
    let (app, goal) = target(prompt, apps.as_str().unwrap_or_default()).ok_or(NO_APP)?;
    let mut args = json!({"app": app, "goal": goal.chars().take(super::MAX_GOAL as usize).collect::<String>()});
    if config.model == FAST_MODEL {
        args["mode"] = json!("fast");
    }
    let report = {
        let (sink, config) = (sink.clone(), config.clone());
        Arc::new(move |line: &str| sink(event(&config, "status", line, None))) as Arc<dyn Fn(&str) + Send + Sync>
    };
    let mut result = Value::Null;
    for call in 0..MAX_CALLS {
        let mut tool = ToolActivity { id: format!("pandadive-{turn_id}-{call}"), name: super::TOOL.into(), status: "running".into(), input: args.to_string(), output: String::new(), write_paths: None };
        sink(event(config, "tool", super::TOOL, Some(tool.clone())));
        *running.lock().unwrap_or_else(|p| p.into_inner()) = Some(tool.clone());
        let outcome = super::PROGRESS.scope(report.clone(), (host.handler)(super::TOOL.into(), args.clone())).await;
        running.lock().unwrap_or_else(|p| p.into_inner()).take();
        (tool.status, tool.output) = match &outcome {
            Ok(value) => ("completed".into(), value.to_string()),
            Err(error) => ("failed".into(), error.clone()),
        };
        sink(event(config, "tool", super::TOOL, Some(tool)));
        result = outcome?;
        if result["status"] != "continue" {
            break;
        }
    }
    Ok(result)
}

/// The turn's answer from the last call's result.
pub(crate) fn reply_text(result: &Value) -> String {
    let text = result["text"].as_str().unwrap_or_default();
    let head = match result["status"].as_str() {
        Some("answer") => text.to_owned(),
        Some("done") if text.is_empty() => "Done.".to_owned(),
        Some("done") => text.to_owned(),
        Some("failed") => format!("PandaDive could not finish: {text}"),
        _ => text.to_owned(),
    };
    let steps = result["steps"].as_u64().unwrap_or(0);
    match result["quota"].as_str() {
        Some(quota) => format!("{head}\n\n_{steps} steps. {quota}._"),
        None => format!("{head}\n\n_{steps} steps._"),
    }
}
