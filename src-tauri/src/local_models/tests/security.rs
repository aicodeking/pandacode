use super::*;

#[tokio::test]
async fn local_provider_restores_history_and_streams_an_approved_tool() {
    use crate::local_models::hosts;
    use crate::{
        providers::{self, LocalRun, RunConfig, RunInput, Sink, ToolHost},
        storage::Store,
    };
    use serde_json::{json, Value};
    use std::{
        path::Path,
        sync::{Arc, Mutex},
        time::Duration,
    };
    use tokio::{
        io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };

    let dir = Temp::new();
    let state = Arc::new(crate::local_models::LocalModelsState::new(dir.0.join("app-data")).unwrap());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = hosts::save_host_fixture(
        &state,
        LocalHostInput {
            id: None,
            name: "Test model host".into(),
            runtime: LocalRuntime::Ollama,
            url: format!("http://{}", listener.local_addr().unwrap()),
            enabled: true,
            api_key: Some("native-key-only".into()),
            clear_api_key: None,
            allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
        },
    )
    .unwrap();
    let key = model_key(&host.id, "qwen3-coder:30b");
    let model = state.model(&key, None).unwrap();
    state
        .note_installed(
            &crate::local_models::HostRevision::new(host.clone(), &state.config_snapshot_for_test()),
            &model,
        )
        .unwrap();
    let catalog = providers::list_model_catalog("local", Some(&state))
        .await
        .unwrap();
    let listed = catalog.iter().find(|model| model.id == key).unwrap();
    assert!(listed
        .description
        .starts_with("Ollama · Local · Test model host · "));
    let store = Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&dir.0).unwrap();
    let task = store
        .create_session(&project.id, "local", &key, "ask")
        .unwrap();
    store.message(&task.id, "user", "Earlier task").unwrap();
    store
        .message(&task.id, "assistant", "Previous response")
        .unwrap();
    let turn_message_id = store
        .begin_task_turn(&task.id, "Create the requested file.")
        .unwrap();
    let (send, input) = tokio::sync::mpsc::unbounded_channel();
    let events = Arc::new(Mutex::new(Vec::new()));
    let received = events.clone();
    let sink: Sink = Arc::new(move |event| {
        if event.kind == "approval" {
            let _ = send.send(RunInput::Approval {
                request_id: event.request_id.clone().unwrap(),
                approved: true,
            });
        }
        received.lock().unwrap().push(event);
    });
    let server = async {
        let mut round = 0;
        while round < 2 {
            let (stream, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            let route = line.split_whitespace().nth(1).unwrap().to_owned();
            let mut length = 0;
            let mut has_auth = false;
            loop {
                line.clear();
                reader.read_line(&mut line).await.unwrap();
                let lower = line.to_ascii_lowercase();
                if lower == "\r\n" {
                    break;
                }
                if let Some(len) = lower.strip_prefix("content-length:") {
                    length = len.trim().parse::<usize>().unwrap();
                }
                has_auth |= lower.trim() == "authorization: bearer native-key-only";
            }
            assert!(has_auth);
            let mut bytes = vec![0; length];
            reader.read_exact(&mut bytes).await.unwrap();
            if matches!(route.as_str(), "/api/show" | "/api/ps") {
                let body = if route == "/api/show" {
                    r#"{"capabilities":["completion","tools"],"model_info":{"qwen3.context_length":16384}}"#
                } else {
                    r#"{"models":[]}"#
                };
                reader.get_mut().write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
                continue;
            }
            assert_eq!(route, "/api/chat");
            let request: Value = serde_json::from_slice(&bytes).unwrap();
            let context = request["options"]["num_ctx"].as_u64().unwrap();
            assert!((8192..=16384).contains(&context));
            assert!(request["tools"]
                .as_array()
                .is_some_and(|tools| !tools.is_empty()));
            assert!(request["tools"].as_array().unwrap().iter().any(|tool| {
                tool["function"]["name"] == "pandacode_test_delegate"
                    && tool["function"]["parameters"]["type"] == "object"
            }));
            assert!(!request.to_string().contains("native-key-only"));
            let lines = if round == 0 {
                assert_eq!(
                    &request["messages"].as_array().unwrap()[1..],
                    [
                        json!({"role":"user","content":"Earlier task"}),
                        json!({"role":"assistant","content":"Previous response"}),
                        json!({"role":"user","content":"Create the requested file."}),
                    ],
                );
                vec![
                    json!({"done":false,"message":{"tool_calls":[
                        {"function":{"name":"write_file","arguments":{"path":"answer.txt","content":"updated"}}},
                        {"function":{"name":"pandacode_test_delegate","arguments":{"name":"worker"}}}
                    ]}}),
                    json!({"done":true,"prompt_eval_count":124,"eval_count":8}),
                ]
            } else {
                assert_eq!(
                    request["messages"].as_array().unwrap().last().unwrap()["role"],
                    "tool"
                );
                let result = request["messages"].as_array().unwrap().last().unwrap();
                assert_eq!(result["tool_name"], "pandacode_test_delegate");
                assert_eq!(result["content"], "{\"delegated\":\"worker\"}");
                vec![
                    json!({"done":false,"message":{"content":"Finished. native-key-"}}),
                    json!({"done":false,"message":{"content":"only"}}),
                    json!({"done":true,"prompt_eval_count":150,"eval_count":9}),
                ]
            };
            let body = lines
                .iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n");
            reader.get_mut().write_all(format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(), body
            ).as_bytes()).await.unwrap();
            round += 1;
        }
    };
    let reached = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let host_tools = ToolHost {
        tools: vec![json!({"type":"function","name":"pandacode_test_delegate",
            "description":"Dispatch a mock worker","inputSchema":{"type":"object"}})],
        handler: Arc::new(|name, args| {
            Box::pin(async move {
                assert_eq!(name, "pandacode_test_delegate");
                Ok(json!({"delegated":args["name"]}))
            })
        }),
        approval_tools: Default::default(),
    };
    let run = providers::run_with_tools_reporting(
        RunConfig {
            session_id: task.id,
            provider: "local".into(),
            model: key,
            mode: "ask".into(),
            cwd: dir.0.clone(),
            prompt: "Create the requested file.".into(),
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
        Some(host_tools),
        reached.clone(),
        Default::default(),
        Some(LocalRun {
            state: state.clone(),
            store: Arc::new(Mutex::new(store)),
            turn_message_id,
        }),
    );
    let (result, ()) =
        tokio::time::timeout(Duration::from_secs(6), async { tokio::join!(run, server) })
            .await
            .unwrap();
    result.unwrap();
    assert!(reached.load(std::sync::atomic::Ordering::SeqCst));
    let events = events.lock().unwrap();
    assert_eq!(events.last().unwrap().kind, "done");
    assert!(events.iter().any(|event| event.kind == "approval"));
    assert!(events.iter().any(|event| event
        .tool
        .as_ref()
        .is_some_and(|tool| tool.status == "completed")));
    assert!(events
        .iter()
        .any(|event| event.kind == "usage" && event.data.as_ref().unwrap()["usedTokens"] == 159));
    let text: String = events
        .iter()
        .filter(|event| event.kind == "text")
        .map(|event| event.text.as_str())
        .collect();
    assert_eq!(text, "Finished. [redacted]");
    assert_eq!(
        std::fs::read_to_string(dir.0.join("answer.txt")).unwrap(),
        "updated"
    );
    assert_eq!(state.displayed_telemetry().generated_tokens, 17);
}

