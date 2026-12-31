use super::*;

#[tokio::test]
async fn unknown_ollama_tools_retry_once_without_tools_and_report_length_limit() {
    use crate::providers::{RunConfig, Sink};
    use serde_json::{json, Value};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    let dir = Temp::new();
    let state = Arc::new(crate::local_models::LocalModelsState::new(dir.0.clone()).unwrap());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = crate::local_models::hosts::save_host_fixture(
        &state,
        LocalHostInput {
            id: None,
            name: "Ollama fixture".into(),
            runtime: LocalRuntime::Ollama,
            url: format!("http://{}", listener.local_addr().unwrap()),
            enabled: true,
            api_key: None,
            clear_api_key: None,
            allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
        },
    )
    .unwrap();
    state.grant_ollama_inference_consent(
        &crate::local_models::HostRevision::new(host.clone(), &state.config_snapshot_for_test()),
    ).unwrap();
    let key = model_key(&host.id, "custom-chat-model");
    let found = crate::local_models::hosts::Discovered::new("custom-chat-model".into());
    state
        .remember_discovered(&host, state.probe_epoch(&host).unwrap(), found)
        .unwrap();

    let server = async {
        for (expected, status, response) in [
            (
                "/api/show",
                "200 OK",
                json!({"model_info":{"general.architecture":"test"}}),
            ),
            (
                "/api/chat",
                "400 Bad Request",
                json!({"error":"model does not support tools"}),
            ),
            (
                "/api/show",
                "200 OK",
                json!({"model_info":{"general.architecture":"test"}}),
            ),
            (
                "/api/chat",
                "200 OK",
                json!({"done":true,"done_reason":"length","message":{"content":"partial"}}),
            ),
        ] {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            assert_eq!(line.split_whitespace().nth(1), Some(expected));
            let mut bytes = 0;
            loop {
                line.clear();
                stream.read_line(&mut line).await.unwrap();
                if line == "\r\n" {
                    break;
                }
                if let Some(length) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    bytes = length.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; bytes];
            stream.read_exact(&mut body).await.unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap();
            if expected == "/api/chat" {
                assert_eq!(body.get("tools").is_some(), status.starts_with("400"));
            }
            let response = response.to_string();
            stream.get_mut().write_all(format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}", response.len()
            ).as_bytes()).await.unwrap();
        }
    };
    let (_keep_input_open, input) = tokio::sync::mpsc::unbounded_channel();
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink: Sink = Arc::new({
        let events = events.clone();
        move |event| events.lock().unwrap().push(event)
    });
    let run = crate::local_models::runner::run(
        RunConfig {
            session_id: "ollama-tool-fallback".into(),
            provider: "local".into(),
            model: key,
            mode: "auto".into(),
            cwd: dir.0.clone(),
            prompt: "respond".into(),
            reasoning_effort: None,
            resume_id: None,
            instructions: String::new(),
            skill: None,
            goal: None,
            codex_settings: None,
            images: Vec::new(),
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
    let events = events.lock().unwrap();
    assert!(events
        .iter()
        .any(|event| event.kind == "status" && event.text.contains("chat-only mode")));
    assert!(events
        .iter()
        .any(|event| event.kind == "status" && event.text.contains("response was truncated")));
    assert_eq!(
        state
            .discovered_model(&host, "custom-chat-model")
            .unwrap()
            .tools,
        Some(false)
    );
}

#[tokio::test]
async fn delayed_ollama_show_merge_preserves_concurrent_wire_rejection() {
    use crate::local_models::hosts;
    use serde_json::json;
    let (_dir, state, _listener, host) = runner_fixture(LocalRuntime::Ollama, None).await;
    let epoch = state.probe_epoch(&host).unwrap();
    let show = json!({"digest":"a".repeat(64),"capabilities":["tools"]});
    let (observed, wait_observed) = tokio::sync::oneshot::channel();
    let (rejected, wait_rejected) = tokio::sync::oneshot::channel();
    let waiting_for_consent = async {
        assert_eq!(state.discovered_model(&host, "fixture").unwrap().tool_support(), None);
        observed.send(()).unwrap();
        wait_rejected.await.unwrap();
        state.merge_discovered(&host, epoch, "fixture", |now| hosts::apply_ollama_show(now, &show)).unwrap()
    };
    let tool_round = async {
        wait_observed.await.unwrap();
        state.merge_discovered(&host, epoch, "fixture", |now| {
            hosts::apply_ollama_show(now, &show);
            now.wire_tools_rejected = true;
        }).unwrap();
        rejected.send(()).unwrap();
    };
    let (found, ()) = tokio::join!(waiting_for_consent, tool_round);
    assert_eq!(found.tool_support(), Some(false));
    let replacement = json!({"digest":"b".repeat(64),"capabilities":["tools"]});
    let found = state.merge_discovered(&host, epoch, "fixture",
        |now| hosts::apply_ollama_show(now, &replacement)).unwrap();
    assert_eq!(found.tool_support(), Some(true));
}

#[tokio::test]
async fn streamed_ollama_thinking_is_sent_back_in_the_tool_continuation() {
    let (dir, state, listener, host) = runner_fixture(LocalRuntime::Ollama, Some(8192)).await;
    let config = run_config(&dir, model_key(&host.id, "fixture"));
    let (_hold, input) = tokio::sync::mpsc::unbounded_channel();
    let serve = async {
        let mut chats = 0;
        loop {
            let (mut socket, path, body) = mock_request(&listener).await;
            match path.as_str() {
                "/api/show" => mock_reply(&mut socket, "200 OK", r#"{"model_info":{"general.architecture":"test"},"capabilities":["tools"],"parameters":"num_ctx 8192"}"#).await,
                "/api/ps" => mock_reply(&mut socket, "200 OK", r#"{"models":[]}"#).await,
                "/api/chat" => {
                    chats += 1;
                    if chats == 1 {
                        mock_reply(&mut socket, "200 OK", concat!(
                            "{\"message\":{\"thinking\":\"Need to \"},\"done\":false}\n",
                            "{\"message\":{\"thinking\":\"list files.\",\"tool_calls\":[{\"function\":{\"name\":\"list_dir\",\"arguments\":{\"path\":\".\"}}}]},\"done\":true}\n"
                        )).await;
                    } else {
                        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
                        let assistant = body["messages"].as_array().unwrap().iter().find(|message| message["role"] == "assistant").unwrap();
                        assert_eq!(assistant["thinking"], "Need to list files.");
                        assert_eq!(assistant["tool_calls"][0]["function"]["name"], "list_dir");
                        mock_reply(&mut socket, "200 OK", "{\"message\":{\"content\":\"Done\"},\"done\":true}\n").await;
                        break;
                    }
                }
                _ => panic!("unexpected request {path}"),
            }
        }
    };
    let run = crate::local_models::runner::run(
        config,
        std::sync::Arc::new(|_| {}),
        input,
        vec![],
        state,
        None,
    );
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(run, serve)
    })
    .await
    .unwrap();
    result.unwrap();
}

#[tokio::test]
async fn unknown_openai_wire_tools_retry_once_and_cache_chat_only() {
    use crate::providers::Sink;
    use serde_json::Value;
    use std::{sync::{Arc, Mutex}, time::Duration};

    for (runtime, status, error) in [
        (LocalRuntime::Openai, "422 Unprocessable Entity", r#"{"detail":[{"loc":["body","tools"],"msg":"Extra inputs are not permitted"}]}"#),
        (LocalRuntime::Mlx, "400 Bad Request", r#"{"error":{"message":"The chat template does not support function calling"}}"#),
    ] {
        let (dir, state, listener, host) = runner_fixture(runtime, None).await;
        let model_id = if runtime == LocalRuntime::Mlx {
            let entry = curated().iter().find(|entry| {
                entry.runtime == LocalCatalogRuntime::Mlx && entry.model.supports_tools == Some(true)
            }).unwrap();
            state.remember_discovered(&host, state.probe_epoch(&host).unwrap(),
                crate::local_models::hosts::Discovered::new(entry.model.runtime_model_id.clone())).unwrap();
            assert_eq!(state.model(&model_key(&host.id, &entry.model.runtime_model_id), None).unwrap().supports_tools, Some(true));
            entry.model.runtime_model_id.as_str()
        } else {
            "fixture"
        };
        let config = run_config(&dir, model_key(&host.id, model_id));
        let events = Arc::new(Mutex::new(Vec::new()));
        let success = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"done\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n",
        );
        for first_turn in [true, false] {
            let sink: Sink = Arc::new({
                let events = events.clone();
                move |event| events.lock().unwrap().push(event)
            });
            let (_keep, input) = tokio::sync::mpsc::unbounded_channel();
            let server = async {
                if first_turn {
                    let (mut socket, path, body) = mock_request(&listener).await;
                    assert_eq!(path, "/v1/chat/completions");
                    assert!(!serde_json::from_slice::<Value>(&body).unwrap()["tools"].as_array().unwrap().is_empty());
                    mock_reply(&mut socket, status, error).await;
                }
                let (mut socket, path, body) = mock_request(&listener).await;
                assert_eq!(path, "/v1/chat/completions");
                assert!(serde_json::from_slice::<Value>(&body).unwrap().get("tools").is_none());
                mock_reply(&mut socket, "200 OK", success).await;
            };
            let (result, ()) = tokio::time::timeout(Duration::from_secs(3), async {
                tokio::join!(crate::local_models::runner::run(config.clone(), sink, input, vec![], state.clone(), None), server)
            }).await.unwrap();
            result.unwrap();
            assert_eq!(state.discovered_model(&host, model_id).unwrap().tools, Some(false));
        }
        assert_eq!(events.lock().unwrap().iter().filter(|event| event.text.contains("chat-only mode")).count(), 2);
    }
}

#[tokio::test]
async fn ollama_wire_tool_rejection_survives_show_and_unchanged_tags_until_artifact_changes() {
    use crate::local_models::hosts;
    use serde_json::json;
    let (_dir, state, _listener, host) = runner_fixture(LocalRuntime::Ollama, None).await;
    let mut model = hosts::ollama_tag(&json!({"model":"fixture", "digest":"a".repeat(64)})).unwrap();
    let show = json!({"capabilities":["tools"], "modelfile":format!("FROM /models/blobs/sha256-{}", "1".repeat(64))});
    hosts::apply_ollama_show(&mut model, &show);
    model.wire_tools_rejected = true;
    state.remember_discovered(&host, state.probe_epoch(&host).unwrap(), model.clone()).unwrap();
    hosts::apply_ollama_show(&mut model, &show);
    assert_eq!(model.tools, Some(true));
    assert_eq!(model.tool_support(), Some(false));

    for (digest, expected_support) in [('a', Some(false)), ('b', None)] {
        let published = hosts::ollama_tag(&json!({"model":"fixture", "digest":digest.to_string().repeat(64)})).unwrap();
        let probe = hosts::Probe {
            models: vec![published],
            result: LocalHostTestResult { ok: true, ..Default::default() },
            inventory_probe_started: Some(std::time::Instant::now()),
            ..Default::default()
        };
        state.record_probe(&host, state.probe_epoch(&host).unwrap(), probe).unwrap();
        assert_eq!(state.discovered_model(&host, "fixture").unwrap().tool_support(), expected_support);
    }
    // A discovery probe may see new weights before the next inference, even when
    // the server omits a manifest digest from tags.
    state.remember_discovered(&host, state.probe_epoch(&host).unwrap(), model.clone()).unwrap();
    let mut fresh = hosts::ollama_tag(&json!({"model":"fixture"})).unwrap();
    hosts::apply_ollama_show(&mut fresh, &json!({
        "capabilities":["tools"], "modelfile":format!("FROM /models/blobs/sha256-{}", "2".repeat(64))
    }));
    let probe = hosts::Probe {
        models: vec![fresh],
        result: LocalHostTestResult { ok: true, ..Default::default() },
        inventory_probe_started: Some(std::time::Instant::now()),
        ..Default::default()
    };
    state.record_probe(&host, state.probe_epoch(&host).unwrap(), probe).unwrap();
    assert_eq!(state.discovered_model(&host, "fixture").unwrap().tool_support(), Some(true));

    hosts::apply_ollama_show(&mut model, &json!({
        "capabilities":["tools"], "modelfile":format!("FROM /models/blobs/sha256-{}", "2".repeat(64))
    }));
    assert_eq!(model.tool_support(), Some(true));
}
