use super::*;

#[test]
fn mlx_requires_apple_silicon_only_for_local_execution() {
    let model = curated()
        .iter()
        .find(|m| m.runtime == LocalCatalogRuntime::Mlx)
        .unwrap()
        .model
        .clone();
    let hardware = SystemHardware {
        total_ram_bytes: 32 * GIB,
        available_ram_bytes: 25 * GIB,
        ..Default::default()
    };
    assert_eq!(
        evaluate_compatibility(&model, &hardware, EndpointScope::Loopback).tier,
        CompatibilityTier::Incompatible
    );
    let remote = evaluate_compatibility(&model, &hardware, EndpointScope::Lan);
    assert_eq!(remote.tier, CompatibilityTier::Unknown);
    assert_eq!(remote.label, "Unknown fit");
    assert_eq!(remote.estimated_tok_per_sec, None);
    assert!(!remote.fits_in_gpu);
}

#[test]
fn frontend_enum_and_field_spellings_are_stable() {
    let value = serde_json::to_value(LocalInferenceTelemetry {
        status: LocalMonitorStatus::ToolUse,
        ttft_ms: Some(10),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(value["status"], "tool_use");
    assert_eq!(value["ttftMs"], 10);
    assert!(value.get("tpsHistory").is_some());
    assert_eq!(
        serde_json::to_value(LocalRuntime::Openai).unwrap(),
        "openai"
    );
}

#[test]
fn ollama_frames_capture_tool_arguments_and_completion() {
    use crate::local_models::runner::{Frame, Output, Parser, Wire};
    let mut parser = Parser::new(Wire::Ollama);
    let mut output = Output::default();
    let lines = [
        r#"{"message":{"content":"Looking up the file."},"done":false}"#,
        r#"{"message":{"tool_calls":[{"function":{"name":"read_file","arguments":{"path":"src/main.rs"}}}]},"done":false}"#,
        r#"{"done":true,"prompt_eval_count":20,"eval_count":14}"#,
    ];
    for (index, line) in lines.iter().enumerate() {
        let Some(Frame::Data(value)) = parser.line(line).unwrap() else {
            panic!("invalid frame")
        };
        let delta = output.parse_frame(Wire::Ollama, &value).unwrap();
        assert_eq!(delta.finished, index == 2);
        if index == 0 {
            assert_eq!(delta.text, "Looking up the file.");
        }
    }
    assert_eq!(output.calls[&0].name, "read_file");
    assert_eq!(output.calls[&0].arguments, r#"{"path":"src/main.rs"}"#);
    assert!(parser.line("invalid NDJSON").is_err());
}

#[test]
fn openai_sse_handles_crlf_usage_heartbeats_and_fragmented_tool_calls() {
    use crate::local_models::runner::{Frame, Output, Parser, Wire};
    let mut parser = Parser::new(Wire::Openai);
    let mut output = Output::default();
    let lines = [
        ": keepalive",
        "\r",
        r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_a","function":{"name":"edit_file","arguments":"{\"path\":"}}]}}]}"#,
        "\r",
        r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"a.rs\"}"}}]}}"#,
        r#"data: ],"usage":null}"#,
        "",
        r#"data: {"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
        "",
        r#"data: {"choices":[],"usage":{"prompt_tokens":120,"completion_tokens":15}}"#,
        "",
        "data: [DONE]",
        "",
    ];
    let mut done = false;
    for line in lines {
        match parser.line(line).unwrap() {
            Some(Frame::Data(data)) => {
                output.parse_frame(Wire::Openai, &data).unwrap();
            }
            Some(Frame::Done) => done = true,
            Some(Frame::Prefill(_)) => panic!("generic heartbeat is not MLX progress"),
            None => {}
        }
    }
    assert!(done);
    assert_eq!(output.calls[&0].name, "edit_file");
    assert_eq!(output.calls[&0].arguments, r#"{"path":"a.rs"}"#);
}