#[tokio::test]
async fn ollama_show_failures_require_consent_before_any_conversation_bytes() {
    for reply in [
        None,
        Some(("500 Internal Server Error", "{}")),
        Some(("200 OK", "{bad-json")),
        Some(("200 OK", "{}")),
        Some((
            "200 OK",
            r#"{"remote_host":17,"model_info":{"general.architecture":"test"}}"#,
        )),
    ] {
        cloud_requires_consent(reply, false, Some(false)).await;
        cloud_requires_consent(reply, true, None).await;
        cloud_requires_consent(reply, false, Some(true)).await;
    }
}

#[tokio::test]
async fn confirmed_ollama_cloud_requires_consent_even_in_full_mode() {
    let reply = Some((
        "200 OK",
        r#"{"remote_host":"https://ollama.com","capabilities":["completion"]}"#,
    ));
    cloud_requires_consent(reply, false, Some(false)).await;
    cloud_requires_consent(reply, true, None).await;
    cloud_requires_consent(reply, false, Some(true)).await;
}

#[tokio::test]
async fn explicit_ollama_cloud_ids_recheck_show_and_require_consent_for_each_chat_request() {
    use crate::providers::{RunInput, Sink};
    use serde_json::json;
    use std::{
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        },
        time::Duration,
    };

    for id in [
        "qwen3-coder:cloud",
        "deepseek-v3-cloud",
        "org/model:32b-CLOUD",
    ] {
        let (dir, state, listener, host) = runner_fixture(LocalRuntime::Ollama, None).await;
        let run_probe = async {
            let probe = crate::local_models::hosts::probe_host(&host, None).await;
            assert!(probe.result.ok);
            let found = probe.models.iter().find(|model| model.id == id).unwrap();
            assert!(found.remote && found.tools.is_none());
        };
        let probe_server = async {
            for _ in 0..3 {
                let (mut socket, route, _) = mock_request(&listener).await;
                let body = match route.as_str() {
                    "/api/tags" => json!({"models":[{"model":id}]}),
                    "/api/version" => json!({"version":"fixture"}),
                    "/api/ps" => json!({"models":[]}),
                    _ => panic!("explicit cloud discovery contacted {route}"),
                };
                mock_reply(&mut socket, "200 OK", &body.to_string()).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(run_probe, probe_server);
        })
        .await
        .unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(30), listener.accept())
                .await
                .is_err()
        );

        // Simulate saved inventory from a runtime that never returned remote_host.
        let found = crate::local_models::hosts::Discovered::new(id.into());
        state
            .remember_discovered(&host, state.probe_epoch(&host).unwrap(), found)
            .unwrap();
        let key = model_key(&host.id, id);
        let model = state.model(&key, None).unwrap();
        assert_eq!(model.host_scope, EndpointScope::External);
        assert!(model.tags.iter().any(|tag| tag == "ollama-cloud"));
        assert_eq!(model.supports_tools, None);

        let config = run_config(&dir, key.clone());
        let (_hold, input) = tokio::sync::mpsc::unbounded_channel();
        crate::providers::mark_worker_run(&config.session_id, &config.session_id, true);
        let show = || async {
            let (mut socket, route, _) = mock_request(&listener).await;
            assert_eq!(route, "/api/show");
            // A local-looking reply cannot override an explicit Cloud model reference.
            mock_reply(&mut socket, "200 OK", r#"{"model_info":{"general.architecture":"qwen3"}}"#).await;
        };
        let (result, ()) = tokio::join!(crate::local_models::runner::run(
            config.clone(),
            Arc::new(|event| assert_ne!(event.kind, "approval")),
            input,
            vec![],
            state.clone(),
            None,
        ), show());
        crate::providers::clear_worker_run(&config.session_id, &config.session_id);
        assert!(result
            .unwrap_err()
            .contains("Ollama Cloud requires user approval"));
        assert!(
            tokio::time::timeout(Duration::from_millis(30), listener.accept())
                .await
                .is_err()
        );

        let (send, input) = tokio::sync::mpsc::unbounded_channel();
        let asks = Arc::new(AtomicUsize::new(0));
        let sink: Sink = Arc::new({
            let asks = asks.clone();
            move |event| {
                if event.kind == "approval" {
                    assert!(event.text.contains("Ollama Cloud"));
                    asks.fetch_add(1, Ordering::SeqCst);
                    send.send(RunInput::Approval {
                        request_id: event.request_id.unwrap(),
                        approved: true,
                    })
                    .unwrap();
                }
            }
        });
        let server = async {
            for round in 1..=2 {
                show().await;
                let (mut socket, route, body) = mock_request(&listener).await;
                assert_eq!(route, "/api/chat");
                assert_eq!(asks.load(Ordering::SeqCst), round);
                let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(body["model"], id);
                assert!(body["options"].get("num_ctx").is_none());
                let response = if round == 1 {
                    json!({"message":{"tool_calls":[{"function":{"name":"list_dir","arguments":{"path":"."}}}]},"done":true})
                } else {
                    json!({"message":{"content":"done"},"done":true})
                };
                mock_reply(&mut socket, "200 OK", &response.to_string()).await;
            }
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(
                crate::local_models::runner::run(config, sink, input, vec![], state, None),
                server
            )
        })
        .await
        .unwrap();
        result.unwrap();
        assert_eq!(asks.load(Ordering::SeqCst), 2);
    }
}

