//! Colab calls: the ingress deadline, the advertised Python budget and the host limits.
use super::*;

#[tokio::test(start_paused = true)]
async fn colab_approval_and_slot_wait_use_the_ingress_deadline() {
    use crate::cloud::colab_tools::{CALL_DEADLINE, DEADLINE_ERROR};
    let name = "pandacode_colab_run_python";
    let host = ToolHost {
        tools: vec![json!({"type":"function","name":name,"description":"Run","inputSchema":{"type":"object"}})],
        approval_tools: [name.into()].into(),
        handler: Arc::new(|_, _| Box::pin(async {
            Ok(json!(CALL_DEADLINE.with(|deadline| (*deadline - tokio::time::Instant::now()).as_secs())))
        })),
    };
    let (sender, mut events) = tokio::sync::mpsc::unbounded_channel();
    let context = Context::new("localhost".into(), "Bearer test".into(), host, "task".into(),
        Arc::new(move |event| { let _ = sender.send(event); }), "ask");
    let request = |id| serde_json::to_vec(&json!({"jsonrpc":"2.0","id":id,"method":"tools/call",
        "params":{"name":name,"arguments":{"code":"1","timeoutSeconds":if id == 1 {120} else {300}}}})).unwrap();
    let all_slots = context.calls.acquire_many(host_tools::MAX_CALLS as u32).await.unwrap();
    let reply = context.respond(request(1));
    let approve = async {
        while events.recv().await.unwrap().kind != "approval" {}
        tokio::time::advance(Duration::from_secs(40)).await;
        let (_, approval) = context.approvals.lock().unwrap().drain().next().unwrap();
        approval.send(true).unwrap();
        // Give the handler a chance to queue for its permit.
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_millis(100)).await;
        drop(all_slots);
    };
    let (reply, ()) = tokio::join!(reply, approve);
    let reply: Value = serde_json::from_slice(&reply.body).unwrap();
    assert_eq!(reply["result"]["content"][0]["text"], "139");

    let reply = context.respond_at(request(2), tokio::time::Instant::now() - Duration::from_secs(295)).await;
    let reply: Value = serde_json::from_slice(&reply.body).unwrap();
    assert_eq!(reply["result"]["content"][0]["text"], DEADLINE_ERROR);
    assert!(context.approvals.lock().unwrap().is_empty());

    let reply = context.respond(request(3)).await;
    let reply: Value = serde_json::from_slice(&reply.body).unwrap();
    assert_eq!(reply["result"]["content"][0]["text"], DEADLINE_ERROR);
    assert!(context.approvals.lock().unwrap().is_empty(), "an expired approval cannot be answered");
}

#[tokio::test(start_paused = true)]
async fn default_http_colab_python_advertises_a_budget_that_fits_after_setup() {
    use crate::cloud::colab_tools::{self, CALL_DEADLINE};
    let name = "pandacode_colab_run_python";
    let host = ToolHost {
        tools: colab_tools::catalog(),
        approval_tools: Default::default(),
        handler: Arc::new(|_, args| Box::pin(async move {
            let setup = Duration::from_secs(args["setupSeconds"].as_u64().unwrap());
            tokio::time::advance(setup).await;
            let deadline = CALL_DEADLINE.with(|deadline| *deadline) - colab_tools::REPLY_RESERVE;
            let requested = Duration::from_secs(args["timeoutSeconds"].as_u64().unwrap());
            colab_tools::python_execution_deadline(tokio::time::Instant::now(), deadline, requested)?;
            Ok(json!(requested.as_secs()))
        })),
    };
    let context = Context::new("localhost".into(), "Bearer test".into(), host, "task".into(),
        Arc::new(|_| {}), "full");
    let list = context.respond(serde_json::to_vec(&json!({
        "jsonrpc":"2.0","id":1,"method":"tools/list"
    })).unwrap()).await;
    let list: Value = serde_json::from_slice(&list.body).unwrap();
    let python = list["result"]["tools"].as_array().unwrap().iter()
        .find(|tool| tool["name"] == name).unwrap();
    let timeout = &python["inputSchema"]["properties"]["timeoutSeconds"];
    let max = timeout["maximum"].as_u64().unwrap();
    assert_eq!(max, 268);
    assert!(timeout["description"].as_str().unwrap().contains("1–268"));

    for (seconds, setup, fits) in [(max, 10, true), (max + 1, 10, false), (max + 1, 9, true)] {
        let response = context.respond(serde_json::to_vec(&json!({
            "jsonrpc":"2.0","id":2,"method":"tools/call",
            "params":{"name":name,"arguments":{"code":"1","timeoutSeconds":seconds,"setupSeconds":setup}}
        })).unwrap()).await;
        let response: Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(response["result"]["isError"] == true, !fits);
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        if fits {
            assert_eq!(text, seconds.to_string());
        } else {
            assert!(text.contains("no longer fits"));
        }
    }
}

#[test]
fn colab_calls_outlast_the_usual_host_limit() {
    assert_eq!(host_tools::tool_timeout("pandacode_delegate", &json!({})), host_tools::HOST_TOOL_TIMEOUT);
    assert_eq!(host_tools::tool_timeout("pandacode_colab_status", &json!({})), host_tools::HOST_TOOL_TIMEOUT);
    assert_eq!(host_tools::tool_timeout("pandacode_vm_manage", &json!({"action":"create","provider":"local"})), host_tools::HOST_TOOL_TIMEOUT);
    assert_eq!(host_tools::tool_timeout("pandacode_vm_manage", &json!({"action":"stop","name":"colab:ep"})), host_tools::HOST_TOOL_TIMEOUT);
    let vm_colab = host_tools::tool_timeout("pandacode_vm_manage", &json!({"action":"create","provider":"colab"}));
    assert!(vm_colab > Duration::from_secs(110) && vm_colab < Duration::from_secs(360));
    assert!(host_tools::tool_timeout("pandacode_colab_run_python", &json!({"timeoutSeconds":250})) > Duration::from_secs(250));
    assert!(host_tools::tool_timeout("pandacode_colab_manage", &json!({"action":"create"})) > Duration::from_secs(180));
    // Never past Codex's per-run `tool_timeout_sec` (360).
    let longest = host_tools::tool_timeout("pandacode_colab_run_python", &json!({"timeoutSeconds":300,"autoCreate":true}));
    let normal_wait = Duration::from_secs(30);
    assert!(longest + normal_wait > MCP_TOOL_TIMEOUT);
    assert_eq!(longest + slot_wait(longest, normal_wait) + MCP_REPLY_RESERVE, MCP_TOOL_TIMEOUT);
}