#[tokio::test]
async fn openai_runner_stops_a_stalled_sse_stream_without_waiting_for_the_server() {
    use crate::local_models::{hosts, runner};
    use crate::providers::{RunConfig, RunInput, Sink};
    use std::{sync::Arc, time::Duration};
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    let dir = Temp::new();
    let state = Arc::new(crate::local_models::LocalModelsState::new(dir.0.clone()).unwrap());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = hosts::save_host_fixture(
        &state,
        LocalHostInput {
            id: None,
            name: "Streaming test host".into(),
            runtime: LocalRuntime::Openai,
            url: format!("http://{}/v1", listener.local_addr().unwrap()),
            enabled: true,
            api_key: None,
            clear_api_key: None,
            allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
        },
    )
    .unwrap();
    let inventory = hosts::Probe {
        result: LocalHostTestResult {
            ok: true,
            ..Default::default()
        },
        models: vec![hosts::Discovered::new("test-coder".into())],
        ..Default::default()
    };
    state
        .record_probe(&host, state.probe_epoch(&host).unwrap(), inventory)
        .unwrap();
    let (send, input) = tokio::sync::mpsc::unbounded_channel();
    let sink: Sink = Arc::new(move |event| {
        if event.kind == "text" {
            assert_eq!(event.text, "First token.");
            send.send(RunInput::Stop).unwrap();
        }
    });
    let server = async {
        let (socket, _) = listener.accept().await.unwrap();
        let mut reader = BufReader::new(socket);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        assert!(line.starts_with("POST /v1/chat/completions "));
        let mut length = 0;
        loop {
            line.clear();
            assert!(reader.read_line(&mut line).await.unwrap() > 0);
            if line == "\r\n" {
                break;
            }
            if let Some(size) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = size.trim().parse::<usize>().unwrap();
            }
        }
        reader.read_exact(&mut vec![0; length]).await.unwrap();
        let event = "data: {\"choices\":[{\"delta\":{\"content\":\"First token.\"}}]}\n\n";
        reader.get_mut().write_all(format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{event}\r\n",
            event.len()
        ).as_bytes()).await.unwrap();
        // The server never sends a finish event. The response must get dropped by Stop.
        assert_eq!(reader.read(&mut [0; 1]).await.unwrap(), 0);
    };
    let run = runner::run(
        RunConfig {
            session_id: "local-sse-stop-test".into(),
            provider: "local".into(),
            model: model_key(&host.id, "test-coder"),
            mode: "plan".into(),
            cwd: dir.0.clone(),
            prompt: "Say hello.".into(),
            reasoning_effort: None,
            resume_id: None,
            instructions: String::new(),
            skill: None,
            goal: None,
            codex_settings: None,
            images: vec![],
            no_fresh_resume_fallback: false,
            team_environment: Default::default(),
            team_use_global_environment: true,
            install_lock: None,
            auto_retry: false,
        },
        sink,
        input,
        vec![],
        state.clone(),
        None,
    );
    let (result, ()) =
        tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(run, server) })
            .await
            .unwrap();
    result.unwrap();
    let telemetry = state.displayed_telemetry();
    assert!(telemetry.ttft_ms.is_some());
    assert_eq!(telemetry.status, LocalMonitorStatus::Idle);
}

#[cfg(unix)]
#[tokio::test]
async fn file_tools_refuse_hard_links_and_symbolic_ancestors() {
    use crate::local_models::tools::Tool;
    let workspace = Temp::new();
    let outside = Temp::new();
    let secret = outside.0.join("file");
    std::fs::write(&secret, "private").unwrap();
    std::fs::hard_link(&secret, workspace.0.join("linked")).unwrap();
    std::os::unix::fs::symlink(&outside.0, workspace.0.join("dir")).unwrap();
    for tool in [Tool::Read, Tool::Edit, Tool::Write] {
        let args = |path| serde_json::json!({"path":path,"content":"new","oldText":"private","newText":"new"});
        assert!(execute(&workspace.0, tool, &args("linked"))
            .await
            .unwrap_err()
            .contains("hard link"));
        assert!(execute(&workspace.0, tool, &args("dir/file"))
            .await
            .is_err());
    }
    let output = execute(
        &workspace.0,
        Tool::Grep,
        &serde_json::json!({"query":"private"}),
    )
    .await
    .unwrap();
    assert!(output.is_empty());
    assert_eq!(std::fs::read_to_string(secret).unwrap(), "private");
}