#[tokio::test]
async fn ollama_cancel_before_dispatch_is_definite_and_skips_reconciliation() {
    use crate::local_models::{install_selected, installer, lock};
    let (_dir, state, listener, host) = runner_fixture(LocalRuntime::Ollama, None).await;
    let id = model_key(&host.id, "qwen3-coder:30b");
    let cancel = async {
        let (_socket, path, _) = mock_request(&listener).await;
        assert_eq!(path, "/api/version");
        installer::cancel(&state, &id).unwrap();
    };
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        tokio::join!(install_selected(None, &state, &id, None, None), cancel)
    }).await.unwrap();
    assert!(!result.unwrap());
    assert_eq!(lock(&state.downloads)[&id].progress.phase, DownloadPhase::Cancelled);
    assert!(tokio::time::timeout(std::time::Duration::from_millis(30), listener.accept()).await.is_err());
}

#[tokio::test]
async fn ollama_cancel_after_dispatch_is_uncertain_and_reconciles_tags() {
    use crate::local_models::{installer, lock, selected_model};
    use std::cell::Cell;
    use tokio::io::AsyncReadExt;
    for installed in [true, false] {
        let (_dir, state, listener, host) = runner_fixture(LocalRuntime::Ollama, None).await;
        let package = "qwen3-coder:30b";
        let id = model_key(&host.id, package);
        let serve = async {
            let (mut socket, path, _) = mock_request(&listener).await;
            assert_eq!(path, "/api/version");
            mock_reply(&mut socket, "200 OK", "{}").await;
            let (mut socket, path, _) = mock_request(&listener).await;
            assert_eq!(path, "/api/pull");
            installer::cancel(&state, &id).unwrap();
            assert_eq!(socket.read(&mut [0; 1]).await.unwrap(), 0);
            let (mut socket, path, _) = mock_request(&listener).await;
            assert_eq!(path, "/api/tags");
            let models = if installed {
                serde_json::json!([{"model": package, "size": 1024}])
            } else {
                serde_json::json!([])
            };
            mock_reply(&mut socket, "200 OK", &serde_json::json!({"models":models}).to_string()).await;
        };
        let (model, revision) = selected_model(&state, &id, None, None).unwrap();
        let notifications = Cell::new(0);
        let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            tokio::join!(installer::install(None, &state, model, revision, || notifications.set(notifications.get() + 1)), serve)
        }).await.unwrap();
        let error = result.unwrap_err();
        assert!(error.contains("outcome is uncertain"));
        assert_eq!(error.contains("currently lists the model"), installed);
        assert_eq!(notifications.get(), usize::from(installed));
        assert_eq!(state.discovered_model(&host, package).is_some(), installed);
        assert_eq!(lock(&state.downloads)[&id].progress.phase, DownloadPhase::Error);
    }
}

