use super::*;

#[tokio::test]
async fn initializes_lists_calls_and_emits_bounded_real_results() {
    let observed = Arc::new(Mutex::new(Vec::new()));
    let saved = observed.clone();
    let server = Server::start(
        host(),
        "parent".into(),
        Arc::new(move |e| saved.lock().unwrap().push(e)),
    )
    .await
    .unwrap();
    let (_,init)=request(&server,json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}),"").await;
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    let (_, list) = request(
        &server,
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        "",
    )
    .await;
    assert_eq!(list["result"]["tools"][0]["name"], "pandacode_delegate");
    assert!(list["result"]["tools"][0].get("type").is_none());
    let (_, result) = request(
        &server,
        call(json!("job"), json!({"prompt":"Implement 🐼"})),
        "",
    )
    .await;
    assert_eq!(result["id"], "job");
    assert_eq!(result["result"]["isError"], false);
    assert_eq!(
        serde_json::from_str::<Value>(result["result"]["content"][0]["text"].as_str().unwrap())
            .unwrap()["prompt"],
        "Implement 🐼"
    );
    let events = observed.lock().unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].session_id, "parent");
    assert_eq!(events[1].tool.as_ref().unwrap().status, "completed");
    assert_eq!(
        events[0].tool.as_ref().unwrap().id,
        events[1].tool.as_ref().unwrap().id
    );
    assert!(server.claude_config()["mcpServers"][SERVER_NAME].is_object());
    assert_eq!(server.kimi_config()["type"], "http");
}
#[tokio::test]
async fn rejects_auth_origin_host_smuggling_and_oversized_frames() {
    let server = server().await;
    let other = self::server().await;
    for (header,code) in [
        (format!("POST /mcp HTTP/1.1\r\nHost: {}\r\nContent-Length: 0\r\n\r\n",server.authority),401),
        (format!("POST /mcp HTTP/1.1\r\nHost: evil.example\r\nAuthorization: Bearer {}\r\n\r\n",server.token),403),
        (format!("POST /mcp HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\n\r\n",server.authority,other.token),401),
        (format!("POST /mcp HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: 99999999\r\n\r\n",server.authority,server.token),413),
    ] { assert_eq!(raw(&server,header,vec![]).await.0,code); }
    for (extra, code) in [
        ("Origin: https://evil.example\r\n", 403),
        ("Transfer-Encoding: chunked\r\n", 400),
        ("Content-Length: 1\r\n", 400),
        ("MCP-Protocol-Version: invalid\r\n", 400),
    ] {
        assert_eq!(
            request(&server, call(json!(1), json!({})), extra).await.0,
            code
        );
    }
}
#[tokio::test]
async fn rejects_protected_catalog_and_unknown_calls_and_reports_tool_errors() {
    let mut protected = host();
    protected.approval_tools.insert("pandacode_delegate".into());
    assert!(Server::start(protected, "p".into(), Arc::new(|_| {}))
        .await
        .is_err());
    let mut failing = host();
    failing.handler = Arc::new(|_, _| Box::pin(async { Err("Worker unavailable".into()) }));
    let server = Server::start(failing, "p".into(), Arc::new(|_| {}))
        .await
        .unwrap();
    let (_, failed) = request(&server, call(json!(1), json!({})), "").await;
    assert_eq!(failed["result"]["isError"], true);
    assert_eq!(failed["result"]["content"][0]["text"], "Worker unavailable");
    let mut unknown = call(json!(2), json!({}));
    unknown["params"]["name"] = json!("pandacode_open_browser");
    assert_eq!(
        request(&server, unknown, "").await.1["error"]["code"],
        -32602
    );
    assert_eq!(
        request(&server, call(json!(3), json!([])), "").await.1["error"]["code"],
        -32602
    );
    let mut oversized = host();
    oversized.handler =
        Arc::new(|_, _| Box::pin(async { Ok(json!("x".repeat(RESULT_LIMIT + 1))) }));
    let big = Server::start(oversized, "p".into(), Arc::new(|_| {}))
        .await
        .unwrap();
    assert_eq!(
        request(&big, call(json!(4), json!({})), "").await.1["result"]["isError"],
        true
    );
}
#[tokio::test]
async fn moodboard_visual_is_returned_as_mcp_image_not_base64_text() {
    let mut visual = host();
    visual.handler = Arc::new(|_, _| {
        Box::pin(async {
            Ok(
                json!({"_pandacodeImage":{"mimeType":"image/jpeg","data":"/9j/2Q==","text":"Reference screenshot"}}),
            )
        })
    });
    let server = Server::start(
        visual,
        "p".into(),
        Arc::new(|event| {
            if event.kind == "tool_result" {
                assert!(!event.text.contains("/9j/"));
            }
        }),
    )
    .await
    .unwrap();
    let (_, response) = request(&server, call(json!(1), json!({})), "").await;
    assert_eq!(response["result"]["isError"], false);
    assert_eq!(response["result"]["content"][1]["type"], "image");
    assert_eq!(response["result"]["content"][1]["mimeType"], "image/jpeg");
}
#[tokio::test]
async fn cancellation_and_drop_release_waiting_callbacks_without_blocking_other_requests() {
    let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    struct Guard(Arc<std::sync::atomic::AtomicBool>);
    impl Drop for Guard {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }
    let signal = dropped.clone();
    let mut waiting = host();
    waiting.handler = Arc::new(move |_, _| {
        let guard = Guard(signal.clone());
        Box::pin(async move {
            let _guard = guard;
            std::future::pending().await
        })
    });
    let server = server_from_host(waiting).await;
    let cancelled = async {
        let result = request(&server, call(json!("wait"), json!({})), "").await.1;
        assert_eq!(result["result"]["isError"], true);
        assert!(result["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("canceled"));
    };
    let interrupt = async {
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(
            request(&server, call(json!("wait"), json!({})), "").await.1["error"]["code"],
            -32600
        );
        assert!(request(
            &server,
            json!({"jsonrpc":"2.0","id":"ping","method":"ping"}),
            ""
        )
        .await
        .1["result"]
            .is_object());
        assert_eq!(request(&server,json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":"wait"}}),"").await.0,202);
    };
    tokio::join!(cancelled, interrupt);
    assert!(dropped.load(Ordering::SeqCst));
    dropped.store(false, Ordering::SeqCst);
    let call = request(&server, call(json!("next"), json!({})), "");
    tokio::pin!(call);
    tokio::select! {_=&mut call=>panic!("pending tool finished"),_=tokio::time::sleep(Duration::from_millis(30))=>{}}
    let address = server.authority.clone();
    server.stop();
    // Stopping drops the pending call and closes the port; poll for both, generously.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !dropped.load(Ordering::SeqCst) || TcpStream::connect(&address).await.is_ok() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "stop left the call running ({}) or the port open",
            !dropped.load(Ordering::SeqCst)
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn closed_sees_eof_and_leaves_pipelined_bytes() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
    let (mut stream, _) = listener.accept().await.unwrap();
    client.write_all(b"pipelined").await.unwrap();
    // Bytes pending: not closed, and nothing consumed while it watches.
    assert!(tokio::time::timeout(Duration::from_millis(50), closed(&stream)).await.is_err());
    let mut bytes = [0; 9];
    stream.read_exact(&mut bytes).await.unwrap();
    assert_eq!(&bytes, b"pipelined");
    // Nothing pending: it waits, then a close ends it.
    assert!(tokio::time::timeout(Duration::from_millis(50), closed(&stream)).await.is_err());
    drop(client);
    tokio::time::timeout(Duration::from_secs(5), closed(&stream)).await.expect("the client closed");
}

/// ZCode (2026-07-28 revision) probes HTTP servers with `server/discover`,
/// and its tool results must carry the revision's wire fields.
#[tokio::test]
async fn discover_and_result_fields_satisfy_the_2026_revision() {
    let server = server().await;
    // Discover is the same authenticated loopback POST as every other method.
    let (denied, _) = raw(
        &server,
        format!("POST /mcp HTTP/1.1\r\nHost: {}\r\nContent-Length: 0\r\n\r\n", server.authority),
        vec![],
    )
    .await;
    assert_eq!(denied, 401);
    let (_, discover) = request(&server, json!({"jsonrpc":"2.0","id":1,"method":"server/discover","params":{}}), "").await;
    assert_eq!(discover["result"]["supportedVersions"].as_array().unwrap().as_slice(), [json!("2026-07-28"), json!("2025-06-18"), json!("2025-03-26")].as_slice());
    assert_eq!(discover["result"]["resultType"], "complete");
    assert_eq!(discover["result"]["ttlMs"], 0);
    assert_eq!(discover["result"]["cacheScope"], "private");
    assert_eq!(discover["result"]["capabilities"]["tools"]["listChanged"], false);
    // A client that negotiated 2026-07-28 sends that header. It must not be
    // rejected, and initialize echoes the version instead of downgrading it.
    let (status, initialized) = request(
        &server,
        json!({"jsonrpc":"2.0","id":4,"method":"initialize","params":{"protocolVersion":"2026-07-28"}}),
        "MCP-Protocol-Version: 2026-07-28\r\n",
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(initialized["result"]["protocolVersion"], "2026-07-28");
    let (status, list) = request(
        &server,
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        "MCP-Protocol-Version: 2026-07-28\r\n",
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(list["result"]["resultType"], "complete");
    assert_eq!(list["result"]["ttlMs"], 0);
    assert_eq!(list["result"]["cacheScope"], "private");
    let tools = list["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1, "the bridge lists this run's catalog and nothing else");
    assert_eq!(tools[0]["name"], "pandacode_delegate");
    let fields = tools[0].as_object().unwrap();
    assert_eq!(fields.len(), 3);
    assert!(fields.contains_key("name") && fields.contains_key("description") && fields.contains_key("inputSchema"));
    let (rejected, _) = request(&server, json!({"jsonrpc":"2.0","id":9,"method":"ping"}), "MCP-Protocol-Version: 2099-01-01\r\n").await;
    assert_eq!(rejected, 400);
    let (_, call) = request(
        &server,
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"pandacode_delegate","arguments":{"prompt":"Bridge 🐼"}}}),
        "",
    )
    .await;
    assert_eq!(call["result"]["resultType"], "complete");
    // ttl 0 is immediately stale: a host-tool result is not replayed.
    assert_eq!(call["result"]["ttlMs"], 0);
    assert_eq!(call["result"]["cacheScope"], "private");
    // The entry ZCode rides in session/create. It is the Kimi entry plus
    // session isolation and always-load: same loopback URL, same bearer,
    // no second credential and no command or env.
    let entry = server.zcode_config();
    let kimi = server.kimi_config();
    assert_eq!(entry["name"], SERVER_NAME);
    assert_eq!(entry["type"], "http");
    assert_eq!(entry["url"], kimi["url"]);
    assert_eq!(entry["headers"], kimi["headers"]);
    assert_eq!(entry["isolation"], "session");
    assert_eq!(entry["alwaysLoad"], true);
    let url = entry["url"].as_str().unwrap();
    assert!(url.starts_with("http://127.0.0.1:"), "{url}");
    assert!(url.ends_with("/mcp"));
    assert_eq!(entry["headers"].as_array().unwrap().len(), 1);
    assert_eq!(entry["headers"][0]["name"], "Authorization");
    assert_eq!(entry["headers"][0]["value"], format!("Bearer {}", server.token));
    assert!(entry.get("env").is_none());
    assert!(entry.get("command").is_none());
}

#[tokio::test]
async fn calls_waiting_for_approval_leave_slots_free_and_requests_have_no_cap() {
    let mut protected = host();
    protected.approval_tools.insert("pandacode_delegate".into());
    let (sender, mut events) = tokio::sync::mpsc::unbounded_channel();
    let server = Server::start_with_approvals(protected, "task".into(), Arc::new(move |event| { let _ = sender.send(event); }), "ask").await.unwrap();
    let context = current(&server.context);
    // Past the old cap of 8 pending approvals, and past the 64 running calls too.
    const WAITING: usize = 70;
    let waiting: Vec<_> = (0..WAITING).map(|id| Box::pin(context.respond(serde_json::to_vec(&json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"pandacode_delegate","arguments":{}}})).unwrap()))).collect();
    let mut waiting = futures_util::future::join_all(waiting);
    let mut asked = Vec::new();
    while asked.len() < WAITING {
        tokio::select! {
            _ = &mut waiting => panic!("the calls wait for the user"),
            event = events.recv() => { let event = event.unwrap(); if event.kind == "approval" { asked.push(event.request_id.unwrap()); } }
        }
    }
    assert_eq!(context.calls.available_permits(), host_tools::MAX_CALLS, "a call waiting for the user holds no slot");
    // Past the old cap of 4096 requests, on a server with every approval slot in use.
    for _ in 0..4100 {
        let answer = context.respond(serde_json::to_vec(&json!({"jsonrpc":"2.0","id":100,"method":"ping"})).unwrap()).await;
        assert_eq!(answer.status, 200);
    }
    for pending in &asked {
        assert!(server.approve(pending, false));
    }
    waiting.await;
}

/// Through real sockets: past the old 16-connection cap (which reset the connection) and the
/// old 8 slots, every call runs at once, here released only when all of them are running.
#[tokio::test]
async fn every_concurrent_client_is_served_up_to_64_running_calls() {
    let barrier = Arc::new(tokio::sync::Barrier::new(host_tools::MAX_CALLS));
    let mut slow = host();
    slow.handler = Arc::new(move |_, args| {
        let barrier = barrier.clone();
        Box::pin(async move {
            barrier.wait().await;
            Ok(args)
        })
    });
    let server = server_from_host(slow).await;
    let replies = futures_util::future::join_all((0..host_tools::MAX_CALLS).map(|id| request(&server, call(json!(id), json!({"prompt":"x"})), "")));
    let replies = tokio::time::timeout(Duration::from_secs(20), replies).await.expect("all 64 run at once");
    for (status, body) in replies {
        assert_eq!(status, 200);
        assert_eq!(body["result"]["isError"], false, "{body}");
    }
}

/// A call past every slot says so plainly, whatever the tool is.
#[tokio::test]
async fn a_call_past_every_slot_gets_a_neutral_retry_error() {
    let mut slow = host();
    slow.handler = Arc::new(|_, _| Box::pin(std::future::pending()));
    let server = server_from_host(slow).await;
    let context = current(&server.context);
    let _held = context.calls.acquire_many(host_tools::MAX_CALLS as u32).await.unwrap();
    let answer = context.respond(serde_json::to_vec(&call(json!(1), json!({}))).unwrap()).await;
    let body = String::from_utf8_lossy(&answer.body).into_owned();
    assert!(body.contains("Too many PandaCode tools are running at once") && !body.contains("architect"), "{body}");
}