#[test]
fn ollama_cloud_and_reported_capabilities_are_cached_as_model_metadata() {
    use crate::local_models::{catalog, hosts, LocalModelsState};
    let dir = Temp::new();
    let state = LocalModelsState::new(dir.0.clone()).unwrap();
    let mut found = hosts::ollama_tag(&serde_json::json!({
        "model":"qwen3-coder:30b","remote_host":"https://ollama.com"
    }))
    .unwrap();
    hosts::apply_ollama_show(
        &mut found,
        &serde_json::json!({
            "capabilities":["completion"],"model_info":{"qwen3.context_length":32768}
        }),
    );
    assert_eq!(found.tools, Some(false));
    let host = state.host(hosts::OLLAMA).unwrap();
    state.remember_discovered(&host, state.probe_epoch(&host).unwrap(), found).unwrap();
    let model = catalog::models(&state, &SystemHardware::default())
        .into_iter()
        .find(|m| m.id == model_key(hosts::OLLAMA, "qwen3-coder:30b"))
        .unwrap();
    assert_eq!(model.host_scope, EndpointScope::External);
    assert_eq!(model.context_window, 32768);
    assert!(model.tags.iter().any(|tag| tag == "ollama-cloud"));
    assert!(!model.tags.iter().any(|tag| tag == "agentic"));
    assert!(model.description.contains("Ollama Cloud"));
}

#[tokio::test]
async fn mlx_readiness_uses_root_health_and_requires_listener_identity() {
    use crate::local_models::{hosts, mlx_runtime};
    use std::{future::ready, time::Duration};
    for suffix in ["", "/v1"] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut host = hosts::builtins()
            .into_iter()
            .find(|host| host.id == hosts::MLX)
            .unwrap();
        host.url = format!(
            "http://localhost:{}{suffix}",
            listener.local_addr().unwrap().port()
        );
        let host = mlx_runtime::managed_host(&host).unwrap();
        assert!(host.url.starts_with("http://127.0.0.1:"));
        let conn = hosts::Connection::new(&host, None).await.unwrap();
        let server = async {
            for (path, status) in [
                ("/health", "503 Service Unavailable"),
                ("/v1/models", "200 OK"),
                ("/health", "200 OK"),
            ] {
                let (mut socket, actual, _) = mock_request(&listener).await;
                assert_eq!(actual, path);
                mock_reply(&mut socket, status, "").await;
            }
        };
        let check = async {
            assert!(!mlx_runtime::verified_ready(&conn, ready(false)).await);
            assert!(!mlx_runtime::verified_ready(&conn, ready(true)).await);
            assert!(conn
                .request(reqwest::Method::GET, "/v1/models")
                .send()
                .await
                .unwrap()
                .status()
                .is_success());
            assert!(mlx_runtime::verified_ready(&conn, ready(true)).await);
        };
        tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(server, check)
        })
        .await
        .unwrap();
    }
}

#[test]
fn mlx_reservations_share_headroom_and_release_on_drop() {
    use crate::local_models::installer::Reservation;
    let reserved = std::sync::Mutex::new(0);
    let mut first = Reservation::new(&reserved);
    let mut second = Reservation::new(&reserved);
    first.add(3 * GIB, || Some(8 * GIB)).unwrap();
    assert!(second.add(4 * GIB, || Some(8 * GIB)).is_err());
    first.written(GIB);
    second.add(3 * GIB, || Some(7 * GIB)).unwrap();
    assert_eq!(*crate::local_models::lock(&reserved), 5 * GIB);
    drop(first);
    drop(second);
    assert_eq!(*crate::local_models::lock(&reserved), 0);
}

#[cfg(unix)]
#[tokio::test]
async fn mlx_resume_rejects_hard_linked_partial_even_before_hashing() {
    let dir = Temp::new();
    let outside = Temp::new();
    let source = outside.0.join("file");
    let part = dir.0.join("model.safetensors.part");
    std::fs::write(&source, "abc").unwrap();
    std::fs::hard_link(&source, &part).unwrap();
    let error = crate::local_models::installer::resumable_offset(&part, 3, None)
        .await
        .unwrap_err();
    assert!(error.contains("hard link"), "{error}");
    assert_eq!(std::fs::read(&source).unwrap(), b"abc");
}