#[tokio::test]
async fn unattended_ollama_launch_checks_opt_in_and_fresh_locality() {
    use crate::local_models::hosts;
    let (_dir, state, listener, host) = runner_fixture(LocalRuntime::Ollama, None).await;
    let key = model_key(&host.id, "fixture");
    assert!(state.require_unattended_model(&key).await.unwrap_err().contains("Enable unattended Ollama"));
    let input = LocalHostInput {
        id: Some(host.id.clone()), name: host.name.clone(), runtime: host.runtime, url: host.url.clone(),
        enabled: true, api_key: None, clear_api_key: None, allow_unattended_ollama: true,
        hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
    };
    let enabled = hosts::save_host_fixture(&state, input.clone()).unwrap();
    assert!(enabled.allow_unattended_ollama);
    for (body, allowed) in [
        (r#"{"model_info":{"general.architecture":"qwen3"}}"#, true),
        (r#"{"remote_host":"https://ollama.com"}"#, false),
        ("{}", false),
    ] {
        let serve = async {
            let (mut socket, path, _) = mock_request(&listener).await;
            assert_eq!(path, "/api/show");
            mock_reply(&mut socket, "200 OK", body).await;
        };
        let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(6), async {
            tokio::join!(state.require_unattended_model(&key), serve)
        }).await.unwrap();
        assert_eq!(result.is_ok(), allowed, "{result:?}");
    }
    let retargeted = hosts::save_host_fixture(&state, LocalHostInput {
        url: "http://127.0.0.1:12121".into(), ..input
    }).unwrap();
    assert!(!retargeted.allow_unattended_ollama);
}

#[tokio::test]
async fn ollama_confirmation_is_invalid_after_api_key_rotation() {
    use crate::local_models::{hosts, installer, selected_model};
    let (_dir, state, listener, host) = runner_fixture(LocalRuntime::Ollama, None).await;
    let old_revision = hosts::host_info(&state, &host).host_revision;
    let input = || LocalHostInput {
        id: Some(host.id.clone()), name: host.name.clone(), runtime: host.runtime,
        url: host.url.clone(), enabled: true, api_key: None, clear_api_key: None,
        allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
    };
    let rotated = hosts::save_host_fixture(&state, LocalHostInput {
        api_key: Some("rotated-test-key".into()), ..input()
    }).unwrap();
    let latest = hosts::host_info(&state, &rotated);
    assert!(latest.host_revision > old_revision);
    let (model, revision) = selected_model(&state, &model_key(&host.id, "fixture"), None, None).unwrap();
    for load in [false, true] {
        for submitted in [None, Some(old_revision)] {
            let error = installer::set_loaded(&state, &model, &revision, load, true, submitted)
                .await.unwrap_err();
            assert!(error.contains("confirm again"), "{error}");
        }
    }
    assert!(!hosts::host_info(&state, &rotated).ollama_dispatch_consented);
    assert!(tokio::time::timeout(std::time::Duration::from_millis(30), listener.accept()).await.is_err());

    let saved = hosts::save_host_fixture(&state, input()).unwrap();
    let saved_revision = hosts::host_info(&state, &saved).host_revision;
    assert!(saved_revision > latest.host_revision);
    let restored = crate::local_models::LocalModelsState::new(state.dir.clone()).unwrap();
    assert_eq!(hosts::host_info(&restored, &saved).host_revision, saved_revision);
    let revision = crate::local_models::HostRevision::new(saved, &restored.config_snapshot_for_test());
    assert!(restored.register_host_request(&revision).unwrap().admit().is_ok());
}
