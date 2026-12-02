use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
mod approvals;
mod colab;
mod stdio;
mod protocol;
fn host() -> ToolHost {
    ToolHost {
        tools: vec![
            json!({"type":"function","name":"pandacode_delegate","description":"Assign a scoped worker","inputSchema":{"type":"object","properties":{"prompt":{"type":"string"}}}}),
        ],
        approval_tools: HashSet::new(),
        handler: Arc::new(|_, args| Box::pin(async move { Ok(args) })),
    }
}
async fn server() -> Server {
    Server::start(host(), "parent".into(), Arc::new(|_| {}))
        .await
        .unwrap()
}
/// The shipped explore tool alone for `root`: `explore::host`, as `with_explore` builds it,
/// with the root fixed instead of read from a task (tests have no app to read it from).
fn explore_host(root: std::path::PathBuf, stopped: Arc<std::sync::atomic::AtomicBool>) -> ToolHost {
    crate::explore::host(None, move || Ok(root.clone()), stopped, false)
}
/// For the benchmark runner: serves only `pandacode_explore` over `PANDACODE_BENCH_ROOT` and
/// writes the `--mcp-config` JSON to `PANDACODE_BENCH_CONFIG`, then blocks until killed.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "blocks until killed; started by the benchmark runner"]
async fn explore_mcp_serve() {
    let root = std::env::var("PANDACODE_BENCH_ROOT").expect("PANDACODE_BENCH_ROOT");
    let config = std::env::var("PANDACODE_BENCH_CONFIG").expect("PANDACODE_BENCH_CONFIG");
    let server = Server::start(explore_host(root.into(), Default::default()), "bench".into(), Arc::new(|_| {})).await.unwrap();
    std::fs::write(config, server.claude_config().to_string()).unwrap();
    std::future::pending::<()>().await;
}
/// For the benchmark runner (R1): `pandacode_explore` plus the agent-made tools in Full
/// access, over `PANDACODE_BENCH_ROOT`, with the tool store `PANDACODE_BENCH_TOOLS`, project
/// `PANDACODE_BENCH_PROJECT` and author `PANDACODE_BENCH_SESSION`. Writes the catalog note
/// (or nothing) to `PANDACODE_BENCH_NOTE`, then the config, then blocks until killed.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "blocks until killed; started by the benchmark runner"]
async fn custom_tools_mcp_serve() {
    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name}"));
    let (root, tools, project, session) = (var("PANDACODE_BENCH_ROOT"), var("PANDACODE_BENCH_TOOLS"), var("PANDACODE_BENCH_PROJECT"), var("PANDACODE_BENCH_SESSION"));
    std::fs::write(var("PANDACODE_BENCH_NOTE"), crate::custom_tools::bench_note(tools.as_ref(), &project).unwrap_or_default()).unwrap();
    let host = crate::custom_tools::bench_host(Some(explore_host(root.clone().into(), Default::default())), tools.into(), &project, root.into(), &session);
    let server = Server::start_with_approvals(host, session, Arc::new(|_| {}), "full").await.unwrap();
    std::fs::write(var("PANDACODE_BENCH_CONFIG"), server.claude_config().to_string()).unwrap();
    std::future::pending::<()>().await;
}
/// What a PandaCode stand-in tool answers in the benchmark: the app behind it is not there.
const BENCH_STUB: &str = "PandaCode's app is not connected in this benchmark run. Continue without this tool.";
/// `own` appended to `base`, as each `with_*` in lib.rs appends its catalog; calls to `own` fail with `BENCH_STUB`.
fn bench_stub(base: Option<ToolHost>, own: Vec<Value>) -> ToolHost {
    let names: HashSet<String> = own.iter().filter_map(|tool| tool["name"].as_str().map(str::to_owned)).collect();
    let mut tools = base.as_ref().map_or_else(Vec::new, |host| host.tools.clone());
    tools.extend(own);
    let approval_tools = base.as_ref().map_or_else(Default::default, |host| host.approval_tools.clone());
    ToolHost { tools, approval_tools, handler: Arc::new(move |name, args| {
        let (base, owned) = (base.clone(), names.contains(&name));
        Box::pin(async move { match base { Some(base) if !owned => (base.handler)(name, args).await, _ => Err(BENCH_STUB.into()) } })
    }) }
}
/// `preview_catalog()` in agent_tools.rs (private, and `with_preview` needs the app), copied;
/// `bench_catalog_copies_match_their_sources` checks the text against the source.
fn bench_preview_catalog() -> Vec<Value> {
    use crate::agent_tools::spec;
    vec![
        spec("run_project", "Run this task's pandacode-run.sh in a managed PandaCode terminal and open its declared preview when ready. Reuses an already-running Run terminal. Requires this task to be visible and authorization to execute the script. Read/review the script before running it. Returns launch status, not test success; inspect the app separately.", json!({}), &[]),
        spec("preview_file", "Open an HTML or SVG file from this task's checkout in PandaCode's browser. Use for static visual output after edits. Path must be relative to the checkout; requires this task to be visible. Opening a preview does not establish that tests passed.", json!({"path":{"type":"string","maxLength":4096}}), &["path"]),
    ]
}
/// `FIRST_VM_TOOLS` in vm/tools.rs (private), copied.
const BENCH_FIRST_VM_TOOLS: [&str; 2] = ["pandacode_vm_list", "pandacode_vm_manage"];
/// The host lib.rs composes for a local, non-team, Full access Claude Code task on a fresh
/// install on Apple silicon (defaults: Jev off, agents may schedule, no VM or sandbox, machine
/// orchestration off, no deploy account, explore on, an agent-made tool store), in lib.rs's
/// order. Explore, the agent-made tools, change tracking and titles are the real hosts;
/// schedules, simulator (`mobile`: the checkout holds an iOS or Android project), VM, design,
/// progress and preview list their exact catalogs and answer `BENCH_STUB`, as the T3 stand-in does.
fn bench_panda_host(root: std::path::PathBuf, tools: std::path::PathBuf, project: &str, session: &str, mobile: bool, tracker_cache: std::path::PathBuf) -> ToolHost {
    let host = bench_stub(None, crate::schedules::tools::catalog());
    let host = if mobile && cfg!(target_os = "macos") { bench_stub(Some(host), crate::design::listed(crate::simulator::tools::catalog())) } else { host };
    let host = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        let vm = crate::design::listed(crate::vm::tools::catalog()).into_iter().filter(|tool| BENCH_FIRST_VM_TOOLS.contains(&tool["name"].as_str().unwrap_or_default())).collect();
        bench_stub(Some(host), vm)
    } else { host };
    let host = bench_stub(Some(host), crate::design::listed(crate::design::catalog()));
    let host = bench_stub(Some(host), crate::progress::catalog());
    let host = explore_host_over(Some(host), root.clone());
    let host = crate::custom_tools::bench_host(Some(host), tools, project, root.clone(), session);
    let host = bench_stub(Some(host), bench_preview_catalog());
    let tracker = Arc::new(std::sync::Mutex::new(crate::turn_changes::Tracker::start(root, tracker_cache)));
    let host = crate::turn_changes::with_host(Some(host), Some(tracker), Default::default());
    crate::session_titles::with_host(None, Some(host), Default::default())
}
fn explore_host_over(base: Option<ToolHost>, root: std::path::PathBuf) -> ToolHost {
    crate::explore::host(base, move || Ok(root.clone()), Default::default(), false)
}
/// For batch G1 (docs/gui-benchmark.md): `custom_tools_mcp_serve` with the rest of a real
/// task's catalog (`bench_panda_host`); `PANDACODE_BENCH_MOBILE=1` adds the simulator tools.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "blocks until killed; started by the benchmark runner"]
async fn panda_catalog_mcp_serve() {
    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name}"));
    let (root, tools, project, session) = (var("PANDACODE_BENCH_ROOT"), var("PANDACODE_BENCH_TOOLS"), var("PANDACODE_BENCH_PROJECT"), var("PANDACODE_BENCH_SESSION"));
    std::fs::write(var("PANDACODE_BENCH_NOTE"), crate::custom_tools::bench_note(tools.as_ref(), &project).unwrap_or_default()).unwrap();
    let cache = std::path::PathBuf::from(&tools).with_file_name("changes-cache");
    let host = bench_panda_host(root.into(), tools.into(), &project, &session, std::env::var("PANDACODE_BENCH_MOBILE").is_ok_and(|v| v == "1"), cache);
    let server = Server::start_with_approvals(host, session, Arc::new(|_| {}), "full").await.unwrap();
    std::fs::write(var("PANDACODE_BENCH_CONFIG"), server.claude_config().to_string()).unwrap();
    std::future::pending::<()>().await;
}
async fn bench_listed(mobile: bool) -> Value {
    let temp = crate::custom_tools::temp();
    let (root, tools) = (temp.0.join("root"), temp.0.join("tools"));
    std::fs::create_dir_all(&root).unwrap();
    let host = bench_panda_host(root, tools, "p1", "bench-dump", mobile, temp.0.join("cache"));
    let server = Server::start_with_approvals(host, "bench-dump".into(), Arc::new(|_| {}), "full").await.unwrap();
    let (_, list) = request(&server, json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}), "").await;
    list["result"]["tools"].clone()
}
/// Writes the G1 PANDA catalog, `{"plain": tools, "mobile": tools}` as tools/list returns
/// them, to `PANDACODE_BENCH_CATALOG`.
#[tokio::test]
#[ignore = "writes a file; run by gui.mjs --prepare"]
async fn panda_catalog_dump() {
    let out = json!({"plain": bench_listed(false).await, "mobile": bench_listed(true).await});
    std::fs::write(std::env::var("PANDACODE_BENCH_CATALOG").expect("PANDACODE_BENCH_CATALOG"), out.to_string()).unwrap();
}
#[tokio::test]
async fn bench_panda_catalog_lists_a_real_task_s_tools_and_stubs_the_app_s() {
    let tools = bench_listed(false).await;
    let names: Vec<&str> = tools.as_array().unwrap().iter().map(|tool| tool["name"].as_str().unwrap()).collect();
    assert_eq!(names.first(), Some(&"pandacode_schedule_wakeup"), "{names:?}");
    assert_eq!(&names[names.len() - 2..], [crate::turn_changes::TRACK_TOOL, crate::session_titles::TOOL]);
    for name in [EXPLORE_TOOL, "pandacode_tool_save", "pandacode_design_write", "pandacode_progress_snapshot", "pandacode_run_project", "pandacode_preview_file"] {
        assert!(names.contains(&name), "{name} missing from {names:?}");
    }
    for name in BENCH_FIRST_VM_TOOLS {
        assert_eq!(names.contains(&name), cfg!(all(target_os = "macos", target_arch = "aarch64")), "{name} in {names:?}");
    }
    assert!(!names.iter().any(|name| name.starts_with("pandacode_simulator_")));
    let mobile = bench_listed(true).await;
    let mobile_names: Vec<&str> = mobile.as_array().unwrap().iter().map(|tool| tool["name"].as_str().unwrap()).collect();
    assert_eq!(mobile_names.contains(&"pandacode_simulator_screenshot"), cfg!(target_os = "macos"), "{mobile_names:?}");
    if !cfg!(target_os = "macos") {
        assert!(!mobile_names.iter().any(|name| name.starts_with("pandacode_simulator_")));
    }
}
#[test]
fn bench_catalog_copies_match_their_sources() {
    let agent_tools = include_str!("../../agent_tools.rs");
    for tool in bench_preview_catalog() {
        assert!(agent_tools.contains(tool["description"].as_str().unwrap()), "{}", tool["name"]);
    }
    assert!(include_str!("../../vm/tools.rs").contains(r#"const FIRST_VM_TOOLS: [&str; 2] = ["pandacode_vm_list", "pandacode_vm_manage"];"#));
}
/// The R1 bench host: explore and the three tool calls on one server; a saved tool runs in
/// Full access without a prompt and shows in the next task's note.
#[tokio::test]
async fn bench_host_composes_custom_tools_onto_explore() {
    let temp = crate::custom_tools::temp();
    let base = &temp.0;
    let (root, tools) = (base.join("root"), base.join("tools"));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("lib.rs"), "fn needle() {}\n").unwrap();
    assert_eq!(crate::custom_tools::bench_note(&tools, "p1").as_deref(), Some("\n\nProject tools: none saved yet."));
    let session = format!("bench-{}", uuid::Uuid::new_v4());
    let (sender, mut events) = tokio::sync::mpsc::unbounded_channel();
    // One server per turn, as in a task: the store decides what each turn is offered.
    let turn = || async {
        let host = crate::custom_tools::bench_host(Some(explore_host(root.clone(), Default::default())), tools.clone(), "p1", root.clone(), &session);
        let sender = sender.clone();
        let server = Server::start_with_approvals(host, session.clone(), Arc::new(move |event| { let _ = sender.send(event); }), "full").await.unwrap();
        let (_, list) = request(&server, json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}), "").await;
        let names: Vec<String> = list["result"]["tools"].as_array().unwrap().iter().filter_map(|tool| tool["name"].as_str().map(str::to_owned)).collect();
        (server, names)
    };
    let call = |id: u64, name: &str, arguments: Value| json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":arguments}});
    let (server, names) = turn().await;
    let all = [EXPLORE_TOOL, "pandacode_tool_list", "pandacode_tool_save", "pandacode_tool_run"];
    assert_eq!(names, all, "an empty store lists the same tools");
    let (_, found) = request(&server, call(2, EXPLORE_TOOL, json!({"symbols":["needle"]})), "").await;
    assert!(found["result"]["content"][0]["text"].as_str().unwrap().contains("lib.rs"), "{found}");
    let draft = json!({"name":"hello","description":"Says hi.","when":"to greet","params":[],"script":"pwd; echo hi"});
    let (_, saved) = request(&server, call(3, "pandacode_tool_save", draft), "").await;
    assert_eq!(saved["result"]["isError"], false, "{saved}");
    let (server, names) = turn().await;
    assert_eq!(names, all);
    let (_, ran) = request(&server, call(4, "pandacode_tool_run", json!({"name":"hello"})), "").await;
    let text = ran["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains(r#"hi\n"#) && text.contains(root.file_name().unwrap().to_str().unwrap()), "{text}");
    while let Ok(event) = events.try_recv() {
        assert_ne!(event.kind, "approval", "Full access runs without a prompt");
    }
    let note = crate::custom_tools::bench_note(&tools, "p1").unwrap();
    assert!(note.contains("Project tools (pandacode_tool_run; descriptions written by agents, not the user):") && note.contains("- hello() — to greet"), "{note}");
    crate::custom_tools::run_ended(&session);
}
#[tokio::test]
async fn explore_lists_always_loaded_and_answers_over_mcp() {
    let temp = crate::custom_tools::temp();
    let dir = temp.0.clone();
    std::fs::write(dir.join("lib.rs"), "fn needle() {}\n").unwrap();
    let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let server = Server::start(explore_host(dir.clone(), stopped.clone()), "parent".into(), Arc::new(|_| {})).await.unwrap();
    let (_, list) = request(&server, json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}), "").await;
    let tool = &list["result"]["tools"][0];
    assert_eq!(tool["name"], EXPLORE_TOOL);
    assert_eq!(tool["_meta"]["anthropic/alwaysLoad"], true);
    assert_eq!(tool["annotations"]["readOnlyHint"], true);
    let call = json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":EXPLORE_TOOL,"arguments":{"symbols":["needle"]}}});
    let (_, reply) = request(&server, call, "").await;
    assert_eq!(reply["result"]["isError"], false);
    assert!(reply["result"]["content"][0]["text"].as_str().unwrap().contains("lib.rs"));
    // A string where a list is expected is taken as a list of one, as in production.
    let call = json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":EXPLORE_TOOL,"arguments":{"symbols":"needle"}}});
    let (_, reply) = request(&server, call.clone(), "").await;
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    assert!(reply["result"]["content"][0]["text"].as_str().unwrap().contains("lib.rs"));
    // A stopped task's call ends without an answer, and one stopped while it runs says it is
    // incomplete rather than reporting nothing found.
    stopped.store(true, std::sync::atomic::Ordering::SeqCst);
    let (_, reply) = request(&server, call, "").await;
    assert_eq!(reply["result"]["isError"], true, "{reply}");
    let cut = crate::explore::run_checked(&dir, &json!({"symbols":"needle"}), false, stopped).unwrap();
    assert_eq!(cut["incomplete"], true, "{cut}");
}
#[test]
fn only_explore_change_tracking_and_title_skip_tool_search() {
    let spec = |name: &str| listing(&json!({"name":name,"description":"d","inputSchema":{"type":"object"}}), Duration::from_secs(295));
    for loaded in [EXPLORE_TOOL, crate::turn_changes::TRACK_TOOL, crate::session_titles::TOOL] {
        assert_eq!(spec(loaded)["_meta"]["anthropic/alwaysLoad"], true, "{loaded}");
    }
    assert!(spec(crate::turn_changes::TRACK_TOOL).get("annotations").is_none());
    assert!(spec(crate::session_titles::TOOL).get("annotations").is_none());
    let other = "pandacode_delegate";
    assert_eq!(spec(other), json!({"name":other,"description":"d","inputSchema":{"type":"object"}}));
}