#[tokio::test(start_paused = true)]
async fn stream_keepalives_do_not_extend_progress_or_overall_deadlines() {
    use crate::local_models::runner::{Parser, StreamDeadline, Wire, NO_PROGRESS, TURN_LIMIT};
    use tokio::time::{advance, Duration};
    let mut parser = Parser::new(Wire::Openai);
    let turn = tokio::time::Instant::now() + TURN_LIMIT;
    let mut deadline = StreamDeadline::new(turn, 0);
    deadline.progress();
    advance(Duration::from_secs(80)).await;
    assert!(parser.line(": keep-alive").unwrap().is_none());
    assert!(deadline.check().is_ok());
    advance(Duration::from_secs(11)).await;
    assert!(deadline.check().is_err());
    assert_eq!(NO_PROGRESS.as_secs(), 90);
    assert_eq!(TURN_LIMIT.as_secs(), 900);
    deadline.progress();
    assert!(deadline.check().is_ok());
    for _ in 0..10 {
        advance(Duration::from_secs(80)).await;
        assert!(deadline.check().is_ok());
        deadline.progress();
    }
    advance(Duration::from_secs(10)).await;
    assert!(deadline.check().unwrap_err().contains("15-minute"));
}

#[test]
fn requests_use_effective_context_generation_limits_and_only_selected_tools() {
    use crate::local_models::runner::{chat_request, effective_context, Output, Wire};
    use serde_json::json;
    assert_eq!(
        effective_context(
            Wire::Ollama,
            256_000,
            5 * GIB,
            EndpointScope::Loopback,
            None
        ),
        (8192, Some(8192))
    );
    assert_eq!(
        effective_context(
            Wire::Ollama,
            256_000,
            20 * GIB,
            EndpointScope::Loopback,
            None
        ),
        (32768, Some(32768))
    );
    assert_eq!(
        effective_context(Wire::Ollama, 4096, 32 * GIB, EndpointScope::Loopback, None),
        (4096, Some(4096))
    );
    let messages = [json!({"role":"user","content":"hello"})];
    let chat_only = chat_request(
        Wire::Ollama,
        "model",
        &messages,
        &[],
        8192,
        EndpointScope::Loopback,
    );
    assert!(chat_only.get("tools").is_none());
    assert_eq!(chat_only["options"]["num_ctx"], 8192);
    let (lan_context, reported) =
        effective_context(Wire::Ollama, 256_000, 2 * GIB, EndpointScope::Lan, None);
    assert_eq!((lan_context, reported), (4096, None));
    let lan = chat_request(
        Wire::Ollama,
        "model",
        &messages,
        &[],
        lan_context,
        EndpointScope::Lan,
    );
    assert!(lan["options"].get("num_ctx").is_none());
    let mlx = chat_request(
        Wire::Openai,
        "model",
        &messages,
        &[],
        4096,
        EndpointScope::Loopback,
    );
    assert_eq!(mlx["max_tokens"], 2048);
    assert_eq!(
        chat_request(
            Wire::Openai,
            "model",
            &messages,
            &[],
            32768,
            EndpointScope::Loopback
        )["max_tokens"],
        8192
    );
    for (wire, frame) in [
        (Wire::Ollama, json!({"done":true,"done_reason":"length"})),
        (
            Wire::Openai,
            json!({"choices":[{"finish_reason":"length"}]}),
        ),
    ] {
        let mut output = Output::default();
        assert!(output.parse_frame(wire, &frame).unwrap().finished);
        assert!(output.length_limited);
    }
    for id in ["gemma3:12b", "phi4:14b", "codestral:22b"] {
        let model = crate::local_models::catalog::matching(LocalRuntime::Ollama, id).unwrap();
        assert!(!model.model.tags.iter().any(|tag| tag == "agentic"));
        assert!(model.model.tags.iter().any(|tag| tag == "chat-only"));
    }
}

