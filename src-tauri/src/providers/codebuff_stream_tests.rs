//! Recorded Codebuff bridge frames: the events `codebuff-bridge.mjs` relays from
//! `@codebuff/sdk`'s print-mode stream, one JSON line each.
use super::tests::config;
use super::{AgentEvent, Protocol};
use serde_json::{json, Value};

fn events(frames: &[Value]) -> Vec<AgentEvent> {
    let mut protocol = Protocol::new(config("codebuff"));
    frames
        .iter()
        .flat_map(|frame| protocol.receive(frame.clone()).unwrap().events)
        .collect()
}

fn text(events: &[AgentEvent]) -> String {
    events
        .iter()
        .filter(|event| event.kind == "text")
        .map(|event| event.text.as_str())
        .collect()
}

#[test]
fn the_opening_turn_is_a_run_line_and_plan_mode_takes_the_planning_agent() {
    let protocol = Protocol::new(config("codebuff"));
    assert_eq!(
        protocol.initial(),
        json!({"type":"run","prompt":"Explain this project","agent":"base3"})
    );
    let mut planned = config("codebuff");
    planned.mode = "plan".into();
    planned.model = "base2-max".into();
    let planned = Protocol::new(planned);
    assert_eq!(
        planned.initial(),
        json!({"type":"run","prompt":"Explain this project","agent":"base2-plan"})
    );
    assert_eq!(Protocol::new(config("codebuff")).cancel(), json!({"type":"stop"}));
}

#[test]
fn text_streams_per_agent_and_reasoning_becomes_thinking() {
    let mut protocol = Protocol::new(config("codebuff"));
    let mut steps = Vec::new();
    for frame in [
        json!({"type":"start","messageHistoryLength":0}),
        json!({"type":"reasoning_delta","text":"Thinking about ","runId":"r1","ancestorRunIds":[]}),
        json!({"type":"reasoning_delta","text":"the plan","runId":"r1","ancestorRunIds":[]}),
        json!({"type":"text","text":"Hello "}),
        json!({"type":"text","text":"world"}),
        json!({"type":"text","text":"from the subagent","agentId":"agent-7"}),
        json!({"type":"finish","totalCost":0.03}),
    ] {
        steps.push(protocol.receive(frame).unwrap());
    }
    let events: Vec<AgentEvent> = steps.iter().flat_map(|step| step.events.clone()).collect();
    assert_eq!(text(&events), "Hello worldfrom the subagent");
    assert_eq!(
        events
            .iter()
            .filter(|event| event.kind == "thinking")
            .map(|event| event.text.as_str())
            .collect::<String>(),
        "Thinking about the plan"
    );
    // Main-agent text and a subagent's text keep separate message streams.
    let starts: Vec<_> = events
        .iter()
        .filter(|event| event.kind == "message_start")
        .map(|event| event.data.as_ref().unwrap()["messageId"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(starts.len(), 2);
    assert_ne!(starts[0], starts[1]);
    assert!(steps.last().unwrap().done, "finish ends the turn");
}

#[test]
fn tool_calls_show_bounded_input_and_results_with_write_paths() {
    let mut protocol = Protocol::new(config("codebuff"));
    protocol.receive(json!({"type":"start","messageHistoryLength":0})).unwrap();
    let call = protocol
        .receive(json!({
            "type":"tool_call","toolCallId":"call-1","toolName":"write_file",
            "input":{"path":"src/app.ts","content":"a very long body of text"},"agentId":"agent-1"
        }))
        .unwrap();
    let tool = call.events[0].tool.as_ref().unwrap();
    assert_eq!(tool.name, "write_file");
    assert_eq!(tool.status, "running");
    assert!(tool.input.contains("src/app.ts"));
    assert!(tool.input.len() < 5000, "input is a bounded preview");
    assert_eq!(
        tool.write_paths.as_ref().unwrap(),
        &["src/app.ts".to_owned()],
        "write_file reports its target"
    );
    let result = protocol
        .receive(json!({
            "type":"tool_result","toolCallId":"call-1","toolName":"write_file",
            "output":[{"type":"json","value":{"file":"src/app.ts","message":"wrote it"}}]
        }))
        .unwrap();
    let tool = result.events[0].tool.as_ref().unwrap();
    assert_eq!(tool.status, "completed");
    assert!(tool.output.contains("wrote it"));
    // A terminal command is a command: it has no reported write targets.
    let command = protocol
        .receive(json!({"type":"tool_call","toolCallId":"call-2","toolName":"run_terminal_command","input":{"command":"cargo build"}}))
        .unwrap();
    assert_eq!(command.events[0].tool.as_ref().unwrap().write_paths.as_ref().unwrap(), &[] as &[String]);
    let result = protocol
        .receive(json!({"type":"tool_result","toolCallId":"call-2","toolName":"run_terminal_command","output":[{"type":"json","value":"compiled"}]}))
        .unwrap();
    assert_eq!(result.events[0].tool.as_ref().unwrap().status, "completed");
}

#[test]
fn subagents_report_and_errors_fail_the_run() {
    let mut protocol = Protocol::new(config("codebuff"));
    let started = protocol
        .receive(json!({"type":"subagent_start","agentId":"agent-9","agentType":"reviewer","displayName":"Reviewer","onlyChild":true}))
        .unwrap();
    assert!(started.events.iter().any(|event| event.kind == "status" && event.text.contains("Reviewer")));
    let finished = protocol
        .receive(json!({"type":"subagent_finish","agentId":"agent-9","agentType":"reviewer","displayName":"Reviewer","onlyChild":true}))
        .unwrap();
    assert!(finished.events.iter().any(|event| event.kind == "status"));
    assert!(!finished.done);
    let mut protocol = Protocol::new(config("codebuff"));
    let error = protocol
        .receive(json!({"type":"error","message":"Codebuff is over its usage limit"}))
        .err()
        .unwrap();
    assert_eq!(error, "Codebuff is over its usage limit");
    // Download notices and unknown event types pass without touching the run.
    let mut protocol = Protocol::new(config("codebuff"));
    let quiet = protocol.receive(json!({"type":"download","version":"1.2.3","status":"complete"})).unwrap();
    assert!(quiet.events.is_empty() && !quiet.done);
}

#[tokio::test]
async fn a_held_steer_becomes_the_next_run_line_in_the_same_process() {
    let mut protocol = Protocol::new(config("codebuff"));
    protocol.receive(json!({"type":"start","messageHistoryLength":0})).unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel();
    let step = protocol.steer("steer-1".into(), "also run the tests".into(), tx);
    assert!(step.write.is_empty(), "a mid-turn message waits for the turn to end");
    assert_eq!(
        rx.await.unwrap().unwrap(),
        json!({"steered":true,"id":"steer-1","mode":"next-turn"})
    );
    let finished = protocol.receive(json!({"type":"finish","totalCost":0.05})).unwrap();
    assert!(!finished.done, "the held steer keeps the run open");
    assert_eq!(
        finished.write,
        vec![json!({"type":"run","prompt":"also run the tests","agent":"base3"})]
    );
    let delivered = finished
        .events
        .iter()
        .filter(|event| event.kind == "steer")
        .map(|event| event.data.as_ref().unwrap()["status"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    assert_eq!(delivered, ["delivered"]);
    // With nothing held, finish ends the run.
    let ended = protocol.receive(json!({"type":"finish","totalCost":0.06})).unwrap();
    assert!(ended.done && ended.write.is_empty());
}