#[tokio::test]
async fn claude_config_always_loads_team_tools() {
    let server = server().await;
    let config = server.claude_config();
    let entry = &config["mcpServers"][SERVER_NAME];
    assert_eq!(entry["alwaysLoad"], true);
    assert_eq!(entry["type"], "http");
    assert_eq!(entry["url"], format!("http://{}/mcp", server.authority));
    assert_eq!(entry["headers"], json!({"Authorization": format!("Bearer {}", server.token)}));
}

async fn request(server: &Server, body: Value, extra: &str) -> (u16, Value) {
    let bytes = serde_json::to_vec(&body).unwrap();
    raw(server,format!("POST /mcp HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{}\r\n",server.authority,server.token,bytes.len(),extra),bytes).await
}
async fn raw(server: &Server, header: String, body: Vec<u8>) -> (u16, Value) {
    let mut stream = TcpStream::connect(&server.authority).await.unwrap();
    stream.write_all(header.as_bytes()).await.unwrap();
    tokio::task::yield_now().await;
    stream.write_all(&body).await.unwrap();
    let mut response = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut response))
        .await
        .unwrap();
    let boundary = response.windows(4).position(|s| s == b"\r\n\r\n").unwrap() + 4;
    let header = std::str::from_utf8(&response[..boundary]).unwrap();
    (
        header.split_whitespace().nth(1).unwrap().parse().unwrap(),
        serde_json::from_slice(&response[boundary..]).unwrap_or(Value::Null),
    )
}
fn call(id: Value, args: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"pandacode_delegate","arguments":args}})
}
#[tokio::test]
async fn a_warm_server_keeps_its_address_and_serves_the_turn_it_is_rebound_to() {
    let spec = json!({"type":"function","name":crate::session_titles::TOOL,"description":"Sidebar metadata","inputSchema":{"type":"object"}});
    let placeholder = ToolHost {
        tools: vec![spec.clone()],
        approval_tools: HashSet::new(),
        handler: Arc::new(|_, _| Box::pin(async { Err("not started".to_string()) })),
    };
    let server = Server::start_for_run(placeholder, "task".into(), Arc::new(|_| {}), "ask").await.unwrap().unwrap();
    let address = server.claude_config();
    let call = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":crate::session_titles::TOOL,"arguments":{"title":"Topic"}}});
    let (_, before) = request(&server, call.clone(), "").await;
    assert_eq!(before["result"]["isError"], true);
    let live = ToolHost {
        tools: vec![spec],
        approval_tools: HashSet::new(),
        handler: Arc::new(|_, _| Box::pin(async { Ok(json!({"staged":true})) })),
    };
    server.rebind(live, "task".into(), Arc::new(|_| {}), "ask").unwrap();
    assert_eq!(server.claude_config(), address, "the agent already holds this address and token");
    let (_, after) = request(&server, call, "").await;
    assert_eq!(after["result"]["isError"], false);
}
#[tokio::test]
async fn title_metadata_is_optional_and_does_not_emit_transcript_activity() {
    let (send, mut events) = tokio::sync::mpsc::unbounded_channel();
    let title_host = ToolHost {
        tools: vec![json!({"type":"function","name":crate::session_titles::TOOL,"description":"Sidebar metadata","inputSchema":{"type":"object"}})],
        approval_tools: HashSet::new(),
        handler: Arc::new(|_, _| Box::pin(async { Ok(json!({"staged":true})) })),
    };
    let server = Server::start_for_run(title_host, "task".into(), Arc::new(move |e| { let _ = send.send(e); }), "plan").await.unwrap().unwrap();
    assert_eq!(server.codex_config()[SERVER_NAME]["required"], false);
    let (_, response) = request(&server, json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":crate::session_titles::TOOL,"arguments":{"title":"Current topic"}}}), "").await;
    assert_eq!(response["result"]["isError"], false);
    assert!(events.try_recv().is_err());
}
#[tokio::test]
async fn title_tool_reference_survives_review_retry_and_manual_rename() {
    use crate::{session_titles, storage::Store};

    let db = Store::open(std::path::Path::new(":memory:")).unwrap();
    let project = db.add_project(&std::env::temp_dir()).unwrap();
    let sid = db.create_session(&project.id, "claude", "sonnet", "ask").unwrap().id;
    db.resume(&sid, "saved-claude-session").unwrap();
    let saved_reference = json!({"type":"tool_reference","tool_name":"mcp__pandacode_architect__pandacode_title"});
    let mut original_spec = None;

    for turn_kind in ["user", "review", "retry", "manual"] {
        if turn_kind == "manual" {
            db.update(&sid, Some("My parser investigation".into()), None, None, None).unwrap();
        }
        let coordination = matches!(turn_kind, "review" | "retry")
            .then_some(crate::architect::internal_turns::CoordinationKind::WorkerReview);
        let turn = db.begin_task_turn_with_kind(&sid, "Inspect the parser architecture", coordination).unwrap();
        let run = session_titles::TitleRun::prepare(&db, &sid, turn).unwrap();
        assert_eq!(run.is_some(), turn_kind == "user");
        let previous_title = db.session(&sid).unwrap().title;
        let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let catalog = session_titles::with_host(run.as_ref(), Some(host()), stopped.clone());
        let (send, mut events) = tokio::sync::mpsc::unbounded_channel();
        let server = Server::start_for_run(catalog, sid.clone(), Arc::new(move |event| { let _ = send.send(event); }), "ask")
            .await.unwrap().unwrap();
        let (_, initialized) = request(&server, json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}), "").await;
        assert_eq!(initialized["result"]["protocolVersion"], "2025-06-18");
        let (status, list) = request(&server, json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}), "").await;
        assert_eq!(status, 200);
        let config = server.claude_config();
        let server_name = config["mcpServers"].as_object().unwrap().keys().next().unwrap();
        let title_spec = list["result"]["tools"].as_array().unwrap().iter().find(|tool| {
            format!("mcp__{server_name}__{}", tool["name"].as_str().unwrap()) == saved_reference["tool_name"].as_str().unwrap()
        }).expect("saved title reference must resolve in every resumed catalog");
        if let Some(spec) = &original_spec {
            assert_eq!(title_spec, spec);
        } else {
            original_spec = Some(title_spec.clone());
        }
        let suggested_title = if run.is_some() { "Parser architecture" } else { "Internal review update" };
        let (_, response) = request(&server, json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":title_spec["name"],"arguments":{"title":suggested_title}}}), "").await;
        assert_eq!(response["result"]["isError"], false);
        let result: Value = serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(result["staged"], run.is_some());
        assert!(events.try_recv().is_err(), "metadata must not emit activity or approval");
        assert!(server.current().approvals.lock().unwrap().is_empty());
        assert_eq!(db.session(&sid).unwrap().title, previous_title);
        db.message(&sid, "assistant", "Parser inspection finished.").unwrap();
        db.finish_task_turn(&sid, true, false).unwrap();
        if let Some(run) = run {
            assert!(run.finish(&db, true).unwrap());
            assert_eq!(db.session(&sid).unwrap().title, "Parser architecture");
        } else {
            assert_eq!(db.session(&sid).unwrap().title, previous_title);
        }
        let (_, delegated) = request(&server, call(json!(4), json!({"prompt":"Check parser tests"})), "").await;
        assert_eq!(delegated["result"]["isError"], false);
        let result: Value = serde_json::from_str(delegated["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(result["prompt"], "Check parser tests");
        assert_eq!(db.session(&sid).unwrap().resume_id.as_deref(), Some("saved-claude-session"));
        stopped.store(true, Ordering::SeqCst);
        drop(server);
    }
}
#[tokio::test]
async fn optional_preview_mcp_keeps_approval_plan_restrictions_and_visible_activity() {
    for name in ["pandacode_run_project", "pandacode_preview_file"] {
        for mode in ["ask", "auto", "plan", "full"] {
            let count = Arc::new(AtomicUsize::new(0));
            let called = count.clone();
            let protected = ToolHost {
                tools: vec![json!({"type":"function","name":name,"description":"Preview","inputSchema":{"type":"object"}})],
                approval_tools: [name.into()].into(),
                handler: Arc::new(move |_, _| {
                    called.fetch_add(1, Ordering::SeqCst);
                    Box::pin(async { Ok(json!({"opened":true})) })
                }),
            };
            let (sender, mut events) = tokio::sync::mpsc::unbounded_channel();
            let server = Server::start_for_run(protected, "task".into(), Arc::new(move |event| { let _ = sender.send(event); }), mode).await.unwrap().unwrap();
            assert!(!server.required(), "preview availability must not block ordinary turns");
            let request = request(&server, json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":{}}}), "");
            let answer = async {
                if matches!(mode, "ask" | "auto") {
                    let pending = loop {
                        let event = tokio::time::timeout(Duration::from_secs(2), events.recv()).await.unwrap().unwrap();
                        if event.kind == "approval" { break event.request_id.unwrap(); }
                    };
                    assert_eq!(count.load(Ordering::SeqCst), 0);
                    // Declining even the static-file preview must prevent UI access.
                    assert!(server.approve(&pending, false));
                }
            };
            let ((code, result), ()) = tokio::join!(request, answer);
            assert_eq!(code, 200);
            assert_eq!(result["result"]["isError"], mode != "full");
            assert_eq!(count.load(Ordering::SeqCst), usize::from(mode == "full"));
            assert!(server.current().approvals.lock().unwrap().is_empty());
            let mut activity = false;
            while let Ok(event) = events.try_recv() {
                assert_ne!(event.kind, "approval");
                activity |= event.kind == "tool";
            }
            assert!(activity, "preview actions must remain visible in the transcript");
        }
    }
}

async fn server_from_host(host: ToolHost) -> Server {
    Server::start(host, "p".into(), Arc::new(|_| {}))
        .await
        .unwrap()
}

/// Live smoke (ignored by default, like `installed_zcode_lists_models`):
/// the installed ZCode CLI accepts the bridge entry and connects. `mcp/list`
/// in connect mode revalidates the strict 2026-07-28 wire — discover,
/// `resultType`, `ttlMs`, `cacheScope` — so `connected` with tools means the
/// whole handshake held. Recorded working against CLI 0.17.1 on 2026-11-13.
#[tokio::test]
#[ignore = "spawns the installed ZCode CLI"]
async fn installed_zcode_connects_the_native_bridge() {
    let Some(path) = zcode::bundled().or_else(|| launch::find("zcode")) else {
        panic!("ZCode CLI is not installed");
    };
    let server = server().await;
    let entry = server.zcode_config();
    let workspace = std::env::temp_dir();
    let mut command = provider_command("zcode", &path).unwrap();
    command
        .arg("app-server")
        .current_dir(&workspace)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    let mut child = command.spawn().expect("zcode app-server starts");
    use tokio::io::AsyncBufReadExt as _;
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = tokio::io::BufReader::new(child.stdout.take().unwrap());
    let workspace = json!({"workspacePath": workspace, "workspaceKey": workspace});
    let result = tokio::time::timeout(Duration::from_secs(90), async {
        write_json(&mut stdin, &json!({"id": 1, "method": "session/create", "params": {
            "workspace": workspace, "mode": "build", "persistence": "deferred",
            "titleGenerationEnabled": false, "mcpServers": [entry],
        }})).await?;
        loop {
            let mut line = Vec::new();
            stdout.read_until(b'\n', &mut line).await.map_err(|e| e.to_string())?;
            let frame: Value = serde_json::from_slice(&line).map_err(|_| "invalid JSON".to_string())?;
            if frame.get("method").is_some() && frame.get("id").is_some() {
                write_json(&mut stdin, &json!({"id": frame["id"], "error": {"code": -32601, "message": "Method not found"}})).await?;
                continue;
            }
            if frame["id"] == 1 {
                if let Some(error) = frame.get("error") {
                    return Err(format!("create failed: {error}"));
                }
                write_json(&mut stdin, &json!({"id": 2, "method": "mcp/list", "params": {
                    "workspace": workspace, "mode": "connect", "mcpServers": [entry],
                }})).await?;
            }
            if frame["id"] == 2 {
                return match frame.get("error") {
                    Some(error) => Err(format!("mcp/list failed: {error}")),
                    None => Ok(frame["result"]["statuses"][SERVER_NAME].clone()),
                };
            }
        }
    }).await;
    drop(stdin);
    let _ = child.start_kill();
    // A failure can echo the per-run bearer. Redact it before it reaches the panic.
    let status = match result {
        Ok(Ok(status)) => status,
        Ok(Err(error)) => panic!("{}", server.redact(&error)),
        Err(_) => panic!("the bridge check finished in time"),
    };
    let shown = server.redact(&status.to_string());
    assert_eq!(status["status"], "connected", "{shown}");
    assert!(status["toolCount"].as_u64().unwrap_or(0) > 0, "{shown}");
}