#[tokio::test]
async fn four_k_turns_preserve_disabled_skill_reminders_and_required_tools() {
    use crate::providers::{Sink, ToolHost};
    use serde_json::Value;
    use std::sync::Arc;

    for with_team in [false, true] {
        let (dir, state, listener, host) = runner_fixture(LocalRuntime::Openai, Some(4096)).await;
        let dispatch = architect_dispatch_spec();
        let tool_host = with_team.then(|| {
            let mut tools = crate::agent_tools::catalog();
            tools.push(dispatch.clone());
            use serde_json::json;
            tools.extend([
                architect_spec("finish_team", "Finish once every worker settled and you reviewed it; name excluded work.", json!({"summary":{"type":"string"}}), &["summary"]),
                architect_spec("list_workers", "Statuses and summaries.", json!({"offset":{"type":"integer"}}), &[]),
                architect_spec("read_worker", "A worker's response, or with checkpoint: true its checkpoint, paged: offset = nextOffset.", json!({"workerId":{"type":"string"},"offset":{"type":"integer"},"checkpoint":{"type":"boolean"}}), &["workerId"]),
                architect_spec("send_team_message", "Message \"architect\", a teammate ID or \"all\"; replyTo threads. urgent only if it blocks them now (steers a worker, wakes an idle architect).", json!({"recipient":{"type":"string"},"key":{"type":"string"},"message":{"type":"string"},"replyTo":{"type":"integer"},"urgent":{"type":"boolean"}}), &["recipient","key","message"]),
                architect_spec("read_team_mailbox", "Read messages (marks read): afterId = nextCursor; if cut, offset = nextOffset, offsetId.", json!({"afterId":{"type":"integer"},"limit":{"type":"integer"},"offset":{"type":"integer"},"offsetId":{"type":"integer"}}), &[]),
                architect_spec("team_notes", "Shared durable facts: set (empty deletes), get (offset pages), list (cursor).", json!({"action":{"type":"string","enum":["set","get","list"]},"key":{"type":"string"},"value":{"type":"string"},"cursor":{"type":"string"},"offset":{"type":"integer"}}), &["action"]),
            ]);
            Arc::new(ToolHost {
                tools,
                approval_tools: Default::default(),
                handler: Arc::new(|_, _| Box::pin(async { panic!("unexpected tool call") })),
            })
        });
        let mut config = run_config(&dir, model_key(&host.id, "fixture"));
        let prompt = "Review the working tree, send independent reviewers to inspect the Rust and frontend changes, resolve blockers, and report the checks you ran.";
        config.prompt = if with_team {
            format!("{ARCHITECT_BRIEFING}{prompt}")
        } else {
            prompt.into()
        };
        config.instructions = crate::app_instructions("local", false, false, true, crate::design::DesignTools::Full);
        crate::skill_manager::apply_instructions(&mut config, &["disabled-fixture".into()].into());
        assert!(config.instructions.contains("Do not use these skills"));
        let (_keep_open, input) = tokio::sync::mpsc::unbounded_channel();
        let sink: Sink = Arc::new(|_| {});
        let server = async {
            let (mut socket, path, body) = mock_request(&listener).await;
            assert_eq!(path, "/v1/chat/completions");
            let body: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(body["messages"][1]["content"], prompt);
            let system = body["messages"][0]["content"].as_str().unwrap();
            assert!(system.contains("disabled-fixture"));
            assert!(system.contains("workspace"));
            assert!(!system.contains("Generative UI:"));
            let definitions = body["tools"].as_array().unwrap();
            let names: Vec<_> = definitions
                .iter()
                .map(|tool| tool["function"]["name"].as_str().unwrap())
                .collect();
            assert_eq!(
                &names[..6],
                [
                    "read_file",
                    "write_file",
                    "edit_file",
                    "list_dir",
                    "grep_search",
                    "run_command"
                ]
            );
            if with_team {
                assert_eq!(
                    &names[6..13],
                    &[
                        "pandacode_dispatch_workers",
                        "pandacode_finish_team",
                        "pandacode_list_workers",
                        "pandacode_read_worker",
                        "pandacode_send_team_message",
                        "pandacode_read_team_mailbox",
                        "pandacode_team_notes",
                    ]
                );
                assert!(system.contains("pandacode_finish_team"));
                assert!(system.contains("fixture-profile"));
                assert!(system.len() <= 1100);
                let schema = &definitions[6]["function"]["parameters"];
                let mut original = dispatch["inputSchema"].clone();
                for field in ["replaces", "replaceReason", "councilLens"] {
                    original["properties"]["assignments"]["items"]["properties"][field]
                        .as_object_mut()
                        .unwrap()
                        .remove("description");
                }
                assert_eq!(schema, &original);
            } else {
                assert_eq!(names.len(), 6);
            }
            assert_eq!(body["max_tokens"], if with_team { 1024 } else { 2048 });
            let bytes = body["messages"].to_string().len() + body["tools"].to_string().len();
            assert!(bytes < if with_team { 5500 } else { 4608 }, "{bytes}");
            mock_reply(&mut socket, "200 OK", "data: {\"choices\":[{\"delta\":{\"content\":\"Hello\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n").await;
        };
        let run = async {
            crate::local_models::runner::run(config, sink, input, vec![], state, tool_host)
                .await
                .unwrap();
        };
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::join!(run, server);
        })
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn sse_length_limit_finishes_with_an_unfinished_tool_name() {
    use crate::providers::Sink;
    use std::sync::{Arc, Mutex};
    let (dir, state, listener, host) = runner_fixture(LocalRuntime::Openai, None).await;
    let config = run_config(&dir, model_key(&host.id, "fixture"));
    let (_keep_open, input) = tokio::sync::mpsc::unbounded_channel();
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink: Sink = Arc::new({
        let events = events.clone();
        move |event| events.lock().unwrap().push(event)
    });
    let server = async {
        let (mut socket, path, _) = mock_request(&listener).await;
        assert_eq!(path, "/v1/chat/completions");
        mock_reply(&mut socket, "200 OK", concat!(
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"function\":{\"name\":\"invalid!\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"length\"}]}\n\ndata: [DONE]\n\n"
        )).await;
    };
    let run = crate::local_models::runner::run(config, sink, input, vec![], state, None);
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(run, server)
    })
    .await
    .unwrap();
    result.unwrap();
    let events = events.lock().unwrap();
    assert!(events
        .iter()
        .any(|event| event.kind == "status" && event.text.contains("truncated")));
    assert!(events.iter().any(|event| event.kind == "turn_complete"));
    assert!(!events.iter().any(|event| event.kind == "tool"));
}

#[tokio::test]
async fn ollama_rechecks_locality_before_sending_tool_results() {
    use crate::local_models::hosts;
    use crate::providers::{self, Sink};
    use std::sync::Arc;
    let (dir, state, listener, host) = runner_fixture(LocalRuntime::Ollama, Some(8192)).await;
    hosts::save_host_fixture(&state, LocalHostInput {
        id: Some(host.id.clone()), name: host.name.clone(), runtime: host.runtime, url: host.url.clone(),
        enabled: true, api_key: None, clear_api_key: None, allow_unattended_ollama: true,
        hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
    }).unwrap();
    let config = run_config(&dir, model_key(&host.id, "fixture"));
    let session = config.session_id.clone();
    providers::mark_worker_run(&session, &session, true);
    let (_keep_open, input) = tokio::sync::mpsc::unbounded_channel();
    let sink: Sink = Arc::new(|_| {});
    let server = async {
        let mut shows = 0;
        loop {
            let (mut socket, path, body) = mock_request(&listener).await;
            let reply = match path.as_str() {
                "/api/show" => {
                    assert!(!String::from_utf8_lossy(&body).contains("Private prompt"));
                    shows += 1;
                    if shows == 2 {
                        mock_reply(
                            &mut socket,
                            "200 OK",
                            r#"{"remote_host":"https://ollama.com"}"#,
                        )
                        .await;
                        break;
                    }
                    r#"{"model_info":{"general.architecture":"test"},"capabilities":["tools"]}"#
                }
                "/api/chat" => {
                    r#"{"message":{"tool_calls":[{"function":{"name":"list_dir","arguments":{"path":"."}}}]},"done":true}"#
                }
                "/api/ps" => r#"{"models":[]}"#,
                _ => panic!("unexpected request {path}"),
            };
            if path == "/api/chat" {
                assert!(!String::from_utf8_lossy(&body).contains("\"role\":\"tool\""));
            }
            mock_reply(&mut socket, "200 OK", reply).await;
        }
    };
    let run = crate::local_models::runner::run(config, sink, input, vec![], state, None);
    let outcome = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(run, server)
    })
    .await;
    providers::clear_worker_run(&session, &session);
    let (result, ()) = outcome.unwrap();
    assert!(result.unwrap_err().contains("requires user approval"));
}

#[test]
fn discovered_ollama_model_with_confirmed_tools_is_agentic() {
    let dir = Temp::new();
    let state = crate::local_models::LocalModelsState::new(dir.0.clone()).unwrap();
    let mut found = crate::local_models::hosts::Discovered::new("custom-tools".into());
    crate::local_models::hosts::apply_ollama_show(&mut found, &serde_json::json!({"capabilities":["tools"]}));
    let host = state.host(crate::local_models::hosts::OLLAMA).unwrap();
    state.remember_discovered(&host, state.probe_epoch(&host).unwrap(), found).unwrap();
    let model = state
        .model(&model_key(crate::local_models::hosts::OLLAMA, "custom-tools"), None)
        .unwrap();
    assert_eq!(model.tags, ["agentic"]);
}
